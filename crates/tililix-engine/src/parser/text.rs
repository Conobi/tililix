//! Ground state: text runs, the UTF-8 tail and removal of C1 scalars.

use super::event::{Event, Flow, Sink};
use super::machine::{go, Go, ParserN};
use super::stats::bump;
use super::table::{classify, Class};
use crate::unicode::{scan, Printable, Scanned, Text};

const REPLACEMENT: &str = "\u{FFFD}";

/// What finishing a held scalar with the next input bytes led to.
enum Tail {
    /// The input ended before the scalar did.
    Wait,
    /// The scalar is settled; ground processing resumes at this index.
    Done(usize),
    /// The sink stopped; this many bytes are consumed.
    Stop(usize),
}

/// The accepted range of the next continuation byte, given the bytes held so far.
fn continuation_range(held: &[u8]) -> (u8, u8) {
    match held {
        [0xE0] => (0xA0, 0xBF),
        [0xED] => (0x80, 0x9F),
        [0xF0] => (0x90, 0xBF),
        [0xF4] => (0x80, 0x8F),
        _ => (0x80, 0xBF),
    }
}

fn scalar_len(lead: u8) -> usize {
    if lead < 0xE0 {
        2
    } else if lead < 0xF0 {
        3
    } else {
        4
    }
}

/// Offset of the first C1 scalar (`C2 80..=C2 9F`) in valid UTF-8, if any. A `C2` alone is not one: NBSP and
/// the Latin-1 signs share the lead byte, so whole blocks are tested for the pair.
fn next_c1(bytes: &[u8]) -> Option<usize> {
    let c1 = |(&lead, &next): (&u8, &u8)| (lead == 0xC2) & (next & 0xE0 == 0x80);
    let after = bytes.get(1..)?;
    let clean = bytes
        .chunks_exact(16)
        .zip(after.chunks_exact(16))
        .take_while(|(a, b)| !a.iter().zip(*b).fold(false, |hit, pair| hit | c1(pair)))
        .count()
        .saturating_mul(16);
    let found = bytes
        .get(clean..)?
        .iter()
        .zip(after.get(clean..)?)
        .position(c1)?;
    Some(clean.saturating_add(found))
}

/// Below this many bytes the non-ASCII remainder of a piece is validated by `std`, above it by `simdutf8`
/// (whose dispatch costs more than it saves on a short slice). Set by measurement.
const STD_UTF8_BELOW: usize = 16;

// Bytes the validators have examined on this thread: the whole slice for `simdutf8`, which reports only
// after scanning it, and up to the first error for `std`. Lets a test prove the work is linear without a clock.
#[cfg(test)]
thread_local! {
    pub(super) static VALIDATED_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

// Bytes the ground loop's text scan has examined on this thread, for the linear-work tests and gates.
#[cfg(any(test, feature = "work-counters"))]
thread_local! {
    pub(super) static SCANNED_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn count_validated(n: usize) {
    VALIDATED_BYTES.with(|c| c.set(c.get().saturating_add(n as u64)));
}

/// `std` validation, which stops at the first error, so its cost is the length it consumed.
fn validate_std(tail: &[u8]) -> Result<&str, std::str::Utf8Error> {
    let result = std::str::from_utf8(tail);
    #[cfg(test)]
    count_validated(match &result {
        Ok(_) => tail.len(),
        Err(e) => e.valid_up_to().saturating_add(e.error_len().unwrap_or(1)),
    });
    result
}

/// Validates the bytes after a text piece's ASCII prefix.
///
/// `simdutf8` reports an error only after scanning the whole slice, so it is used once per run, while no error
/// has been seen (`after_error` false); after one, `std` stops at the next error and the run stays linear.
#[inline]
fn validate(tail: &[u8], after_error: bool) -> Result<&str, std::str::Utf8Error> {
    if tail.is_empty() {
        return Ok("");
    }
    if after_error || tail.len() < STD_UTF8_BELOW {
        return validate_std(tail);
    }
    #[cfg(test)]
    count_validated(tail.len());
    simdutf8::basic::from_utf8(tail).or_else(|_| validate_std(tail))
}

/// Emits one event per stretch of `whole` (valid UTF-8: `prefix` then `rest`) between C1 scalars, which are
/// dropped. The first stretch carries `prefix`; later ones carry none. `check_c1` is false when the scan proved
/// no C1 scalar can occur.
///
/// Returns `Some(offset)` when the sink stopped: the offset in `whole` just after the stretch emitted.
// Inlined so the engine gate's wiring ratio sees the same code as the decode-only subject.
#[inline(always)]
fn emit_text<S: Sink + ?Sized>(
    whole: &[u8],
    prefix: Printable<'_>,
    rest: &str,
    check_c1: bool,
    sink: &mut S,
) -> Option<usize> {
    let rest_bytes = rest.as_bytes();
    let lead = prefix.len();
    let mut start = 0usize;
    let mut first = true;
    loop {
        let tail = rest_bytes.get(start..).unwrap_or(&[]);
        let cut = if check_c1 { next_c1(tail) } else { None };
        let len = cut.unwrap_or(tail.len());
        let carried = if first { lead } else { 0 };
        let from = if first { 0 } else { lead.saturating_add(start) };
        let to = lead.saturating_add(start).saturating_add(len);
        if carried.saturating_add(len) > 0 {
            let piece_prefix = if first { prefix } else { Printable::EMPTY };
            let piece_rest = rest.get(start..start.saturating_add(len)).unwrap_or("");
            let bytes = whole.get(from..to).unwrap_or(&[]);
            if sink.event(Event::Text(Text::from_parts(
                bytes,
                piece_prefix,
                piece_rest,
            ))) == Flow::Stop
            {
                return Some(to);
            }
        }
        cut?;
        first = false;
        start = start.saturating_add(len).saturating_add(2);
    }
}

impl<const P: usize> ParserN<P> {
    /// Ground state from `i`: one text run, one control, or the rest of a held scalar.
    pub(super) fn ground<S: Sink + ?Sized>(&mut self, input: &[u8], i: usize, sink: &mut S) -> Go {
        let mut at = i;
        if self.tail_len > 0 {
            match self.finish_tail(input, at, sink) {
                Tail::Wait => return Go::On(input.len()),
                Tail::Done(n) => at = n,
                Tail::Stop(n) => return Go::Stop(n),
            }
        }
        let Some(rest) = input.get(at..) else {
            return Go::On(input.len());
        };
        let Some(&first) = rest.first() else {
            return Go::On(at);
        };
        // A control first (every sequence start) needs no scan.
        if first < 0x20 || first == 0x7F {
            return self.ground_control(first, at, sink);
        }
        let scanned = scan(rest);
        #[cfg(any(test, feature = "work-counters"))]
        SCANNED_BYTES.with(|c| c.set(c.get().saturating_add(scanned.ctl() as u64)));
        self.text_run(rest, scanned, at, sink)
    }

    fn ground_control<S: Sink + ?Sized>(&mut self, b: u8, at: usize, sink: &mut S) -> Go {
        let next = at.saturating_add(1);
        match classify(b) {
            Class::Esc => {
                self.begin_escape_from_ground();
                Go::On(next)
            }
            Class::Can | Class::Sub | Class::Del => Go::On(next),
            _ => go(sink.event(Event::Control(b)), next),
        }
    }

    /// Validates the text of `rest` (up to the scan's end) as UTF-8, emitting text, U+FFFD for each invalid
    /// subpart (Unicode maximal subparts, as `std` reports them) and holding a scalar cut by the end of the input.
    fn text_run<S: Sink + ?Sized>(
        &mut self,
        rest: &[u8],
        scanned: Scanned<'_>,
        at: usize,
        sink: &mut S,
    ) -> Go {
        let end = scanned.ctl();
        let run = rest.get(..end).unwrap_or(&[]);
        let interrupted = end < rest.len();
        let mut known = Some(scanned);
        let mut off = 0usize;
        let mut after_error = false;
        while off < run.len() {
            let chunk = run.get(off..).unwrap_or(&[]);
            let base = at.saturating_add(off);
            // The scan describes the first chunk only; after a C1 cut or an invalid subpart nothing is trusted.
            let (prefix, check_c1) = match known.take() {
                Some(s) => (s.printable(), s.maybe_c1()),
                None => (Printable::EMPTY, true),
            };
            let lead = prefix.len();
            let tail = chunk.get(lead..).unwrap_or(&[]);
            match validate(tail, after_error) {
                Ok(text) => {
                    if let Some(n) = emit_text(chunk, prefix, text, check_c1, sink) {
                        return Go::Stop(base.saturating_add(n));
                    }
                    break;
                }
                Err(e) => {
                    after_error = true;
                    let good = e.valid_up_to();
                    let head = tail
                        .get(..good)
                        .and_then(|h| {
                            #[cfg(test)]
                            count_validated(h.len());
                            simdutf8::basic::from_utf8(h).ok()
                        })
                        .unwrap_or("");
                    if let Some(n) = emit_text(chunk, prefix, head, check_c1, sink) {
                        return Go::Stop(base.saturating_add(n));
                    }
                    let good = lead.saturating_add(good);
                    let Some(bad_len) = e.error_len() else {
                        if !interrupted {
                            self.hold(chunk.get(good..).unwrap_or(&[]));
                            return Go::On(at.saturating_add(end));
                        }
                        off = run.len();
                        if self.replacement(sink) {
                            return Go::Stop(at.saturating_add(end));
                        }
                        continue;
                    };
                    off = off.saturating_add(good).saturating_add(bad_len);
                    if self.replacement(sink) {
                        return Go::Stop(at.saturating_add(off));
                    }
                }
            }
        }
        Go::On(at.saturating_add(end))
    }

    /// Emits one U+FFFD and counts it; true when the sink stopped.
    fn replacement<S: Sink + ?Sized>(&mut self, sink: &mut S) -> bool {
        bump(&mut self.stats.replacement_chars);
        sink.event(Event::Text(Text::new(REPLACEMENT))) == Flow::Stop
    }

    /// Keeps the cut scalar `bytes` (at most three) for the next feed.
    fn hold(&mut self, bytes: &[u8]) {
        for (slot, b) in self.tail.iter_mut().zip(bytes) {
            *slot = *b;
        }
        self.tail_len = u8::try_from(bytes.len().min(self.tail.len())).unwrap_or(0);
    }

    /// Completes the held scalar from `input[at..]`, or settles it as U+FFFD when the next byte cannot continue it.
    fn finish_tail<S: Sink + ?Sized>(&mut self, input: &[u8], at: usize, sink: &mut S) -> Tail {
        let mut idx = at;
        loop {
            let Some(&b) = input.get(idx) else {
                return Tail::Wait;
            };
            let held_len = usize::from(self.tail_len);
            let (lo, hi) = continuation_range(self.held());
            if !(lo..=hi).contains(&b) {
                self.tail_len = 0;
                if self.replacement(sink) {
                    return Tail::Stop(idx);
                }
                return Tail::Done(idx);
            }
            let mut scalar = [0u8; 4];
            for (slot, held) in scalar.iter_mut().zip(self.held()) {
                *slot = *held;
            }
            if let Some(slot) = scalar.get_mut(held_len) {
                *slot = b;
            }
            idx = idx.saturating_add(1);
            let len = held_len.saturating_add(1);
            let lead = scalar.first().copied().unwrap_or(0);
            if len == scalar_len(lead) {
                self.tail_len = 0;
                let scalar_bytes = scalar.get(..len).unwrap_or(&[]);
                let text = std::str::from_utf8(scalar_bytes).unwrap_or("");
                if emit_text(scalar_bytes, Printable::EMPTY, text, true, sink).is_some() {
                    return Tail::Stop(idx);
                }
                return Tail::Done(idx);
            }
            if let Some(slot) = self.tail.get_mut(held_len) {
                *slot = b;
            }
            self.tail_len = u8::try_from(len).unwrap_or(0);
        }
    }
}
