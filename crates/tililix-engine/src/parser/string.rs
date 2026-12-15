//! The string framer: OSC, DCS payloads, APC, SOS and PM, with latched budgets and streamed payloads.
//!
//! Each string is decided once, when its kind is known: small kinds buffer up to their budget, stream kinds
//! hand borrowed slices of the input to the sink, everything else is skipped without buffering. The budget is
//! copied into `cur` at that moment, so lowering a limit never reaches a string in flight.

use super::event::{AbortReason, Dcs, Event, Flow, Osc, Sink, StreamEvent, Terminator};
use super::kinds::{apc_kind, osc_kind, Handling, StrKind};
use super::limits::ValidatedLimits;
use super::machine::{go, Go, ParserN, StringCur};
use super::table::{classify, Class, Role, State};

/// Bytes that end a payload run in `state`; everything before the first one is payload (or discarded).
fn interrupts(state: State, b: u8) -> bool {
    match state {
        State::OscSmall | State::OscStream => b < 0x20,
        State::OscSkip => matches!(b, 0x07 | 0x18 | 0x1A | 0x1B),
        State::DcsSmall => matches!(b, 0x18 | 0x1A | 0x1B | 0x7F),
        _ => matches!(b, 0x18 | 0x1A | 0x1B),
    }
}

/// The skip state a string in `state` falls into when it is refused, over budget or aborted.
fn skip_of(state: State) -> State {
    match state {
        State::OscNumber | State::OscSmall | State::OscStream => State::OscSkip,
        State::DcsSmall => State::DcsIgnore,
        State::ApcFirst | State::ApcStream => State::ApcSkip,
        other => other,
    }
}

impl<const P: usize> ParserN<P> {
    /// A string state from `i`: the digits of an OSC number and the APC selector one byte at a time, payload in
    /// bulk up to the next interrupting byte.
    pub(super) fn string<S: Sink + ?Sized>(
        &mut self,
        input: &[u8],
        i: usize,
        lim: &ValidatedLimits,
        sink: &mut S,
    ) -> Go {
        if matches!(self.state, State::OscNumber | State::ApcFirst) {
            return self.string_byte(input, i, lim, sink);
        }
        let rest = input.get(i..).unwrap_or(&[]);
        let state = self.state;
        let end = rest
            .iter()
            .position(|&b| interrupts(state, b))
            .unwrap_or(rest.len());
        if end > 0 {
            let run = rest.get(..end).unwrap_or(&[]);
            if let Some(stop) = self.payload(run, i, sink) {
                return stop;
            }
        }
        let at = i.saturating_add(end);
        if end >= rest.len() {
            return Go::On(at);
        }
        self.string_byte(input, at, lim, sink)
    }

    /// Room left in the latched budget, in bytes.
    fn room(&self) -> usize {
        usize::try_from(self.cur.budget.saturating_sub(self.cur.count)).unwrap_or(usize::MAX)
    }

    fn add_count(&mut self, taken: usize) {
        self.cur.count = self
            .cur
            .count
            .saturating_add(u32::try_from(taken).unwrap_or(u32::MAX));
    }

    /// Takes a payload run; `Some` only when the sink stopped.
    fn payload<S: Sink + ?Sized>(&mut self, run: &[u8], i: usize, sink: &mut S) -> Option<Go> {
        match self.state.role() {
            Some(Role::Small) => {
                let take = run.len().min(self.room());
                self.buf.extend_from_slice(run.get(..take).unwrap_or(&[]));
                self.add_count(take);
                self.stats.buffer_peak = self.stats.buffer_peak.max(self.buf.len());
                if take < run.len() {
                    self.over_budget();
                }
                None
            }
            Some(Role::Stream) => self.stream_payload(run, i, sink),
            _ => None,
        }
    }

    fn stream_payload<S: Sink + ?Sized>(
        &mut self,
        run: &[u8],
        i: usize,
        sink: &mut S,
    ) -> Option<Go> {
        let take = run.len().min(self.room());
        if take > 0 {
            self.add_count(take);
            let part = run.get(..take).unwrap_or(&[]);
            match sink.event(Event::Stream(StreamEvent::Data(part))) {
                Flow::Continue => {}
                Flow::Stop => return Some(Go::Stop(i.saturating_add(take))),
                Flow::AbortStream => {
                    self.sink_abort();
                    return None;
                }
            }
        }
        if take < run.len() {
            let flow = sink.event(Event::Stream(StreamEvent::Abort(AbortReason::OverBudget)));
            self.over_budget();
            if flow == Flow::Stop {
                return Some(Go::Stop(i.saturating_add(run.len())));
            }
        }
        None
    }

    /// One byte that interrupts a payload run, or any byte of an OSC number or APC selector.
    fn string_byte<S: Sink + ?Sized>(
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
        let state = self.state;
        match classify(b) {
            Class::Esc => {
                self.resume = state;
                self.state = State::StringEsc;
                return Go::On(next);
            }
            Class::Can | Class::Sub => {
                self.stats.strings_cancelled = self.stats.strings_cancelled.saturating_add(1);
                let flow = self.cancel_string(state, sink);
                self.return_to_ground();
                return go(flow, next);
            }
            Class::Bel
                if matches!(
                    state,
                    State::OscNumber | State::OscSmall | State::OscStream | State::OscSkip
                ) =>
            {
                return self.finish_string(state, Terminator::Bel, next, sink);
            }
            _ => {}
        }
        match state {
            State::OscNumber => self.osc_number_byte(b, next, lim, sink),
            State::ApcFirst => self.apc_first_byte(b, next, lim, sink),
            _ => Go::On(next),
        }
    }

    fn osc_number_byte<S: Sink + ?Sized>(
        &mut self,
        b: u8,
        next: usize,
        lim: &ValidatedLimits,
        sink: &mut S,
    ) -> Go {
        match classify(b) {
            Class::Digit => {
                let cur = &mut self.cur;
                if cur.digits == 1 && cur.num == 0 {
                    cur.num_ok = false;
                }
                cur.digits = cur.digits.saturating_add(1).min(5);
                if cur.digits > 4 {
                    cur.num_ok = false;
                }
                let wide = u32::from(cur.num)
                    .saturating_mul(10)
                    .saturating_add(u32::from(b.wrapping_sub(b'0')));
                cur.num = u16::try_from(wide.min(u32::from(u16::MAX))).unwrap_or(u16::MAX);
                Go::On(next)
            }
            Class::Semi => {
                let cur = self.cur;
                if cur.digits == 0 || !cur.num_ok {
                    self.skip_current(State::OscSkip);
                    return Go::On(next);
                }
                match osc_kind(cur.num) {
                    Handling::Small(kind) => {
                        self.enter_small(State::OscSmall, kind, lim);
                        Go::On(next)
                    }
                    Handling::Stream(kind) => {
                        self.begin_stream(State::OscStream, kind, next, lim, sink)
                    }
                    Handling::Skip => {
                        self.skip_current(State::OscSkip);
                        Go::On(next)
                    }
                }
            }
            _ => {
                self.skip_current(State::OscSkip);
                Go::On(next)
            }
        }
    }

    fn apc_first_byte<S: Sink + ?Sized>(
        &mut self,
        b: u8,
        next: usize,
        lim: &ValidatedLimits,
        sink: &mut S,
    ) -> Go {
        match apc_kind(b) {
            Handling::Stream(kind) => self.begin_stream(State::ApcStream, kind, next, lim, sink),
            _ => {
                self.skip_current(State::ApcSkip);
                Go::On(next)
            }
        }
    }

    /// Latches the budget of a small kind and starts buffering.
    pub(super) fn enter_small(&mut self, state: State, kind: StrKind, lim: &ValidatedLimits) {
        self.state = state;
        self.cur.kind = Some(kind);
        self.cur.budget = lim.get().budget(kind);
        self.cur.count = 0;
        self.buf.clear();
    }

    /// Latches the budget of a stream kind and sends `Begin`; a sink answer of `AbortStream` skips the stream.
    fn begin_stream<S: Sink + ?Sized>(
        &mut self,
        state: State,
        kind: StrKind,
        next: usize,
        lim: &ValidatedLimits,
        sink: &mut S,
    ) -> Go {
        self.state = state;
        self.cur.kind = Some(kind);
        self.cur.budget = lim.get().budget(kind);
        self.cur.count = 0;
        self.buf.clear();
        let Some(stream) = kind.stream() else {
            return Go::On(next);
        };
        match sink.event(Event::Stream(StreamEvent::Begin(stream))) {
            Flow::Continue => Go::On(next),
            Flow::Stop => Go::Stop(next),
            Flow::AbortStream => {
                self.sink_abort();
                Go::On(next)
            }
        }
    }

    /// The sink refused the rest of a stream: skip it, count it, send nothing more.
    fn sink_abort(&mut self) {
        self.stats.streams_aborted_by_sink = self.stats.streams_aborted_by_sink.saturating_add(1);
        self.skip_current(skip_of(self.state));
    }

    /// The string went over its budget: count it per kind and skip the rest.
    fn over_budget(&mut self) {
        if let Some(kind) = self.cur.kind {
            if let Some(counter) = self.stats.strings_over_budget.get_mut(kind.index()) {
                *counter = counter.saturating_add(1);
            }
        }
        self.skip_current(skip_of(self.state));
    }

    /// Enters a skip `state` with nothing buffered and no budget.
    pub(super) fn skip_current(&mut self, state: State) {
        self.state = state;
        self.cur = StringCur::IDLE;
        self.buf.clear();
    }

    /// The abort event of a cancelled stream; a non-stream string has none.
    fn cancel_string<S: Sink + ?Sized>(&mut self, state: State, sink: &mut S) -> Flow {
        if matches!(state, State::OscStream | State::ApcStream) {
            let flow = sink.event(Event::Stream(StreamEvent::Abort(AbortReason::Cancelled)));
            if flow == Flow::Stop {
                return Flow::Stop;
            }
        }
        Flow::Continue
    }

    /// Dispatches the finished string of `state` with `term`, then returns to ground.
    fn finish_string<S: Sink + ?Sized>(
        &mut self,
        state: State,
        term: Terminator,
        next: usize,
        sink: &mut S,
    ) -> Go {
        let flow = match state {
            State::OscNumber => {
                let cur = self.cur;
                if cur.digits > 0 && cur.num_ok && matches!(osc_kind(cur.num), Handling::Small(_)) {
                    sink.event(Event::Osc(Osc {
                        number: cur.num,
                        payload: &[],
                        terminator: term,
                    }))
                } else {
                    Flow::Continue
                }
            }
            State::OscSmall => sink.event(Event::Osc(Osc {
                number: self.cur.num,
                payload: &self.buf,
                terminator: term,
            })),
            State::OscStream | State::ApcStream => {
                sink.event(Event::Stream(StreamEvent::End(term)))
            }
            State::DcsSmall => sink.event(Event::Dcs(Dcs {
                params: self.csi.params_slice(),
                intermediates: self.csi.inter_slice(),
                final_byte: self.csi.final_byte,
                payload: &self.buf,
            })),
            _ => Flow::Continue,
        };
        self.return_to_ground();
        go(flow, next)
    }

    /// The byte after an ESC inside a string: `\` ends it, anything else cancels it and starts a new escape.
    ///
    /// A cancelled stream gets `Abort(Cancelled)`; the byte stays unconsumed so the new escape reads it.
    pub(super) fn string_esc<S: Sink + ?Sized>(
        &mut self,
        b: u8,
        i: usize,
        _lim: &ValidatedLimits,
        sink: &mut S,
    ) -> Go {
        let parent = self.resume;
        if b == b'\\' {
            return self.finish_string(parent, Terminator::St, i.saturating_add(1), sink);
        }
        self.stats.strings_cancelled_by_esc = self.stats.strings_cancelled_by_esc.saturating_add(1);
        let flow = self.cancel_string(parent, sink);
        self.begin_escape();
        if flow == Flow::Stop {
            Go::Stop(i)
        } else {
            Go::On(i)
        }
    }
}
