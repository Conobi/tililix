//! `Engine::feed`: bytes through the parser and the decoder into the apply layer, and the suspension rule.

use super::facade::{Engine, Machine, Stub};
use crate::effects::{Answer, Effects, RequestId};
use crate::graphics::response::KittyResponse;
use crate::parser::{Action, Decoder, Event, Flow, Sink};

#[cfg(test)]
mod tests;

/// What one `feed` call did with its input.
///
/// A host keeps `bytes[consumed..]` when `suspended` is set and feeds them again once the request
/// is answered or cancelled; with `suspended` unset the whole input was consumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fed {
    /// Bytes taken from the front of the input.
    pub consumed: usize,
    /// The outstanding suspending request: nothing is consumed until it is resolved.
    pub suspended: Option<RequestId>,
}

/// How a file or decode answer ended its command.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answered {
    /// The command is over; the reply for its slot, `None` when it is quiet.
    Done(Option<KittyResponse>),
    /// The answer issued the next suspending request of the same command; the slot stays pending.
    Chained,
}

/// What the feed loop needs from the behaviour layer.
pub(crate) trait Applier {
    /// Applies one decoded action. `Flow::Stop` is honoured only while a suspending request is
    /// outstanding; `Flow::AbortStream` only from a stream `Begin` or `Data`.
    fn apply(&mut self, m: &mut Machine, action: Action<'_>, fx: &mut Effects) -> Flow;

    /// The host answered suspending request `id` (a file read or a decode). May issue the next
    /// link of the command through `m.table` (`Answered::Chained`).
    fn kitty_answer(
        &mut self,
        m: &mut Machine,
        id: RequestId,
        answer: Answer,
        fx: &mut Effects,
    ) -> Answered;

    /// A suspending request was cancelled: the typed reply for its slot, `None` when quiet.
    fn kitty_cancelled(&mut self, m: &mut Machine) -> Option<KittyResponse>;
}

/// Joins the parser's events to the decoder and the applier.
struct FeedSink<'a, A: Applier> {
    decoder: &'a mut Decoder,
    machine: &'a mut Machine,
    applier: &'a mut A,
    fx: &'a mut Effects,
}

impl<A: Applier> Sink for FeedSink<'_, A> {
    #[inline]
    fn event(&mut self, event: Event<'_>) -> Flow {
        let Some(action) = self.decoder.decode(event) else {
            return Flow::Continue;
        };
        match self.applier.apply(self.machine, action, self.fx) {
            // `Fed.suspended` is read from the table: a stop with no request outstanding would
            // return early with `suspended: None`, and the host would lose the unconsumed bytes.
            Flow::Stop if self.machine.table.suspended().is_none() => {
                let stats = &mut self.machine.stats;
                stats.spurious_stops = stats.spurious_stops.saturating_add(1);
                Flow::Continue
            }
            flow => flow,
        }
    }
}

impl Engine {
    /// Feeds PTY bytes. Any length is correct. Returns early only for a suspending request
    /// (a Kitty file read or decode); synchronized output never stops it.
    pub fn feed(&mut self, bytes: &[u8], fx: &mut Effects) -> Fed {
        self.feed_with(&mut Stub, bytes, fx)
    }

    /// `feed` over any applier.
    pub(crate) fn feed_with<A: Applier>(
        &mut self,
        applier: &mut A,
        bytes: &[u8],
        fx: &mut Effects,
    ) -> Fed {
        if let Some(id) = self.m.table.suspended() {
            return Fed {
                consumed: 0,
                suspended: Some(id),
            };
        }
        let Engine {
            parser,
            decoder,
            limits,
            m,
        } = self;
        let mut sink = FeedSink {
            decoder,
            machine: m,
            applier,
            fx,
        };
        let consumed = parser.feed(bytes, limits, &mut sink);
        Fed {
            consumed,
            suspended: self.m.table.suspended(),
        }
    }
}
