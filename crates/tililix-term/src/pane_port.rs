//! The real [`RequestPort`] of a pane: how a worker's answer reaches the terminal.
//!
//! The engine only queues the reply to an answer. The port takes the terminal lock as a worker,
//! answers, drains the effects and replies, releases the lock, and only then writes the replies to
//! the PTY and wakes the parse thread, so a program waiting silently for its answer gets it and
//! the input parked behind its request is applied without any further output.

use std::sync::{Arc, Weak};

use tililix_engine::effects::{Answer, RequestId};
use tililix_pty::eventfd::EventFd;
use tililix_pty::writer::PtyWriter;

use crate::kitty_host::RequestPort;
use crate::parse::FeedScratch;
use crate::shared::TerminalShared;
use crate::wake::WakeSink;

/// [`RequestPort`] over one pane's shared terminal and PTY writer.
pub struct PanePort {
    shared: Weak<TerminalShared>,
    writer: Arc<PtyWriter>,
    wakeup: Arc<EventFd>,
    ui: Arc<dyn WakeSink>,
}

impl PanePort {
    /// A port; it holds the terminal weakly, so a closed pane drops its answers.
    pub fn new(
        shared: &Arc<TerminalShared>,
        writer: Arc<PtyWriter>,
        wakeup: Arc<EventFd>,
        ui: Arc<dyn WakeSink>,
    ) -> Self {
        Self {
            shared: Arc::downgrade(shared),
            writer,
            wakeup,
            ui,
        }
    }

    /// Runs `act` on the terminal under the worker lock, then delivers what it produced. Returns
    /// `act`'s result, or `None` when the pane is gone or the lock is refused.
    fn with_term<R>(
        &self,
        unlogged: bool,
        act: impl FnOnce(&mut crate::term::Term) -> R,
        resumes: impl FnOnce(&R) -> bool,
    ) -> Option<R> {
        let shared = self.shared.upgrade()?;
        let mut scratch = FeedScratch::default();
        let mut term = shared.lock_as_worker()?;
        let result = act(&mut term);
        term.drain_events_into(&mut scratch.events);
        term.take_replies(&mut scratch.replies);
        term.release();
        for reply in scratch.replies.iter() {
            let written = if unlogged {
                self.writer.write_unlogged_input(reply).map(drop)
            } else {
                self.writer.write_reply(reply).map(drop)
            };
            if let Err(e) = written {
                log::debug!("a Kitty answer's reply was not written: {e}");
            }
        }
        shared.merge_events(&mut scratch.events);
        // Resume only when something changed: a late answer wakes nothing.
        if resumes(&result) {
            self.wakeup.signal();
        }
        if shared.request_wake() {
            self.ui.wake();
        }
        Some(result)
    }
}

impl RequestPort for PanePort {
    fn answer(&self, id: RequestId, answer: Answer) -> bool {
        let unlogged = matches!(answer, Answer::Clipboard(_));
        self.with_term(unlogged, |t| t.answer(id, answer), |done| *done)
            .unwrap_or(false)
    }

    fn cancel(&self, id: RequestId) {
        self.with_term(false, |t| t.cancel_request(id), |done| *done);
    }

    fn flush_replies(&self, unlogged: bool) {
        self.with_term(unlogged, |_| (), |()| false);
    }
}
