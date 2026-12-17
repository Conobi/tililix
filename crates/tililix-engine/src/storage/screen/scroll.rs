//! Scroll, insert lines and delete lines.

use super::{Screen, ScrollReport};
use crate::storage::grid::{Fill, Region, Shift};
use crate::storage::screen_key::ScreenKey;
use crate::storage::tables::Tables;
use crate::storage::DropReason;

/// The report of an operation that changed nothing.
fn no_scroll(region: Region) -> ScrollReport {
    ScrollReport {
        into_history: 0,
        region,
        delta: 0,
        live_epoch_bumped: false,
    }
}

/// `n` rows as a signed delta, saturated to `i16`.
fn signed(n: u16, up: bool) -> i16 {
    if up {
        i16::try_from(0_i32.saturating_sub(i32::from(n))).unwrap_or(i16::MIN)
    } else {
        i16::try_from(n).unwrap_or(i16::MAX)
    }
}

impl Screen {
    /// SU / index at the bottom margin: moves the region's rows up by `n` (clamped to its height).
    /// A full-width region anchored at row 0 of the primary screen sends the rows that leave to the
    /// pending ring when history is on; any other scroll discards them. Survivors keep their flags.
    /// Freezes the pending rows inline once a batch is due (see `freeze_due`); a small scroll leaves
    /// its rows pending.
    pub fn scroll_up(
        &mut self,
        tables: &Tables,
        region: Region,
        n: u16,
        fill: Fill,
    ) -> ScrollReport {
        let epoch = self.grid.live_epoch();
        let mut report = self.shift(region, n, fill, true, false, true);
        if report.into_history > 0 {
            self.freeze_pending(tables);
            // An inline freeze may have cut pieces and renumbered the live lines.
            report.live_epoch_bumped = self.grid.live_epoch() != epoch;
        }
        report
    }

    /// SD / reverse index: moves the region's rows down by `n`; the rows pushed off are discarded.
    pub fn scroll_down(&mut self, region: Region, n: u16, fill: Fill) -> ScrollReport {
        self.shift(region, n, fill, false, false, false)
    }

    /// The common path. `reset_chains` is IL/DL's parity with libghostty; `history_ok` is false for
    /// everything but `scroll_up`.
    pub(super) fn shift(
        &mut self,
        region: Region,
        n: u16,
        fill: Fill,
        up: bool,
        reset_chains: bool,
        history_ok: bool,
    ) -> ScrollReport {
        let size = self.grid.size();
        let Some(r) = region.clamped(size) else {
            return no_scroll(region);
        };
        let n = n.min(r.height());
        if n == 0 {
            return no_scroll(r);
        }
        let epoch = self.grid.live_epoch();
        self.departed.clear();
        let full_width = r.is_full_width(size);
        let into_history = up
            && history_ok
            && full_width
            && r.top == 0
            && self.history
            && self.key == ScreenKey::Primary;
        if into_history {
            self.reconcile_lines();
        }
        if full_width {
            let mut leaving = std::mem::take(&mut self.leaving);
            let shift = Shift {
                top: r.top,
                bottom: r.bottom,
                n,
                up,
                fill,
                reset_chains,
            };
            self.grid.scroll_rows(shift, &mut leaving);
            // Anchors are rare: one look per scroll decides whether any row needs its hooks.
            let anchored = self.anchors.has_rows();
            for (slot, row) in leaving.drain(..) {
                self.departed.push(slot);
                if anchored && self.anchors.row_may_have_anchor(row.uid()) {
                    self.anchor_row_left(row.uid(), into_history);
                }
                if into_history {
                    self.lines.leave(&row);
                    self.push_pending(row);
                } else {
                    self.grid.recycle(row);
                }
            }
            self.leaving = leaving;
            if anchored && !self.anchor_leaving.is_empty() {
                let pruned = up && history_ok && r.top == 0;
                let reason = if pruned {
                    DropReason::Pruned
                } else {
                    DropReason::Discarded
                };
                self.anchors_leave(up, r, reason);
            }
        } else {
            self.grid.scroll_band(r, n, up, fill);
        }
        if !into_history {
            self.grid.bump_live_epoch();
        }
        ScrollReport {
            into_history: if into_history { n } else { 0 },
            region: r,
            delta: signed(n, up),
            live_epoch_bumped: self.grid.live_epoch() != epoch,
        }
    }

    /// IL: opens `n` blank lines at row `at` inside `region` (the cursor must be inside it; else
    /// nothing happens); the rows below move down and the ones past the bottom margin are lost.
    /// Full-width moves clear `wrap` and `wrap_continuation` on every row they move or fill; with
    /// left/right margins cells are copied and flags stay. Never reaches history.
    pub fn insert_lines(&mut self, at: u16, n: u16, region: Region, fill: Fill) -> ScrollReport {
        self.edit_lines(at, n, region, fill, false)
    }

    /// DL: removes `n` lines at row `at` inside `region`; the rows below move up, blank lines
    /// appear at the bottom margin. Same flag rules as [`Screen::insert_lines`]; never reaches history.
    pub fn delete_lines(&mut self, at: u16, n: u16, region: Region, fill: Fill) -> ScrollReport {
        self.edit_lines(at, n, region, fill, true)
    }

    fn edit_lines(
        &mut self,
        at: u16,
        n: u16,
        region: Region,
        fill: Fill,
        up: bool,
    ) -> ScrollReport {
        let size = self.grid.size();
        let Some(r) = region.clamped(size) else {
            return no_scroll(region);
        };
        if at < r.top || at > r.bottom {
            return no_scroll(r);
        }
        self.shift(Region { top: at, ..r }, n, fill, up, true, false)
    }

    /// ED 2 with scrollback (`CSI 2 J` into history, `CSI 22 J`): sends every live row of the
    /// primary screen to the pending ring and leaves blank rows. Nothing happens without history.
    pub fn clear_screen_into_history(&mut self, tables: &Tables) -> ScrollReport {
        let size = self.grid.size();
        if !(self.history && self.key == ScreenKey::Primary) {
            return no_scroll(Region::full(size));
        }
        self.scroll_up(tables, Region::full(size), size.rows, Fill::BLANK)
    }
}
