//! Ground state: text runs, the UTF-8 tail and removal of C1 scalars.

use super::event::{Event, Flow, Sink};
use super::machine::{go, Go, ParserN};
use super::stats::bump;
use super::table::{classify, Class};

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

/// Offset of the first C1 scalar (`C2 80..=C2 9F`) in valid UTF-8, if any.
fn next_c1(bytes: &[u8]) -> Option<usize> {
    let mut from = 0usize;
    loop {
        let rest = bytes.get(from..)?;
        let found = rest.iter().position(|&b| b == 0xC2)?;
        let at = from.saturating_add(found);
        if matches!(bytes.get(at.saturating_add(1)), Some(0x80..=0x9F)) {
            return Some(at);
        }
        from = at.saturating_add(1);
    }
}

/// Emits `text` as one event per stretch between C1 scalars, which are dropped.
///
/// Returns `Some(offset)` when the sink stopped: the offset just after the stretch that was emitted.
fn emit_text<S: Sink + ?Sized>(text: &str, sink: &mut S) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut start = 0usize;
    loop {
        let rest = bytes.get(start..).unwrap_or(&[]);
        let cut = next_c1(rest);
        let len = cut.unwrap_or(rest.len());
        if len > 0 {
            // Cuts fall on scalar starts of valid UTF-8, so slicing the `str` checks boundaries without revalidating.
            let piece = text.get(start..start.saturating_add(len)).unwrap_or("");
            if sink.event(Event::Text(piece)) == Flow::Stop {
                return Some(start.saturating_add(len));
            }
        }
        cut?;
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
        let end = rest
            .iter()
            .position(|&b| b < 0x20 || b == 0x7F)
            .unwrap_or(rest.len());
        if end == 0 {
            return self.ground_control(first, at, sink);
        }
        self.text_run(rest, end, at, sink)
    }

    fn ground_control<S: Sink + ?Sized>(&mut self, b: u8, at: usize, sink: &mut S) -> Go {
        let next = at.saturating_add(1);
        match classify(b) {
            Class::Esc => {
                self.begin_escape();
                Go::On(next)
            }
            Class::Can | Class::Sub | Class::Del => Go::On(next),
            _ => go(sink.event(Event::Control(b)), next),
        }
    }

    /// Validates `rest[..end]` as UTF-8, emitting text, U+FFFD for each invalid subpart (Unicode maximal
    /// subparts, as `std` reports them) and holding a scalar cut by the end of the input.
    fn text_run<S: Sink + ?Sized>(
        &mut self,
        rest: &[u8],
        end: usize,
        at: usize,
        sink: &mut S,
    ) -> Go {
        let run = rest.get(..end).unwrap_or(&[]);
        let interrupted = end < rest.len();
        let mut off = 0usize;
        while off < run.len() {
            let chunk = run.get(off..).unwrap_or(&[]);
            let base = at.saturating_add(off);
            // `basic` is the fast accept path; only a failure pays for `std`, whose error carries the position.
            let checked = simdutf8::basic::from_utf8(chunk).or_else(|_| std::str::from_utf8(chunk));
            match checked {
                Ok(text) => {
                    if let Some(n) = emit_text(text, sink) {
                        return Go::Stop(base.saturating_add(n));
                    }
                    break;
                }
                Err(e) => {
                    let good = e.valid_up_to();
                    let head = chunk
                        .get(..good)
                        .and_then(|h| simdutf8::basic::from_utf8(h).ok())
                        .unwrap_or("");
                    if let Some(n) = emit_text(head, sink) {
                        return Go::Stop(base.saturating_add(n));
                    }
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
        sink.event(Event::Text(REPLACEMENT)) == Flow::Stop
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
                let text = scalar
                    .get(..len)
                    .and_then(|h| std::str::from_utf8(h).ok())
                    .unwrap_or("");
                if emit_text(text, sink).is_some() {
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
