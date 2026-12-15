//! The host side of the clipboard machines: one trait, and the production implementation.

use super::location::ClipboardLocation;
use super::write::ClipboardWrite;
use crate::effects::{Dropped, Effects, Reply, ReplyQueue, Request, RequestTable};
use crate::parser::Terminator;

/// What became of a read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    /// A request was issued and its reply slot is held until the host answers or cancels.
    Asked,
    /// No request: the reply stream got an already-empty OSC 52 answer, in order (or, with a
    /// full reply queue, nothing).
    Refused,
}

/// Everything a clipboard machine does to the outside, behind one object so a read can touch
/// the effects, the reply queue and the request table together.
pub trait ClipboardHost {
    /// Raises a clipboard write effect (last write per location wins).
    fn write(&mut self, write: ClipboardWrite);

    /// Queues a typed reply behind the replies already queued.
    fn reply(&mut self, reply: Reply<'_>);

    /// A valid OSC 52 read. With `allowed`, issue a request and hold its reply slot; without it
    /// (policy `Deny`), or when the table refuses (the ninth unresolved read), the answer is an
    /// already-empty slot in order. No clipboard content ever leaves through this call.
    fn read(
        &mut self,
        location: ClipboardLocation,
        terminator: Terminator,
        allowed: bool,
    ) -> ReadOutcome;
}

/// [`ClipboardHost`] over the engine's own effects list, reply queue and request table.
pub struct QueueHost<'a> {
    /// Receives writes and read requests.
    pub effects: &'a mut Effects,
    /// Receives replies and read slots.
    pub queue: &'a mut ReplyQueue,
    /// Issues request ids.
    pub table: &'a mut RequestTable,
}

impl ClipboardHost for QueueHost<'_> {
    fn write(&mut self, write: ClipboardWrite) {
        self.effects.set_clipboard_write(write);
    }

    fn reply(&mut self, reply: Reply<'_>) {
        // A full queue counts the drop in its own stats; the machines cannot do anything more.
        let _ = self.queue.push_reply(reply);
    }

    fn read(
        &mut self,
        location: ClipboardLocation,
        terminator: Terminator,
        allowed: bool,
    ) -> ReadOutcome {
        let request = Request::ClipboardRead {
            location,
            terminator,
        };
        let empty = request.kind().empty_answer();
        if allowed {
            if let Some(id) = self.table.issue(&request) {
                return match self.queue.push_pending(id, empty) {
                    Ok(()) => {
                        self.effects.push_request(id, request);
                        ReadOutcome::Asked
                    }
                    Err(Dropped) => {
                        self.table.revoke(id);
                        ReadOutcome::Refused
                    }
                };
            }
        }
        let _ = self.queue.push_resolved_empty(empty);
        ReadOutcome::Refused
    }
}
