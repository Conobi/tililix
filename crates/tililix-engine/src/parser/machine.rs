//! The parser: one small struct, `feed`, the consistency invariant and the escape, CSI and DCS-header steps.

use super::csi::{drops_empty_tail, CsiBuf, Phase, Refusal};
use super::event::{Csi, Esc, Event, Flow, Leader, SepSet, Sink};
use super::kinds::{dcs_kind, Handling, StrKind};
use super::limits::{ValidatedLimits, MAX_INTERMEDIATES, MAX_PARAMS, STRING_BUFFER_MAX};
use super::stats::{bump, ParserStats};
#[cfg(any(test, feature = "harness"))]
use super::table::Role;
use super::table::{classify, Class, State};

/// The live fields of the string being framed; one value, shared by every string state.
///
/// Every field outside the current state's role is at its `IDLE` value, which makes equality and
/// `consistent` a plain comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StringCur {
    pub(super) kind: Option<StrKind>,
    pub(super) budget: u32,
    pub(super) count: u32,
    pub(super) num: u16,
    pub(super) digits: u8,
    pub(super) num_ok: bool,
}

impl StringCur {
    pub(super) const IDLE: StringCur = StringCur {
        kind: None,
        budget: 0,
        count: 0,
        num: 0,
        digits: 0,
        num_ok: true,
    };
}

/// Where `feed` goes next: on at an index, or stop with this many bytes consumed.
#[derive(Clone, Copy, Debug)]
pub(super) enum Go {
    On(usize),
    Stop(usize),
}

/// `Stop` only when the sink asked for it; `AbortStream` is not a stop.
pub(super) fn go(flow: Flow, next: usize) -> Go {
    if flow == Flow::Stop {
        Go::Stop(next)
    } else {
        Go::On(next)
    }
}

/// The VT parser with room for `P` CSI parameters; production uses [`Parser`].
///
/// Memory is fixed at construction: the string buffer is allocated once at `STRING_BUFFER_MAX` and never
/// grows, because validated budgets keep every buffered string within it.
///
/// Invariant, ground-collector-clean: in `Ground` and `Escape` the collector, the string cursor and the buffer
/// are idle. Every path into `Ground` leaves them so; only an ESC from a non-ground state resets.
#[derive(Debug)]
pub struct ParserN<const P: usize> {
    pub(super) state: State,
    pub(super) resume: State,
    pub(super) tail: [u8; 3],
    pub(super) tail_len: u8,
    pub(super) csi: CsiBuf<P>,
    pub(super) cur: StringCur,
    pub(super) buf: Vec<u8>,
    pub(super) stats: ParserStats,
}

/// The production parser: 32 CSI parameters.
pub type Parser = ParserN<MAX_PARAMS>;

impl<const P: usize> Default for ParserN<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const P: usize> Clone for ParserN<P> {
    fn clone(&self) -> Self {
        let mut buf = Vec::with_capacity(STRING_BUFFER_MAX);
        buf.extend_from_slice(&self.buf);
        ParserN {
            state: self.state,
            resume: self.resume,
            tail: self.tail,
            tail_len: self.tail_len,
            csi: self.csi.clone(),
            cur: self.cur,
            buf,
            stats: self.stats,
        }
    }
}

/// Equality of the live state only: the statistics and the dead fields of the current state are ignored, so
/// two parsers that saw the same bytes cut differently compare equal.
impl<const P: usize> PartialEq for ParserN<P> {
    fn eq(&self, other: &Self) -> bool {
        if self.state != other.state {
            return false;
        }
        match self.state {
            State::Ground => self.held() == other.held(),
            State::Escape | State::CsiIgnore => true,
            State::EscapeIntermediate
            | State::CsiEntry
            | State::CsiParam
            | State::CsiIntermediate
            | State::DcsEntry
            | State::DcsParam
            | State::DcsIntermediate => self.csi.live_eq(&other.csi),
            State::StringEsc => self.resume == other.resume && self.string_eq(other, self.resume),
            string => self.string_eq(other, string),
        }
    }
}

impl<const P: usize> Eq for ParserN<P> {}

/// What one pass over a plain CSI body found; the parameter values are already in the collector's slots.
struct OnePass {
    leader: Option<Leader>,
    count: usize,
    inter: [u8; MAX_INTERMEDIATES],
    inter_len: usize,
    fin: u8,
    /// Bytes consumed after `ESC [`, the final byte included.
    len: usize,
}

// Parameter writes (and refused ones) `csi_one_pass` has made on this thread, for the constant-work tests and gates.
#[cfg(any(test, feature = "work-counters"))]
thread_local! {
    pub(super) static CSI_PARAM_STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

impl<const P: usize> ParserN<P> {
    /// A parser in ground state; allocates the one string buffer.
    pub fn new() -> Self {
        ParserN {
            state: State::Ground,
            resume: State::Ground,
            tail: [0; 3],
            tail_len: 0,
            csi: CsiBuf::new(),
            cur: StringCur::IDLE,
            buf: Vec::with_capacity(STRING_BUFFER_MAX),
            stats: ParserStats::default(),
        }
    }

    /// Drops a half-received sequence, string or cut scalar and returns to ground; the counters stay.
    pub fn reset_stream(&mut self) {
        self.start(State::Ground);
        self.resume = State::Ground;
        self.tail_len = 0;
    }

    /// The counters since construction.
    pub fn stats(&self) -> &ParserStats {
        &self.stats
    }

    /// True between sequences with no scalar cut at the end of the last feed.
    pub fn is_ground(&self) -> bool {
        self.state == State::Ground && self.tail_len == 0
    }

    /// The bytes of a UTF-8 scalar cut at the end of the last feed.
    pub(super) fn held(&self) -> &[u8] {
        self.tail.get(..usize::from(self.tail_len)).unwrap_or(&[])
    }

    fn string_eq(&self, other: &Self, string: State) -> bool {
        let dcs = string == State::DcsSmall;
        self.cur == other.cur && self.buf == other.buf && (!dcs || self.csi.live_eq(&other.csi))
    }

    /// The structural invariant every reachable parser satisfies; `feed` preserves it.
    ///
    /// Bounds on the collector, the held bytes and the buffer, and the shape of `cur` for the state's role.
    /// Public only for tests and the `harness` feature; the engine's proptest tests check it.
    #[cfg(any(test, feature = "harness"))]
    pub fn consistent(&self) -> bool {
        let count = usize::try_from(self.cur.count).unwrap_or(usize::MAX);
        let held_ok = usize::from(self.tail_len) <= self.tail.len()
            && (self.tail_len == 0 || self.state == State::Ground);
        let csi_ok = self.csi.params_len <= P && self.csi.inter_len <= MAX_INTERMEDIATES;
        let string = if self.state == State::StringEsc {
            self.resume
        } else {
            self.state
        };
        let resume_ok = self.state != State::StringEsc || self.resume.is_string();
        let cur = &self.cur;
        let shape_ok = match string.role() {
            None => cur == &StringCur::IDLE && self.buf.is_empty(),
            Some(Role::Undecided) => {
                cur.kind.is_none() && cur.count == 0 && self.buf.is_empty() && cur.digits <= 5
            }
            Some(Role::Small) => {
                cur.kind.is_some_and(|k| !k.is_stream())
                    && cur.count <= cur.budget
                    && self.buf.len() == count
                    && count <= STRING_BUFFER_MAX
            }
            Some(Role::Stream) => {
                cur.kind.is_some_and(StrKind::is_stream)
                    && cur.count <= cur.budget
                    && self.buf.is_empty()
            }
            Some(Role::Skip) => cur == &StringCur::IDLE && self.buf.is_empty(),
        };
        let clean_ok = !matches!(self.state, State::Ground | State::Escape) || self.csi.is_idle();
        held_ok
            && csi_ok
            && clean_ok
            && resume_ok
            && shape_ok
            && self.buf.capacity() >= STRING_BUFFER_MAX
    }

    /// Feeds `input`, sending events to `sink`; returns the number of bytes consumed.
    ///
    /// The whole input is consumed unless the sink answered [`Flow::Stop`]. A stop takes effect at the end of
    /// the byte that completed the event, so feeding the rest continues exactly. Two events are completed by
    /// the byte after them: a `U+FFFD` for a cut scalar, and the `Abort(Cancelled)` of a stream cut by ESC.
    /// Their stop leaves that byte unconsumed, and the return value can then be smaller than the bytes that
    /// completed the event, even `0`.
    pub fn feed<S: Sink + ?Sized>(
        &mut self,
        input: &[u8],
        limits: &ValidatedLimits,
        sink: &mut S,
    ) -> usize {
        let consumed = self.feed_bytes(input, limits, sink);
        // Test and harness builds only (`consistent` is not compiled otherwise), and only in debug.
        #[cfg(any(test, feature = "harness"))]
        debug_assert!(self.consistent(), "parser invariant broken by a feed");
        consumed
    }

    /// The loop behind [`feed`](Self::feed).
    pub(super) fn feed_bytes<S: Sink + ?Sized>(
        &mut self,
        input: &[u8],
        limits: &ValidatedLimits,
        sink: &mut S,
    ) -> usize {
        let mut i = 0usize;
        while i < input.len() {
            let next = match self.state {
                State::Ground => self.ground(input, i, sink),
                state if state.is_string() => self.string(input, i, limits, sink),
                _ => self.step(input, i, limits, sink),
            };
            match next {
                Go::On(n) => i = n,
                Go::Stop(n) => return n,
            }
        }
        input.len()
    }

    /// Returns to ground and clears the collector, the string fields and the buffer.
    pub(super) fn return_to_ground(&mut self) {
        self.start(State::Ground);
    }

    /// Enters `state` with every collector and string field at its idle value.
    pub(super) fn start(&mut self, state: State) {
        self.state = state;
        self.csi.reset();
        self.cur = StringCur::IDLE;
        self.buf.clear();
    }

    /// An ESC byte inside a sequence or string: resets the collector, the string cursor and the buffer.
    pub(super) fn begin_escape(&mut self) {
        self.start(State::Escape);
    }

    /// An ESC byte in ground state: the collector is idle already, so only the state changes.
    pub(super) fn begin_escape_from_ground(&mut self) {
        self.state = State::Escape;
    }

    /// One byte in an escape, CSI or DCS-header state (and `StringEsc`).
    pub(super) fn step<S: Sink + ?Sized>(
        &mut self,
        input: &[u8],
        i: usize,
        lim: &ValidatedLimits,
        sink: &mut S,
    ) -> Go {
        let Some(&b) = input.get(i) else {
            return Go::On(input.len());
        };
        let next = i.saturating_add(1);
        if self.state == State::StringEsc {
            return self.string_esc(b, i, lim, sink);
        }
        match classify(b) {
            Class::Esc => {
                self.begin_escape();
                return Go::On(next);
            }
            Class::Can | Class::Sub => {
                self.return_to_ground();
                return Go::On(next);
            }
            Class::High => {
                bump(&mut self.stats.cancelled_by_high_byte);
                self.return_to_ground();
                return Go::On(i);
            }
            _ => {}
        }
        match self.state {
            State::Escape | State::EscapeIntermediate => self.escape_byte(b, input, next, sink),
            State::CsiEntry | State::CsiParam | State::CsiIntermediate => {
                self.csi_byte(b, next, sink)
            }
            State::CsiIgnore => self.csi_ignore_byte(b, next, sink),
            State::DcsEntry | State::DcsParam | State::DcsIntermediate => {
                self.dcs_header_byte(b, next, lim)
            }
            _ => Go::On(next),
        }
    }

    fn escape_byte<S: Sink + ?Sized>(
        &mut self,
        b: u8,
        input: &[u8],
        next: usize,
        sink: &mut S,
    ) -> Go {
        match classify(b) {
            Class::Bel | Class::C0 => go(sink.event(Event::Control(b)), next),
            Class::Del => Go::On(next),
            Class::Inter => {
                if self.csi.inter_len >= MAX_INTERMEDIATES {
                    if !self.csi.refused {
                        self.csi.refused = true;
                        bump(&mut self.stats.esc_intermediates_dropped);
                    }
                } else {
                    self.csi.push_inter(b);
                }
                self.state = State::EscapeIntermediate;
                Go::On(next)
            }
            _ => self.esc_final(b, input, next, sink),
        }
    }

    /// The final byte of an escape: opens CSI/OSC/DCS/APC/SOS/PM, or dispatches an `Esc` event.
    fn esc_final<S: Sink + ?Sized>(
        &mut self,
        b: u8,
        input: &[u8],
        next: usize,
        sink: &mut S,
    ) -> Go {
        if self.csi.refused {
            self.return_to_ground();
            return Go::On(next);
        }
        if self.state == State::Escape {
            let opens = match b {
                b'[' => {
                    if let Some(done) = self.try_fast_csi(input, next, sink) {
                        return done;
                    }
                    bump(&mut self.stats.slow_csi);
                    Some(State::CsiEntry)
                }
                b']' => Some(State::OscNumber),
                b'P' => Some(State::DcsEntry),
                b'_' => Some(State::ApcFirst),
                b'X' | b'^' => Some(State::SosPmSkip),
                _ => None,
            };
            if let Some(state) = opens {
                self.start(state);
                return Go::On(next);
            }
        }
        let flow = sink.event(Event::Esc(Esc {
            intermediates: self.csi.inter_slice(),
            final_byte: b,
        }));
        self.return_to_ground();
        go(flow, next)
    }

    /// Handles a whole plain CSI sequence in the current input in one pass; `None` when it is not entirely here
    /// or holds anything the byte-wise machine must judge (a colon, a refusal, intermediates after a leader, a byte
    /// outside the CSI classes).
    ///
    /// A `None` leaves the machine untouched, so it restarts the sequence byte by byte and the result is the
    /// same as never trying. The pass touches no collector field but parameter slots, so it needs no reset.
    fn try_fast_csi<S: Sink + ?Sized>(
        &mut self,
        input: &[u8],
        next: usize,
        sink: &mut S,
    ) -> Option<Go> {
        let one = self.csi_one_pass(input.get(next..)?)?;
        bump(&mut self.stats.fast_csi);
        let flow = sink.event(Event::Csi(Csi {
            leader: one.leader,
            params: self.csi.params.get(..one.count).unwrap_or(&[]),
            colons: SepSet(0),
            intermediates: one.inter.get(..one.inter_len).unwrap_or(&[]),
            final_byte: one.fin,
        }));
        self.state = State::Ground;
        Some(go(flow, next.saturating_add(one.len)))
    }

    /// One loop over the body: a value (saturated at `u16::MAX`), a count, the leader and the intermediates in
    /// locals; each parameter slot is written once, when its `;` or the final byte ends it.
    // Inlined so the engine gate's wiring ratio sees the same code as the decode-only subject.
    #[inline(always)]
    fn csi_one_pass(&mut self, rest: &[u8]) -> Option<OnePass> {
        let mut value = 0u32;
        let mut count = 0usize;
        let mut started = false;
        let mut leader = None;
        let mut inter = [0u8; MAX_INTERMEDIATES];
        let mut inter_len = 0usize;
        for (i, &b) in rest.iter().enumerate() {
            match b {
                b'0'..=b'9' if inter_len == 0 => {
                    started = true;
                    value = value
                        .saturating_mul(10)
                        .saturating_add(u32::from(b.wrapping_sub(b'0')))
                        .min(u32::from(u16::MAX));
                }
                b';' if inter_len == 0 => {
                    started = true;
                    self.store_param(count, value)?;
                    count = count.saturating_add(1);
                    value = 0;
                }
                // Only without a leader: a `u` form drops a parameter left empty before its intermediates, which the
                // final byte would have to look past, so a led sequence with intermediates is the byte-wise machine's.
                0x20..=0x2F if leader.is_none() => {
                    *inter.get_mut(inter_len)? = b;
                    inter_len = inter_len.saturating_add(1);
                }
                0x3C..=0x3F if i == 0 => leader = Leader::from_byte(b),
                0x40..=0x7E => {
                    let empty_tail = i.checked_sub(1).and_then(|j| rest.get(j)) == Some(&b';');
                    if started && !(empty_tail && drops_empty_tail(leader, b)) {
                        self.store_param(count, value)?;
                        count = count.saturating_add(1);
                    }
                    return Some(OnePass {
                        leader,
                        count,
                        inter,
                        inter_len,
                        fin: b,
                        len: i.saturating_add(1),
                    });
                }
                _ => return None,
            }
        }
        None
    }

    /// Stores one saturated parameter; `None` when the slots are full (the byte-wise machine then refuses it).
    // Inlined: it runs once per parameter inside the one-pass loop, where a call would cost more than the store.
    #[inline(always)]
    fn store_param(&mut self, at: usize, value: u32) -> Option<()> {
        #[cfg(any(test, feature = "work-counters"))]
        CSI_PARAM_STEPS.with(|c| c.set(c.get().saturating_add(1)));
        *self.csi.params.get_mut(at)? = u16::try_from(value).unwrap_or(u16::MAX);
        Some(())
    }

    fn count_refusal(&mut self, refusal: Refusal) {
        let counter = match refusal {
            Refusal::Malformed => &mut self.stats.csi_malformed,
            Refusal::Intermediates => &mut self.stats.csi_intermediates_dropped,
            Refusal::Params => &mut self.stats.csi_params_dropped,
        };
        bump(counter);
    }

    fn csi_byte<S: Sink + ?Sized>(&mut self, b: u8, next: usize, sink: &mut S) -> Go {
        match classify(b) {
            Class::Bel | Class::C0 => go(sink.event(Event::Control(b)), next),
            Class::Del => Go::On(next),
            Class::Final => self.dispatch_csi(b, next, sink),
            _ => {
                match self.csi.push(b, Phase::of(self.state), false) {
                    Ok(phase) => self.state = phase.state(false),
                    Err(refusal) => {
                        self.count_refusal(refusal);
                        self.state = State::CsiIgnore;
                    }
                }
                Go::On(next)
            }
        }
    }

    /// Emits the CSI event unless a colon sits where only SGR may have one, then returns to ground.
    fn dispatch_csi<S: Sink + ?Sized>(&mut self, final_byte: u8, next: usize, sink: &mut S) -> Go {
        let flow = if self.csi.colon_ok(final_byte) {
            sink.event(Event::Csi(self.csi.csi(final_byte)))
        } else {
            bump(&mut self.stats.csi_colon_dropped);
            Flow::Continue
        };
        self.return_to_ground();
        go(flow, next)
    }

    fn csi_ignore_byte<S: Sink + ?Sized>(&mut self, b: u8, next: usize, sink: &mut S) -> Go {
        match classify(b) {
            Class::Bel | Class::C0 => go(sink.event(Event::Control(b)), next),
            Class::Final => {
                self.return_to_ground();
                Go::On(next)
            }
            _ => Go::On(next),
        }
    }

    /// A byte of a DCS header; the final byte decides whether a payload is kept.
    fn dcs_header_byte(&mut self, b: u8, next: usize, lim: &ValidatedLimits) -> Go {
        match classify(b) {
            Class::Bel | Class::C0 | Class::Del => {}
            Class::Final => {
                self.csi.final_byte = b;
                match dcs_kind(self.csi.inter_slice(), b) {
                    Handling::Small(kind) => self.enter_small(State::DcsSmall, kind, lim),
                    _ => self.skip_current(State::DcsIgnore),
                }
            }
            _ => match self.csi.push(b, Phase::of(self.state), true) {
                Ok(phase) => self.state = phase.state(true),
                Err(_) => {
                    bump(&mut self.stats.dcs_header_dropped);
                    self.skip_current(State::DcsIgnore);
                }
            },
        }
        Go::On(next)
    }
}
