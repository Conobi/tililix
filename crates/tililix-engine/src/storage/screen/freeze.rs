//! Freeze protocol of a screen: pending rows to stored lines, and the line-id bookkeeping the
//! freeze changes (cut pieces, orphaned prefixes).

use super::live::LiveLines;
use crate::storage::freeze::{FreezeReport, Frozen};
use crate::storage::tables::Tables;

impl super::Screen {
    /// The stored lines of this screen.
    pub fn frozen(&self) -> &Frozen {
        &self.frozen
    }

    /// The stored lines, mutably (limits and codec).
    pub fn frozen_mut(&mut self) -> &mut Frozen {
        &mut self.frozen
    }

    /// Whether the caller should freeze now: a full batch is pending, or the ring is over its soft cap.
    pub fn freeze_due(&self) -> bool {
        self.pending.len() >= self.frozen.limits().batch_rows.max(1)
            || self.pending.bytes() > self.max_pending_bytes
    }

    /// Freezes up to `n` of the oldest pending rows.
    pub fn freeze_batch(&mut self, n: usize, tables: &Tables) -> FreezeReport {
        let mut report = FreezeReport::default();
        self.frozen
            .begin_batch(n.min(self.pending.len()), self.grid.size().cols);
        // Freezing never creates an anchor, so one look picks the loop: rows without anchors skip the hooks.
        if self.anchors.has_rows() {
            self.freeze_rows_anchored(n, tables, &mut report);
        } else {
            for _ in 0..n {
                let Some(row) = self.pending.pop_oldest() else {
                    break;
                };
                self.frozen.freeze_row(&row, tables, &mut report);
                report.rows = report.rows.saturating_add(1);
                self.grid.recycle(row);
            }
        }
        self.after_freeze(&report);
        self.frozen.note(&report);
        report
    }

    /// The rows loop of `freeze_batch` when anchors exist: reads each row's landing before freezing
    /// it and moves its anchors into the stored lines after.
    #[inline(never)]
    fn freeze_rows_anchored(&mut self, n: usize, tables: &Tables, report: &mut FreezeReport) {
        for _ in 0..n {
            let Some(row) = self.pending.pop_oldest() else {
                break;
            };
            let at = self.freeze_start(&row);
            let cuts_before = report.pieces_cut;
            self.frozen.freeze_row(&row, tables, report);
            if at.is_some() {
                self.land_frozen(at, report.pieces_cut.saturating_sub(cuts_before));
            }
            report.rows = report.rows.saturating_add(1);
            self.grid.recycle(row);
        }
    }

    /// Freezes batches while a freeze is due. `scroll_up` calls it after pushing rows; it stays
    /// public for resize and the tests.
    pub fn freeze_pending(&mut self, tables: &Tables) -> FreezeReport {
        let mut total = FreezeReport::default();
        while self.freeze_due() && !self.pending.is_empty() {
            let batch = self.frozen.limits().batch_rows.max(1);
            let r = self.freeze_batch(batch, tables);
            self.grid.stats_mut().rows_frozen_inline = self
                .grid
                .stats()
                .rows_frozen_inline
                .saturating_add(u64::try_from(r.rows).unwrap_or(u64::MAX));
            total.merge(&r);
            if r.rows == 0 {
                break;
            }
        }
        total
    }

    /// Freezes every pending row, then closes the unfinished line when the live top row does
    /// not continue it: afterwards `frozen_end` equals `first_live_line`.
    pub fn settle(&mut self, tables: &Tables) -> FreezeReport {
        let mut report = self.freeze_batch(usize::MAX, tables);
        let flushed = self.frozen.flush_stage(usize::MAX);
        self.after_freeze(&flushed);
        self.frozen.note(&flushed);
        report.merge(&flushed);
        if self.frozen.has_open_line() && !self.grid.row_flags(0).wrap_continuation() {
            // `freeze_batch` already applied and noted its own report: the closing counts go
            // through their own, so nothing is applied twice.
            let mut tail = FreezeReport::default();
            self.frozen.close_orphan(&mut tail);
            self.after_freeze(&tail);
            // The freezer closed the line for good: the numbering follows, whatever flag the
            // top row gets later.
            self.reconcile_lines();
            self.frozen.note(&tail);
            report.merge(&tail);
        }
        report
    }

    pub(crate) fn after_freeze(&mut self, report: &FreezeReport) {
        if report.pieces_cut > 0 {
            let first = self.lines.first.saturating_add(report.pieces_cut);
            let prefix_cells = self.open_prefix_cells();
            self.lines = LiveLines {
                first,
                prefix_cells,
            };
            self.grid.bump_live_epoch();
        }
        if report.blocks_compressed > 0 {
            let s = self.grid.stats_mut();
            s.blocks_compressed = s.blocks_compressed.saturating_add(report.blocks_compressed);
        }
        self.prune_history();
    }

    /// Cells of the line prefix in front of the live top row: the pending rows since the last
    /// hard row, plus the frozen part of the unfinished line when no hard row is pending.
    fn open_prefix_cells(&self) -> u32 {
        let mut cells = 0_u32;
        let mut reached_hard = false;
        for i in (0..self.pending.len()).rev() {
            let Some(row) = self.pending.get(i) else {
                break;
            };
            if !row.flags().wrap() {
                reached_hard = true;
                break;
            }
            cells = cells.saturating_add(row.unwrapped_cells());
        }
        if reached_hard {
            cells
        } else {
            cells.saturating_add(self.frozen.open_cells())
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::storage::grid::{Fill, Shift};
    use crate::storage::screen::{Screen, ScreenKey};
    use crate::storage::Size;

    /// Catches: a hard cap that never fires (`make_room_in_pending` returns at
    /// once), which would let a future caller that skips the freeze grow the ring without bound.
    #[test]
    fn the_hard_cap_drops_and_counts_when_nothing_ever_freezes() {
        let mut s = Screen::new(ScreenKey::Primary, Size { rows: 4, cols: 8 }).expect("screen");
        s.set_max_pending_bytes(4 * 64);
        // max(4 x soft, 2 x grid bytes) = max(1024, 2 x grid footprint); the grid is 4 x 8 cells.
        let hard = (4 * 4 * 64_u64).max(2 * s.grid().footprint_bytes());
        let mut leaving = Vec::new();
        for _ in 0..200 {
            let shift = Shift {
                top: 0,
                bottom: 3,
                n: 1,
                up: true,
                fill: Fill::BLANK,
                reset_chains: false,
            };
            s.grid_mut().scroll_rows(shift, &mut leaving);
            for (_, row) in leaving.drain(..) {
                s.push_pending(row);
            }
        }
        assert!(s.pending_bytes() <= hard, "ring bounded by the hard cap");
        assert!(s.stats().pending_dropped > 0, "the loss is counted");
        assert_eq!(
            s.pending_len() as u64 + s.stats().pending_dropped,
            200,
            "nothing vanishes unreported"
        );
    }
    /// Catches: the hard cap recycling a pending row while its anchors still point at its uid.
    #[test]
    fn a_row_dropped_by_the_hard_cap_drops_its_anchors_as_pruned() {
        use crate::storage::{AnchorPolicy, AnchorState, DropReason};
        let mut s = Screen::new(ScreenKey::Primary, Size { rows: 4, cols: 8 }).expect("screen");
        s.set_max_pending_bytes(4 * 64);
        let p = s.pos_of_cell(0, 0).expect("a position");
        let a = s.track(p, AnchorPolicy::DropOnChange).expect("anchor");
        let mut leaving = Vec::new();
        for _ in 0..200 {
            let shift = Shift {
                top: 0,
                bottom: 3,
                n: 1,
                up: true,
                fill: Fill::BLANK,
                reset_chains: false,
            };
            s.grid_mut().scroll_rows(shift, &mut leaving);
            for (_, row) in leaving.drain(..) {
                s.anchor_row_left(row.uid(), true);
                s.push_pending(row);
            }
        }
        assert_eq!(s.anchor_pos(a), AnchorState::Dropped(DropReason::Pruned));
    }
}
