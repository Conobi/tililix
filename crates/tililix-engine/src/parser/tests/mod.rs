//! Parser tests: shared helpers first, then one module per topic.

mod chunking;
mod csi;
mod csi_work;
mod csibuf;
mod ground;
mod limits_kinds;
mod newline;
mod one_pass;
mod one_step;
mod reference_self;
mod strings;
mod table;
mod text_prefix;

use super::reference::{normalise, Ev};
use super::{Event, Flow, ParserN, ParserStats, Sink, StreamEvent, ValidatedLimits};

/// Owned copy of one event.
pub(crate) fn own(event: Event<'_>) -> Ev {
    match event {
        Event::Text(t) => Ev::Text(t.as_str().to_owned()),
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
    }
}

/// Records every event; stops at event `stop_at` and ends a stream at its `abort_at`-th stream event.
#[derive(Default)]
pub(crate) struct Rec {
    pub(crate) events: Vec<Ev>,
    pub(crate) stop_at: Option<usize>,
    pub(crate) abort_at: Option<usize>,
    stream_events: usize,
}

impl Rec {
    pub(crate) fn stopping_at(index: usize) -> Rec {
        Rec {
            stop_at: Some(index),
            ..Rec::default()
        }
    }

    pub(crate) fn aborting_at(index: usize) -> Rec {
        Rec {
            abort_at: Some(index),
            ..Rec::default()
        }
    }
}

impl Sink for Rec {
    fn event(&mut self, event: Event<'_>) -> Flow {
        let index = self.events.len();
        let abortable = matches!(
            event,
            Event::Stream(StreamEvent::Begin(_) | StreamEvent::Data(_))
        );
        self.events.push(own(event));
        if abortable {
            let nth = self.stream_events;
            self.stream_events += 1;
            if self.abort_at == Some(nth) {
                return Flow::AbortStream;
            }
        }
        if self.stop_at == Some(index) {
            return Flow::Stop;
        }
        Flow::Continue
    }
}

/// Feeds `chunks` to a fresh parser; every chunk must be consumed whole.
pub(crate) fn run_chunks<const P: usize>(
    chunks: &[&[u8]],
    lim: &ValidatedLimits,
) -> (Vec<Ev>, ParserN<P>) {
    let mut parser = ParserN::<P>::new();
    let mut rec = Rec::default();
    for chunk in chunks {
        let consumed = parser.feed(chunk, lim, &mut rec);
        assert_eq!(consumed, chunk.len());
    }
    (rec.events, parser)
}

/// Normalised events of one unsplit feed with the production limits.
pub(crate) fn events32(bytes: &[u8]) -> Vec<Ev> {
    normalise(run_chunks::<32>(&[bytes], &ValidatedLimits::DEFAULT).0)
}

/// Statistics after one unsplit feed with the production limits.
pub(crate) fn stats32(bytes: &[u8]) -> ParserStats {
    *run_chunks::<32>(&[bytes], &ValidatedLimits::DEFAULT)
        .1
        .stats()
}

pub(crate) fn text(s: &str) -> Ev {
    Ev::Text(s.to_owned())
}

pub(crate) fn csi_ev(params: &[u16], fin: u8) -> Ev {
    Ev::Csi {
        leader: None,
        params: params.to_vec(),
        colons: 0,
        inter: vec![],
        fin,
    }
}
