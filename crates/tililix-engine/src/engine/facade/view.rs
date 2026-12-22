//! The wheel: moving the view anchor without copying the unsealed tail per tick.

use super::history::{ScrolledBy, ViewScroll};
use super::{Engine, Machine};
use crate::readers::view::{live_row_of, TAIL_STEP_LINES};
use crate::storage::freeze::id_of;
use crate::storage::line_api::{offset_at_row, row_before, LineText};
use crate::storage::{
    AnchorPolicy, AnchorState, BlockCache, Pos, ScreenKey, ViewTop, MIN_CACHE_BYTES, ROWS_ABOVE_CAP,
};

/// Passes over the tail counter one wheel tick may make; the counts persist, so only the first
/// tick after a large feed pays more than one.
const MAX_TAIL_PASSES: usize = 256;

impl Engine {
    /// Moves the view and returns where it is now.
    ///
    /// The alternate screen is always `Follow`. A read that cannot finish (history not ready, a
    /// revoked snapshot, a width scan still running, no free host anchor slot) leaves the view
    /// where it was. The view anchor is a host slot, so full graphics quotas never block it.
    pub fn scroll_view(&mut self, by: ViewScroll) -> ViewTop {
        self.m.scroll_view_by(by).0
    }

    /// Like [`scroll_view`](Self::scroll_view), also reporting how far the view moved, which a
    /// cell-age consumer needs (the rows asked for may clamp).
    pub fn scroll_view_by(&mut self, by: ViewScroll) -> ScrolledBy {
        let (top, rows_moved) = self.m.scroll_view_by(by);
        ScrolledBy { top, rows_moved }
    }
}

impl Machine {
    /// Drops the view anchor and returns to `Follow`.
    pub(crate) fn release_view(&mut self) {
        if let ViewTop::At(a) = self.view {
            self.screens.get_mut(ScreenKey::Primary).untrack(a);
        }
        self.view = ViewTop::Follow;
    }

    /// The view and the signed rows it moved; the alternate screen and a read that cannot finish
    /// move nothing.
    fn scroll_view_by(&mut self, by: ViewScroll) -> (ViewTop, i64) {
        if self.term.active != ScreenKey::Primary {
            self.release_view();
            return (self.view, 0);
        }
        self.move_view(by).unwrap_or((self.view, 0))
    }

    /// `None` when a read could not finish: the caller keeps the view. Otherwise the new view
    /// and `target - current` in rows (negative toward history).
    fn move_view(&mut self, by: ViewScroll) -> Option<(ViewTop, i64)> {
        let Machine {
            screens,
            tail,
            view_cache,
            view,
            #[cfg(test)]
            view_tail_copies,
            ..
        } = self;
        let cache = view_cache.get_or_insert_with(|| BlockCache::new(MIN_CACHE_BYTES));
        let size = screens.get(ScreenKey::Primary).size();
        let (width, grid) = (size.cols.max(1), u64::from(size.rows));
        let screen = screens.get_mut(ScreenKey::Primary);
        let hs = screen.history_state();
        let snap = (hs.first_line < hs.sealed_end).then(|| screen.history());
        let sealed = match &snap {
            Some(s) => {
                let rc = s.total_rows(width, cache).ok()?;
                rc.exact.then_some(rc.rows)?
            }
            None => 0,
        };
        for _ in 0..MAX_TAIL_PASSES {
            let step = tail.advance(screen.frozen(), width, TAIL_STEP_LINES);
            if tail.is_complete() || (step.lines_counted == 0 && step.cells_spent == 0) {
                break;
            }
        }
        if !tail.is_complete() {
            return None;
        }
        // The four terms the scrollbar counts: tail rows, the open line, pending rows, the grid.
        let open = u64::from(screen.frozen().open_cells()).div_ceil(u64::from(width));
        let pending = u64::try_from(screen.pending_len()).unwrap_or(u64::MAX);
        let total = sealed
            .saturating_add(tail.rows())
            .saturating_add(open)
            .saturating_add(pending)
            .saturating_add(grid);
        let max_top = total.saturating_sub(grid);
        let current = match *view {
            ViewTop::Follow => max_top,
            ViewTop::At(a) => match screen.anchor_pos(a) {
                AnchorState::Dropped(_) => max_top,
                AnchorState::At(p) | AnchorState::Clamped(p) => {
                    let line = p.line.get();
                    if line < hs.sealed_end.get() {
                        snap.as_ref()?.row_of(width, p, cache).ok()?.row
                    } else if line < hs.frozen_end.get() {
                        let before = tail.rows_before(line)?;
                        let text = LineText::from(&screen.frozen().tail_line(line)?);
                        sealed
                            .saturating_add(before)
                            .saturating_add(u64::from(row_before(&text, width, p.off)))
                    } else {
                        let up = screen.rows_above_live(a).filter(|&u| u < ROWS_ABOVE_CAP)?;
                        let top_live = if up == 0 { live_row_of(screen, p) } else { 0 };
                        let from_bottom = u64::from(up)
                            .saturating_add(grid)
                            .saturating_sub(u64::from(top_live));
                        total.saturating_sub(from_bottom)
                    }
                }
            },
        };
        let target = match by {
            ViewScroll::Bottom => max_top,
            ViewScroll::Top => 0,
            ViewScroll::Lines(n) => offset(current, i64::from(n), max_top),
            ViewScroll::Pages(n) => {
                offset(current, i64::from(n).saturating_mul(grid as i64), max_top)
            }
        };
        let next = if target >= max_top {
            None
        } else if target < sealed {
            Some(snap.as_ref()?.pos_at_row(width, target, 0, cache).ok()??)
        } else if let Some((line, k)) = tail.line_at_row(target.saturating_sub(sealed)) {
            let text = LineText::from(&screen.frozen().tail_line(line)?);
            Some(Pos {
                line: id_of(line),
                off: offset_at_row(&text, width, k),
            })
        } else {
            // Only the last screens of the tail (the open line and pending rows) need the copy,
            // and only from the open line on: the closed tail is already counted.
            #[cfg(test)]
            {
                *view_tail_copies += 1;
            }
            let lines = screens
                .get(ScreenKey::Primary)
                .lines_from(screens.tables(), hs.frozen_end, usize::MAX)
                .ok()?;
            let below_closed = target.saturating_sub(sealed).saturating_sub(tail.rows());
            Some(lines.pos_at_copied_row(width, below_closed)?)
        };
        let screen = screens.get_mut(ScreenKey::Primary);
        let new = match next {
            None => ViewTop::Follow,
            Some(pos) => ViewTop::At(screen.track_host(pos, AnchorPolicy::ClampOnChange).ok()?),
        };
        if let ViewTop::At(old) = *view {
            screen.untrack(old);
        }
        *view = new;
        let signed = |row: u64| i64::try_from(row).unwrap_or(i64::MAX);
        Some((new, signed(target).saturating_sub(signed(current))))
    }
}

/// `row + by` clamped into `0..=max`.
fn offset(row: u64, by: i64, max: u64) -> u64 {
    let moved = i128::from(row).saturating_add(i128::from(by));
    u64::try_from(moved.clamp(0, i128::from(max))).unwrap_or(max)
}
