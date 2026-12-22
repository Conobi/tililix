//! Idle history upkeep of one pane: a single glib timer that, after a quiet spell, takes the
//! terminal without waiting and runs one engine maintenance step (compression, width scans).
//! The busy step already ran under the feed's lock; this finishes what it left. The delays come
//! from `tililix_term::maintain`, which is tested without GTK.

use std::cell::{Cell, RefCell};

use glib::subclass::prelude::*;
use tililix_engine::storage::batch::{MaintainBudget, WorkRemaining};
use tililix_term::maintain::{first_delay, next, Next};
use tililix_term::shared::TryLock;

/// The pane's maintenance timer and what it needs to tell output from quiet.
#[derive(Default)]
pub(in crate::terminal_widget) struct MaintainState {
    /// The one armed timer; the callback forgets it before running.
    timer: RefCell<Option<glib::SourceId>>,
    /// Bytes fed as of the last output wake; a wake with the same count is not output.
    bytes_seen: Cell<u64>,
    /// Bytes fed when the timer was armed: more at the fire means output came during the wait.
    armed_at_bytes: Cell<u64>,
    /// Maintenance steps run under the terminal lock (tests).
    #[cfg(test)]
    steps: Cell<u32>,
}

impl super::TerminalWidget {
    /// Replaces any armed timer with one that fires after `delay`. The closure holds a weak
    /// reference: a late fire after dispose does nothing.
    fn arm_maintain_timer(&self, delay: std::time::Duration) {
        self.stop_maintain_timer();
        let bytes = self.shared.borrow().as_ref().map_or(0, |s| s.bytes_fed());
        self.maint.armed_at_bytes.set(bytes);
        let weak = self.obj().downgrade();
        let id = glib::timeout_add_local_once(delay, move || {
            if let Some(widget) = weak.upgrade() {
                widget.imp().on_maintain_timer();
            }
        });
        *self.maint.timer.borrow_mut() = Some(id);
    }

    /// Removes the armed timer, if any.
    pub(in crate::terminal_widget) fn stop_maintain_timer(&self) {
        if let Some(id) = self.maint.timer.borrow_mut().take() {
            id.remove();
        }
    }

    /// The output wake saw `bytes_fed` bytes in total: new bytes make sure a timer will look
    /// after a quiet spell, visible or hidden pane alike. An armed timer keeps its deadline.
    pub(in crate::terminal_widget) fn note_maintain_output(&self, bytes_fed: u64) {
        if self.maint.bytes_seen.replace(bytes_fed) != bytes_fed
            && self.maint.timer.borrow().is_none()
        {
            self.arm_maintain_timer(first_delay());
        }
    }

    /// The timer fired. Output since it was armed means the pane is not quiet yet: wait again.
    /// Otherwise one step runs if the terminal is free this instant (never waiting, so neither
    /// the feed nor a draw is delayed); a busy terminal is retried after one frame.
    fn on_maintain_timer(&self) {
        self.maint.timer.borrow_mut().take();
        let Some(shared) = self.shared.borrow().clone() else {
            return;
        };
        if shared.bytes_fed() != self.maint.armed_at_bytes.get() {
            self.arm_maintain_timer(first_delay());
            return;
        }
        let (work, busy) = match shared.try_with_terminal_idle(|t| t.maintain(MaintainBudget::IDLE))
        {
            TryLock::Done(work) => {
                #[cfg(test)]
                self.maint.steps.set(self.maint.steps.get() + 1);
                (work, false)
            }
            TryLock::TimedOut => (WorkRemaining::NONE, true),
            TryLock::Refused => return,
        };
        if let Next::After(delay) = next(work, busy) {
            self.arm_maintain_timer(delay);
        }
    }
}

#[cfg(test)]
impl super::TerminalWidget {
    /// Whether the maintenance timer is armed.
    pub(in crate::terminal_widget) fn maintain_timer_armed(&self) -> bool {
        self.maint.timer.borrow().is_some()
    }

    /// Maintenance steps that ran under the terminal lock.
    pub(in crate::terminal_widget) fn maintain_steps(&self) -> u32 {
        self.maint.steps.get()
    }

    /// Runs the timer callback as a fire would.
    pub(in crate::terminal_widget) fn fire_maintain_timer_for_test(&self) {
        self.stop_maintain_timer();
        self.on_maintain_timer();
    }
}
