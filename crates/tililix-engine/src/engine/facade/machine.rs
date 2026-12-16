//! The state every apply may touch, and the rules that resolve, cancel and reset around it.

use super::EngineConfig;
use crate::clipboard::{ClipboardPolicy, ClipboardStreams};
use crate::effects::{
    Answer, Effects, Reply, ReplyQueue, RequestId, RequestKind, RequestTable, Resolution, Taken,
};
use crate::engine::feed::{Answered, Applier};
use crate::engine::modes::Mode;
use crate::engine::reset;
use crate::engine::state::{Term, TermConfig};
use crate::storage::{ScreenKey, ScreenSet, SizeError, TableBudgets};

/// Counters of the wiring itself, never reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WiringStats {
    /// Applier stops with no suspending request outstanding, turned into `Continue`.
    pub spurious_stops: u64,
    /// Answers for an id that is not outstanding.
    pub answers_unknown: u64,
    /// Answers of the wrong kind: the request was cancelled instead.
    pub answers_mismatched: u64,
}

fn bump(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}

/// Everything an `Applier` reads and writes besides the parser and the decoder.
pub(crate) struct Machine {
    pub(crate) term: Term,
    pub(crate) screens: ScreenSet,
    pub(crate) cfg: TermConfig,
    pub(crate) queue: ReplyQueue,
    pub(crate) table: RequestTable,
    pub(crate) clipboard: ClipboardStreams,
    pub(crate) policy: ClipboardPolicy,
    pub(crate) stats: WiringStats,
}

impl Machine {
    pub(crate) fn new(cfg: &EngineConfig) -> Result<Machine, SizeError> {
        let term_cfg = TermConfig::new(cfg.size);
        Ok(Machine {
            term: Term::new(&term_cfg),
            screens: ScreenSet::new(cfg.size, TableBudgets::default(), cfg.seed)?,
            cfg: term_cfg,
            queue: ReplyQueue::new(cfg.reply_cap),
            table: RequestTable::new(cfg.max_reads),
            clipboard: ClipboardStreams::new(),
            policy: cfg.clipboard,
            stats: WiringStats::default(),
        })
    }

    /// The only reply path for an apply: a full queue counts the drop in its own stats.
    #[inline]
    pub(crate) fn reply(&mut self, reply: Reply<'_>) {
        let _ = self.queue.push_reply(reply);
    }

    pub(crate) fn sync_output(&self) -> bool {
        self.term.modes.get(Mode::SyncOutput)
    }

    /// Resolves `id`; see `Engine::answer`.
    pub(crate) fn answer<A: Applier>(
        &mut self,
        applier: &mut A,
        id: RequestId,
        answer: Answer,
        fx: &mut Effects,
    ) -> bool {
        let Some(taken) = self.table.take(id) else {
            bump(&mut self.stats.answers_unknown);
            return false;
        };
        if !taken.kind.accepts(&answer) {
            bump(&mut self.stats.answers_mismatched);
            drop(answer);
            self.finish_cancel(applier, id, taken, fx);
            return false;
        }
        match answer {
            Answer::Clipboard(body) => {
                self.queue.resolve(taken.slot, Resolution::Clipboard(body));
            }
            other => match applier.kitty_answer(self, id, other, fx) {
                Answered::Done(response) => {
                    self.queue.resolve(taken.slot, Resolution::Kitty(response));
                }
                Answered::Chained => {}
            },
        }
        self.table.settle();
        true
    }

    /// Resolves `id` as cancelled and tells the host.
    pub(crate) fn cancel<A: Applier>(
        &mut self,
        applier: &mut A,
        id: RequestId,
        fx: &mut Effects,
    ) -> bool {
        let Some(taken) = self.table.take(id) else {
            return false;
        };
        self.finish_cancel(applier, id, taken, fx);
        true
    }

    fn finish_cancel<A: Applier>(
        &mut self,
        applier: &mut A,
        id: RequestId,
        taken: Taken,
        fx: &mut Effects,
    ) {
        let resolution = match taken.kind {
            RequestKind::ClipboardRead { .. } => Resolution::Empty,
            RequestKind::ReadFile | RequestKind::Decode => {
                Resolution::Kitty(applier.kitty_cancelled(self))
            }
        };
        self.queue.resolve(taken.slot, resolution);
        self.table.settle();
        fx.push_cancelled(id);
    }

    /// Cancels every outstanding request, oldest first.
    pub(crate) fn cancel_all<A: Applier>(&mut self, applier: &mut A, fx: &mut Effects) {
        let ids: Vec<RequestId> = self.table.outstanding().collect();
        for id in ids {
            self.cancel(applier, id, fx);
        }
    }

    /// RIS: requests, terminal state, both screens and the history.
    pub(crate) fn ris<A: Applier>(&mut self, applier: &mut A, fx: &mut Effects) {
        self.cancel_all(applier, fx);
        self.clipboard.reset();
        let report = reset::ris(&mut self.term, &self.cfg);
        self.screens.reset();
        self.screens.switch_to(ScreenKey::Primary);
        if report.sync_changed {
            fx.mark_sync_changed();
        }
        if report.title_cleared {
            fx.set_title(String::new());
        }
    }

    /// A resize cancels the suspending request and ends a synchronized-output hold.
    pub(crate) fn on_resize<A: Applier>(&mut self, applier: &mut A, fx: &mut Effects) {
        if let Some(id) = self.table.suspended() {
            self.cancel(applier, id, fx);
        }
        self.sync_timeout(fx);
    }

    /// Resets mode 2026; the bit is set only when it was on.
    pub(crate) fn sync_timeout(&mut self, fx: &mut Effects) {
        if self.term.modes.set(Mode::SyncOutput, false) {
            fx.mark_sync_changed();
        }
    }
}
