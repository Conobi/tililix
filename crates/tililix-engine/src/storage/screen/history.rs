//! The history side of a screen: mode and budget, prune, snapshots, clears and notices.

use crate::storage::freeze::FreezeLimits;
use crate::storage::history::{
    HistoryBudget, HistoryMode, HistorySnapshot, HistoryState, PruneCaps,
};
use crate::storage::notice::{EventFlags, Notice, NoticeKind, NoticeRegion};
use crate::storage::screen::live::LiveLines;
use crate::storage::screen_key::ScreenKey;
use crate::storage::DropReason;

impl super::Screen {
    /// The history mode in force.
    pub fn history_mode(&self) -> HistoryMode {
        self.mode
    }

    /// Switches the mode; the alternate screen stays `Off`. A budget's line cap applies to lines
    /// closed from now on.
    pub fn set_history_mode(&mut self, mode: HistoryMode) {
        let mode = if self.key == ScreenKey::Primary {
            mode
        } else {
            HistoryMode::Off
        };
        let was_on = self.history;
        self.mode = mode;
        self.history = matches!(mode, HistoryMode::On(_));
        if was_on
            && !self.history
            && (self.frozen.lines() > 0 || !self.pending.is_empty() || self.frozen.has_open_line())
        {
            self.erase_scrollback();
        }
        if let HistoryMode::On(b) = mode {
            let limits = FreezeLimits {
                max_line_bytes: usize::try_from(b.max_line_bytes()).unwrap_or(usize::MAX),
                ..*self.frozen.limits()
            };
            self.frozen.set_limits(limits);
            self.frozen.set_stored_hint(b.max_stored_bytes());
        }
    }

    /// The budget in force, `None` while history is off.
    pub fn history_budget(&self) -> Option<HistoryBudget> {
        match self.mode {
            HistoryMode::On(b) => Some(b),
            HistoryMode::Off => None,
        }
    }

    /// Replaces the budget and prunes at once; the mode becomes `On`.
    pub fn set_history_budget(&mut self, budget: HistoryBudget) {
        self.set_history_mode(HistoryMode::On(budget));
        self.prune_history_for(DropReason::Cleared);
    }

    /// Enforces the current budget after a freeze or a budget change. O(1) when under both limits.
    pub(crate) fn prune_history(&mut self) {
        self.prune_history_for(DropReason::Pruned);
    }

    /// Prunes to the budget; anchors below the new floor drop with `reason`.
    fn prune_history_for(&mut self, reason: DropReason) {
        let HistoryMode::On(b) = self.mode else {
            return;
        };
        let caps = PruneCaps {
            max_lines: b.max_lines(),
            max_stored_bytes: b.max_stored_bytes(),
        };
        if let Some(p) = self.frozen.prune(caps) {
            self.anchors_prune(crate::storage::freeze::id_of(p.new_first), reason);
            self.post(NoticeKind::Pruned, p.old_first, p.new_first);
        }
    }

    /// Moves the queued notices to `out`; the flag says the queue overflowed.
    pub fn take_notices(&mut self, out: &mut Vec<Notice>) -> EventFlags {
        self.notices.take(out)
    }

    pub(crate) fn post(&mut self, kind: NoticeKind, from: u64, to: u64) {
        let epoch = self.frozen.tail_epoch();
        self.notices.push(Notice {
            region: NoticeRegion::Main,
            lines: crate::storage::freeze::id_of(from)..crate::storage::freeze::id_of(to),
            epoch,
            kind,
        });
    }

    /// A snapshot of the sealed history: O(1), it seals, decodes and copies nothing.
    pub fn history(&mut self) -> HistorySnapshot {
        self.frozen.history()
    }

    /// Ranges, sizes and epochs of the stored history in one read.
    pub fn history_state(&self) -> HistoryState {
        let f = &self.frozen;
        HistoryState {
            mode: self.mode,
            first_line: f.first_line(),
            frozen_end: f.frozen_end(),
            sealed_end: f.sealed_end(),
            lines: f.lines(),
            stored_bytes: f.stored_bytes(),
            clear_epoch: f.clear_epoch(),
            tail_epoch: f.tail_epoch(),
            notices_overflowed: self.notices.overflowed(),
            unsealed_region_lines: 0,
        }
    }

    /// Bytes of blocks only snapshots keep alive; refreshed by every mutation and by `trim_snapshots`.
    pub fn snapshot_held_bytes(&self) -> u64 {
        self.frozen.held().held_bytes()
    }

    /// Snapshots revoked by the caps so far.
    pub fn snapshots_revoked(&self) -> u64 {
        self.frozen.held().revoked()
    }

    /// Sets the held-memory cap (default 64 MiB) and revokes the oldest snapshots over it.
    pub fn set_max_snapshot_held_bytes(&mut self, cap: u64) {
        self.frozen.held_mut().set_cap(cap);
    }

    /// Re-counts after readers dropped snapshots; the host's `maintain` calls it.
    pub fn trim_snapshots(&mut self) {
        self.frozen.held_mut().settle();
    }

    /// ED3: drops the open prefix, the pending ring (never frozen) and every stored line; ids
    /// keep rising and every snapshot is revoked.
    pub fn erase_scrollback(&mut self) {
        self.anchors_clear(DropReason::Cleared);
        self.reconcile_lines();
        while let Some(row) = self.pending.pop_oldest() {
            self.grid.recycle(row);
        }
        let (old_first, old_end) = (
            self.frozen.first_line().get(),
            self.frozen.frozen_end().get(),
        );
        let next = self.first_live_line();
        self.frozen.clear(next.get());
        self.lines = LiveLines {
            first: next,
            prefix_cells: 0,
        };
        self.grid.bump_live_epoch();
        self.post(NoticeKind::Cleared, old_first, old_end.max(next.get()));
    }

    /// Checks the history invariants; the first violated one is the error. For tests and
    /// debug assertions: `first <= frozen_end == first_live_line` and store consistency.
    pub fn check_history(&self) -> Result<(), &'static str> {
        self.frozen.check()?;
        if self.frozen.frozen_end() != self.first_live_line() {
            return Err("frozen_end is not first_live_line");
        }
        if self.history && self.frozen.first_line() > self.frozen.frozen_end() {
            return Err("first_line past frozen_end");
        }
        Ok(())
    }

    /// RIS: ED3 plus a blank live grid. The id clock continues.
    pub fn reset(&mut self) {
        self.erase_scrollback();
        self.anchors_clear_live(DropReason::Cleared);
        self.grid.blank_all();
        self.departed.clear();
        self.layout_gen = self.layout_gen.saturating_add(1);
    }
}
