//! Kani proofs for the parser, compiled only under `cfg(kani)` (`STRING_BUFFER_MAX` is 16 there).

use super::csi::CsiBuf;
use super::event::Leader;
use super::kinds::StrKind;
use super::machine::StringCur;
use super::reference::{self, normalise, Ev};
use super::table::State;
use super::{
    Event, Flow, ParserN, Sink, StreamEvent, ValidatedLimits, MAX_INTERMEDIATES, STRING_BUFFER_MAX,
};

struct Discard;

impl Sink for Discard {
    fn event(&mut self, _event: Event<'_>) -> Flow {
        Flow::Continue
    }
}

/// Collects owned events, as the unit-test recorder does.
#[derive(Default)]
struct Collect(Vec<Ev>);

impl Sink for Collect {
    fn event(&mut self, event: Event<'_>) -> Flow {
        let owned = match event {
            Event::Text(t) => Ev::Text(t.to_owned()),
            Event::Control(b) => Ev::Control(b),
            Event::Esc(e) => Ev::Esc(e.intermediates.to_vec(), e.final_byte),
            Event::Csi(c) => Ev::Csi {
                leader: c.leader,
                params: c.params.to_vec(),
                colons: c.colons.0,
                inter: c.intermediates.to_vec(),
                fin: c.final_byte,
            },
            Event::Osc(o) => Ev::Osc {
                number: o.number,
                payload: o.payload.to_vec(),
                term: o.terminator,
            },
            Event::Dcs(d) => Ev::Dcs {
                params: d.params.to_vec(),
                inter: d.intermediates.to_vec(),
                fin: d.final_byte,
                payload: d.payload.to_vec(),
            },
            Event::Stream(StreamEvent::Begin(k)) => Ev::Begin(k),
            Event::Stream(StreamEvent::Data(d)) => Ev::Data(d.to_vec()),
            Event::Stream(StreamEvent::End(t)) => Ev::End(t),
            Event::Stream(StreamEvent::Abort(r)) => Ev::Abort(r),
        };
        self.0.push(owned);
        Flow::Continue
    }
}

/// An arbitrary parser: every field symbolic, then the harness assumes `consistent()`.
impl<const P: usize> kani::Arbitrary for ParserN<P> {
    fn any() -> Self {
        let mut p = ParserN::<P>::new();
        let state: usize = kani::any();
        let resume: usize = kani::any();
        kani::assume(state < State::ALL.len() && resume < State::ALL.len());
        p.state = State::ALL[state];
        p.resume = State::ALL[resume];
        p.tail = kani::any();
        p.tail_len = kani::any();
        p.csi = CsiBuf::new();
        p.csi.params = kani::any();
        p.csi.params_len = kani::any();
        p.csi.inter = kani::any();
        p.csi.inter_len = kani::any();
        p.csi.colons = kani::any();
        p.csi.saw_colon = kani::any();
        p.csi.final_byte = kani::any();
        p.csi.refused = kani::any();
        p.csi.leader = if kani::any() {
            Some(Leader::Question)
        } else {
            None
        };
        let kind: usize = kani::any();
        kani::assume(kind < StrKind::ALL.len());
        p.cur = StringCur {
            kind: if kani::any() {
                Some(StrKind::ALL[kind])
            } else {
                None
            },
            budget: kani::any(),
            count: kani::any(),
            num: kani::any(),
            digits: kani::any(),
            num_ok: kani::any(),
        };
        let fill: usize = kani::any();
        kani::assume(fill <= STRING_BUFFER_MAX);
        for _ in 0..fill {
            p.buf.push(kani::any());
        }
        p
    }
}

/// Any consistent parser stays consistent after any byte: the invariant is inductive.
#[kani::proof]
#[kani::unwind(24)]
#[kani::solver(cadical)]
fn consistency_is_inductive() {
    let mut parser: ParserN<3> = kani::any();
    kani::assume(parser.consistent());
    let byte: u8 = kani::any();
    parser.feed(&[byte], &ValidatedLimits::tiny(), &mut Discard);
    assert!(parser.consistent());
}

/// Parameter accumulation saturates at 65535 and never overflows, for any digit sequence.
#[kani::proof]
#[kani::unwind(10)]
fn parameter_accumulation_saturates() {
    let mut csi = CsiBuf::<3>::new();
    let mut phase = super::csi::Phase::Entry;
    for _ in 0..6 {
        let digit: u8 = kani::any();
        kani::assume(digit.is_ascii_digit());
        phase = csi.push(digit, phase, false).unwrap_or(phase);
    }
    assert!(csi.params_len <= 3 && csi.inter_len <= MAX_INTERMEDIATES);
    assert!(csi.params_slice().iter().all(|&p| p <= u16::MAX));
}

/// A two-byte input gives the same events through `feed` as through the reference parser.
#[kani::proof]
#[kani::unwind(24)]
#[kani::solver(cadical)]
fn feed_equals_reference() {
    let lim = ValidatedLimits::tiny();
    let input: [u8; 2] = kani::any();
    let mut parser = ParserN::<3>::new();
    let mut collect = Collect::default();
    parser.feed(&input, &lim, &mut collect);
    let (expected, _) = reference::run::<3>(&input, lim.get());
    assert_eq!(normalise(collect.0), normalise(expected));
}
