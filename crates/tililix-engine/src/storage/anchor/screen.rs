//! The anchor API of a screen and the walks that resolve live places.

use std::ops::Range;

use super::{
    Anchor, AnchorError, AnchorEvent, AnchorPolicy, AnchorQuota, AnchorState, DropReason, Place,
    RowMove,
};
use crate::storage::grid::{unwrapped_len, Region, Row};
use crate::storage::ids::{LineId, Pos, RowUid};
use crate::storage::notice::{EventFlags, Notice};
use crate::storage::screen::Screen;

/// One row met by [`Screen::walk_all`].
pub(crate) struct Walked {
    pub(crate) uid: RowUid,
    /// Line the row belongs to.
    pub(crate) line: LineId,
    /// Offset of the row's first cell in that line.
    pub(crate) start: u32,
    /// Cells the row adds to its line (a spacer head not counted); counted only for a wrapping row, 0 otherwise.
    pub(crate) len: u32,
    /// The line goes on in the next row.
    pub(crate) wrap: bool,
    pub(crate) pending: bool,
    /// Grid row index of a live row.
    pub(crate) live_row: Option<u16>,
}

impl Screen {
    /// Visits every pending row (oldest first), then every live row (top first), with the key
    /// it has, in one pass and without allocating. Stops when `f` returns `false`.
    pub(crate) fn walk_all(&self, mut f: impl FnMut(Walked) -> bool) {
        let (mut line, mut start) = (self.frozen.frozen_end(), self.frozen.open_cells());
        let mut open = self.frozen.has_open_line();
        for row in self.pending.iter() {
            let flags = row.flags();
            let (l, s) = match (open, flags.wrap_continuation()) {
                (true, true) => (line, start),
                (true, false) => (line.saturating_add(1), 0),
                (false, _) => (line, 0),
            };
            let len = if flags.wrap() {
                row.unwrapped_cells()
            } else {
                0
            };
            let walked = Walked {
                uid: row.uid(),
                line: l,
                start: s,
                len,
                wrap: flags.wrap(),
                pending: true,
                live_row: None,
            };
            if !f(walked) {
                return;
            }
            if flags.wrap() {
                (line, start, open) = (l, s.saturating_add(len), true);
            } else {
                (line, start, open) = (l.saturating_add(1), 0, false);
            }
        }
        let (mut line, mut start) = self.lines.effective(self.grid.row_flags(0));
        let mut prev_wrap = false;
        for r in 0..self.grid.rows() {
            let Some(live) = self.grid.live_row(r) else {
                return;
            };
            if r > 0 && prev_wrap && !live.flags.wrap_continuation() {
                // a wrap that its next row does not continue ends the line there
                line = line.saturating_add(1);
                start = 0;
            }
            prev_wrap = live.flags.wrap();
            let len = if live.flags.wrap() {
                unwrapped_len(live.cells)
            } else {
                0
            };
            let walked = Walked {
                uid: live.uid,
                line,
                start,
                len,
                wrap: live.flags.wrap(),
                pending: false,
                live_row: Some(r),
            };
            if !f(walked) {
                return;
            }
            if live.flags.wrap() {
                start = start.saturating_add(len);
            } else {
                line = line.saturating_add(1);
                start = 0;
            }
        }
    }
}

impl Screen {
    /// Where `pos` is right now: a stored line, or a pending or live row. A position past the
    /// text of a hard row (blank cells) lands on that row at the same offset from its start.
    pub(crate) fn place_of_pos(&self, pos: Pos) -> Result<Place, AnchorError> {
        if pos.line < self.frozen.first_line() {
            return Err(AnchorError::AlreadyPruned);
        }
        let end = self.frozen.frozen_end();
        let in_open_prefix =
            pos.line == end && self.frozen.has_open_line() && pos.off < self.frozen.open_cells();
        if pos.line < end || in_open_prefix {
            return Ok(Place::Frozen(pos));
        }
        let last_col = u32::from(self.grid.size().cols).saturating_sub(1);
        let mut found = None;
        self.walk_all(|w| {
            if w.line < pos.line {
                return true;
            }
            if w.line > pos.line {
                return false;
            }
            let hit = pos.off >= w.start && (!w.wrap || pos.off < w.start.saturating_add(w.len));
            if hit {
                let col = pos.off.saturating_sub(w.start).min(last_col);
                found = Some(if w.pending {
                    Place::Pending { uid: w.uid, col }
                } else {
                    Place::Live { uid: w.uid, col }
                });
                return false;
            }
            true
        });
        found.ok_or(AnchorError::AlreadyPruned)
    }

    /// The position of a place; `None` when its row is nowhere (a bug the model test hunts).
    pub(crate) fn pos_of_place(&self, place: Place) -> Option<Pos> {
        let (uid, col) = match place {
            Place::Frozen(p) => return Some(p),
            Place::Live { uid, col } | Place::Pending { uid, col } => (uid, col),
        };
        let mut out = None;
        self.walk_all(|w| {
            if w.uid == uid {
                out = Some(Pos {
                    line: w.line,
                    off: w.start.saturating_add(col),
                });
                return false;
            }
            true
        });
        out
    }
}

impl Screen {
    /// Tracks `pos` for a placement; `Full` at the placement quota, `AlreadyPruned` below the store.
    pub fn track(&mut self, pos: Pos, policy: AnchorPolicy) -> Result<Anchor, AnchorError> {
        let place = self.place_of_pos(pos)?;
        self.anchors.track(place, policy, AnchorQuota::Placements)
    }

    /// Tracks `pos` for the host, inside the 16 reserved slots.
    pub fn track_host(&mut self, pos: Pos, policy: AnchorPolicy) -> Result<Anchor, AnchorError> {
        let place = self.place_of_pos(pos)?;
        self.anchors.track(place, policy, AnchorQuota::Host)
    }

    /// Forgets an anchor; `false` for a stale handle.
    pub fn untrack(&mut self, a: Anchor) -> bool {
        self.anchors.untrack(a)
    }

    /// Anchors registered, dropped ones included.
    pub fn anchor_count(&self) -> usize {
        self.anchors.len()
    }

    /// Where `a` is now. O(pending + rows); use `anchors_in_rows` to resolve many.
    pub fn anchor_pos(&self, a: Anchor) -> AnchorState {
        let Some(e) = self.anchors.entry(a) else {
            return AnchorState::Dropped(DropReason::Stale);
        };
        let Some(place) = e.place else {
            return AnchorState::Dropped(e.dropped.unwrap_or(DropReason::Stale));
        };
        let Some(pos) = self.pos_of_place(place) else {
            return AnchorState::Dropped(DropReason::Stale);
        };
        if e.clamped {
            AnchorState::Clamped(pos)
        } else {
            AnchorState::At(pos)
        }
    }

    /// Moves `a` to `pos`, clears its clamped mark and revives it when it was dropped. A stale
    /// handle or a refused position changes nothing.
    pub fn retarget(&mut self, a: Anchor, pos: Pos) -> Result<(), AnchorError> {
        self.anchors.entry(a).ok_or(AnchorError::AlreadyPruned)?;
        let place = self.place_of_pos(pos)?;
        self.anchors.revive(a.slot(), place);
        Ok(())
    }
}

impl Screen {
    /// Appends the live anchors on grid rows `rows`, ordered by row then column.
    pub fn anchors_in_rows(&self, rows: Range<u16>, out: &mut Vec<(Anchor, Pos)>) {
        if rows.is_empty() || !self.anchors.has_rows() {
            return;
        }
        self.walk_all(|w| {
            if w.live_row.is_some_and(|r| rows.contains(&r)) {
                self.push_row_anchors(&w, |_| true, out);
            }
            // rows are walked top first: stop after the last wanted one
            w.live_row.is_none_or(|r| r.saturating_add(1) < rows.end)
        });
    }

    /// Appends every anchor whose position is in `range` (frozen ones from the index, live
    /// and pending ones through one walk), ordered by position.
    pub fn anchors_in_lines(&self, range: Range<Pos>, out: &mut Vec<(Anchor, Pos)>) {
        if range.start >= range.end {
            return;
        }
        let from = out.len();
        for (pos, slot) in self.anchors.frozen_between(range.start, Some(range.end)) {
            if let Some(a) = self.anchors.handle(slot) {
                out.push((a, pos));
            }
        }
        if self.anchors.has_rows() {
            self.walk_all(|w| {
                if w.line >= range.start.line {
                    self.push_row_anchors(&w, |p| range.contains(&p), out);
                }
                w.line <= range.end.line
            });
        }
        if let Some(added) = out.get_mut(from..) {
            added.sort_by_key(|&(_, p)| p);
        }
    }

    /// Pushes the anchors of one walked row whose position passes `keep`, by column.
    fn push_row_anchors(
        &self,
        w: &Walked,
        keep: impl Fn(Pos) -> bool,
        out: &mut Vec<(Anchor, Pos)>,
    ) {
        let last = u32::from(self.grid.size().cols).saturating_sub(1);
        let from = out.len();
        for &slot in self.anchors.on_row(w.uid) {
            let (Some(a), Some(col)) = (self.anchors.handle(slot), self.anchors.col_of(slot))
            else {
                continue;
            };
            let pos = Pos {
                line: w.line,
                off: w.start.saturating_add(col.min(last)),
            };
            if keep(pos) {
                out.push((a, pos));
            }
        }
        if let Some(added) = out.get_mut(from..) {
            added.sort_by_key(|&(_, p)| p);
        }
    }

    /// Moves the history notices to `notices` and the anchor events to `events`.
    pub fn take_history_events(
        &mut self,
        notices: &mut Vec<Notice>,
        events: &mut Vec<AnchorEvent>,
    ) -> EventFlags {
        let flags = self.take_notices(notices);
        for slot in self.anchors.take_events() {
            let Some(a) = self.anchors.handle(slot) else {
                continue;
            };
            events.push(AnchorEvent {
                anchor: a,
                state: self.anchor_pos(a),
            });
        }
        flags
    }
}

/// Where a pending row's first cell lands in the store, read before it is frozen.
#[derive(Clone, Copy)]
pub(crate) struct FreezeAt {
    uid: RowUid,
    line: LineId,
    start: u32,
}

impl Screen {
    /// Drops or clamps the anchors on a row that leaves the grid without reaching history.
    #[cold]
    #[inline(never)]
    pub(crate) fn anchor_row_left(&mut self, uid: RowUid, into_history: bool) {
        if into_history {
            let n = self.anchors.move_row(uid, RowMove::ToPending);
            self.note_anchors_touched(n);
        } else if !self.anchors.on_row(uid).is_empty() {
            self.anchor_leaving.push(uid);
        }
    }

    /// Resolves the rows collected by `anchor_row_left` once the grid has rotated: the clamp row
    /// is the region's top (scroll up) or bottom (scroll down).
    #[cold]
    #[inline(never)]
    pub(crate) fn anchors_leave(&mut self, up: bool, r: Region, reason: DropReason) {
        let mut uids = std::mem::take(&mut self.anchor_leaving);
        let clamp = self
            .grid
            .live_row(if up { r.top } else { r.bottom })
            .map(|x| x.uid);
        let mut touched = 0usize;
        for uid in uids.drain(..) {
            touched = touched
                .saturating_add(self.anchors.move_row(uid, RowMove::Leave { reason, clamp }));
        }
        self.anchor_leaving = uids;
        self.note_anchors_touched(touched);
    }

    fn note_anchors_touched(&mut self, n: usize) {
        let s = self.grid.stats_mut();
        s.anchors_touched = s
            .anchors_touched
            .saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
    }

    /// Drops the anchors of a row object that is being recycled.
    pub(crate) fn anchors_gone(&mut self, uid: RowUid, reason: DropReason) {
        if self.anchors.has_rows() {
            let n = self.anchors.move_row(
                uid,
                RowMove::Leave {
                    reason,
                    clamp: None,
                },
            );
            self.note_anchors_touched(n);
        }
    }

    /// Reads the landing line and start offset of `row`, the oldest pending row, before freezing.
    #[inline]
    pub(crate) fn freeze_start(&self, row: &Row) -> Option<FreezeAt> {
        if !self.anchors.has_rows() || !self.anchors.row_may_have_anchor(row.uid()) {
            return None;
        }
        let end = self.frozen.frozen_end();
        let open = self.frozen.has_open_line();
        let (line, start) = match (open, row.flags().wrap_continuation()) {
            (true, true) => (end, self.frozen.open_cells()),
            (true, false) => (end.saturating_add(1), 0),
            (false, _) => (end, 0),
        };
        Some(FreezeAt {
            uid: row.uid(),
            line,
            start,
        })
    }

    /// Turns the anchors of the row just frozen into frozen positions; `cuts` is how many
    /// pieces the row cut (each cut ends a line before the row's last piece).
    pub(crate) fn land_frozen(&mut self, at: Option<FreezeAt>, cuts: u64) {
        let Some(at) = at else { return };
        for slot in self.anchors.on_row(at.uid).to_vec() {
            let col = self.anchors.col_of(slot).unwrap_or(0);
            let pos = self.cut_pos(at.line, at.start.saturating_add(col), cuts);
            self.anchors.set_place(slot, Place::Frozen(pos));
        }
    }

    /// The position of offset `off` of a row that began line `line` and cut `cuts` pieces.
    fn cut_pos(&self, line: LineId, off: u32, cuts: u64) -> Pos {
        let (mut line, mut off) = (line, off);
        for _ in 0..cuts {
            match self.frozen.line_cells(line) {
                Some(cells) if off >= cells => {
                    off = off.saturating_sub(cells);
                    line = line.saturating_add(1);
                }
                _ => break,
            }
        }
        Pos { line, off }
    }
}

impl Screen {
    /// Drops every anchor stored below `first` with `reason`.
    pub(crate) fn anchors_prune(&mut self, first: LineId, reason: DropReason) {
        for slot in self.anchors.frozen_below(Pos {
            line: first,
            off: 0,
        }) {
            self.anchors.drop_slot(slot, reason);
        }
    }

    /// Drops every anchor that is pending or stored; live ones stay.
    pub(crate) fn anchors_clear(&mut self, reason: DropReason) {
        for slot in self
            .anchors
            .slots_where(|p| !matches!(p, Place::Live { .. }))
        {
            self.anchors.drop_slot(slot, reason);
        }
    }

    /// Drops every anchor on a live row.
    pub(crate) fn anchors_clear_live(&mut self, reason: DropReason) {
        for slot in self
            .anchors
            .slots_where(|p| matches!(p, Place::Live { .. }))
        {
            self.anchors.drop_slot(slot, reason);
        }
    }
}

impl Screen {
    /// A truncate removed the stored lines from `cut`: drop (or, clamping, move to the cut's
    /// first position) every stored anchor at or past it.
    pub(crate) fn anchors_truncate(&mut self, cut: LineId) {
        let from = Pos { line: cut, off: 0 };
        let moved = self.anchors.frozen_between(from, None);
        if moved.is_empty() {
            return;
        }
        // one walk for every anchor, not one per anchor
        let target = self.place_of_pos(from);
        for (_, slot) in moved {
            let clamp = self
                .anchors
                .handle(slot)
                .and_then(|h| self.anchors.entry(h))
                .is_some_and(|e| e.policy == AnchorPolicy::ClampOnChange);
            match (clamp, target) {
                (true, Ok(place)) => self.anchors.clamp_to(slot, place),
                _ => self.anchors.drop_slot(slot, DropReason::Discarded),
            }
        }
    }
}

impl Screen {
    /// The identity of live row `row`, which moves with the row through scrolls and is never
    /// reused; `None` out of range.
    pub fn row_uid(&self, row: u16) -> Option<RowUid> {
        self.grid.live_row(row).map(|r| r.uid)
    }

    /// The live row that currently has identity `uid`. O(rows).
    pub fn find_row_uid(&self, uid: RowUid) -> Option<u16> {
        (0..self.grid.rows()).find(|&r| self.grid.live_row(r).is_some_and(|l| l.uid == uid))
    }

    /// A shared handle to the count of scrollback clears.
    pub fn clear_epoch_handle(&self) -> crate::storage::history::ClearEpoch {
        self.frozen.clear_epoch_handle()
    }
}
