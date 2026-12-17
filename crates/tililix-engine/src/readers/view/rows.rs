//! The sink `ViewPlan::fill` writes into: it builds the frame's new rows, takes held live rows
//! from the old ones, and numbers frozen cells with frame-local ids.

use super::locals::FrameLocals;
use crate::readers::frame::{FrameRow, RowKind, RowPlan};
use crate::storage::block::LinkOwned;
use crate::storage::{Cell, LinkId, RowFlags, RowKey, RowSink, RowUid, Style, StyleId};

/// What one fill did, for the report.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Counts {
    /// Stored rows pushed.
    pub frozen: u32,
    /// Marker rows of blocks that failed to decode.
    pub corrupt: u32,
    /// Live rows copied.
    pub copied: u32,
    /// Held rows that moved to another index.
    pub moved: u32,
    /// Held rows that stayed.
    pub kept: u32,
    /// Cells copied from live rows.
    pub cells_copied: u64,
    /// Held rows the plan named that the frame no longer had (blanked).
    pub lost_kept: u32,
    /// Rows pushed past the window and dropped.
    pub dropped: u32,
}

/// The finished rows, their plan and the locals the frozen cells refer to.
#[derive(Debug)]
pub struct Built {
    /// The window's rows, top to bottom.
    pub rows: Vec<FrameRow>,
    /// What each row cost: kept, moved or built.
    pub plan: Vec<RowPlan>,
    /// The ids frozen cells refer to.
    pub locals: FrameLocals,
    /// What the fill did.
    pub counts: Counts,
    /// Old rows nothing claimed, shells for the next fill.
    pub spare: Vec<FrameRow>,
}

/// Builds the rows of one viewport fill. Held live rows move out of the old rows by uid, so a
/// kept row costs no cell copy; every other row is built into a recycled shell.
pub struct FrameRows {
    old: Vec<FrameRow>,
    by_uid: Vec<(u64, u16)>,
    shells: Vec<FrameRow>,
    out: Vec<FrameRow>,
    plan: Vec<RowPlan>,
    locals: FrameLocals,
    cols: usize,
    window: usize,
    counts: Counts,
    failed: bool,
}

impl FrameRows {
    /// A sink over the previous rows, building at most `window` rows of `cols` cells.
    pub fn new(old: Vec<FrameRow>, cols: usize, window: usize) -> FrameRows {
        FrameRows::with_locals(old, cols, window, FrameLocals::default())
    }

    /// As [`FrameRows::new`], numbering frozen cells in `locals` (cleared first).
    pub fn with_locals(
        mut old: Vec<FrameRow>,
        cols: usize,
        window: usize,
        mut locals: FrameLocals,
    ) -> FrameRows {
        locals.clear();
        let mut by_uid: Vec<(u64, u16)> = Vec::new();
        let mut shells: Vec<FrameRow> = Vec::new();
        let mut failed = by_uid.try_reserve_exact(old.len()).is_err();
        for (i, row) in old.iter_mut().enumerate() {
            match (row.kind, row.uid, u16::try_from(i)) {
                (RowKind::Live, Some(uid), Ok(i)) if !failed => by_uid.push((uid.get(), i)),
                (RowKind::Live, ..) => {}
                _ => {
                    if shells.try_reserve(1).is_ok() {
                        shells.push(std::mem::take(row));
                    }
                }
            }
        }
        by_uid.sort_unstable();
        let mut out = Vec::new();
        let mut plan = Vec::new();
        failed |= out.try_reserve_exact(window).is_err() || plan.try_reserve_exact(window).is_err();
        FrameRows {
            old,
            by_uid,
            shells,
            out,
            plan,
            locals,
            cols,
            window,
            counts: Counts::default(),
            failed,
        }
    }

    /// A shell with room for `cols` cells and no cells in it.
    fn shell(&mut self) -> Option<FrameRow> {
        let mut shell = self.shells.pop().unwrap_or_default();
        shell.cells.clear();
        shell.cells.try_reserve_exact(self.cols).ok()?;
        Some(shell)
    }

    /// Stores a row built from `cells` (padded or cut to `cols`); returns whether it was kept.
    fn push_built(
        &mut self,
        kind: RowKind,
        key: Option<RowKey>,
        uid: Option<RowUid>,
        flags: RowFlags,
        cells: &[Cell],
    ) {
        if self.out.len() >= self.window || self.failed {
            self.counts.dropped = self.counts.dropped.saturating_add(1);
            return;
        }
        let Some(mut row) = self.shell() else {
            self.failed = true;
            return;
        };
        row.cells
            .extend_from_slice(cells.get(..self.cols).unwrap_or(cells));
        row.cells.resize(self.cols, Cell::EMPTY);
        row.kind = kind;
        row.key = key;
        row.uid = uid;
        row.flags = flags;
        row.stamp = 0;
        self.out.push(row);
        self.plan.push(RowPlan::Copy);
    }

    /// Ends the fill: pads the window with blank rows to `window` rows, or cuts it there.
    pub fn finish(mut self, window: usize) -> Built {
        while self.out.len() < window {
            if self.out.len() >= self.window.max(window) {
                break;
            }
            let Some(mut row) = self.shell() else { break };
            row.cells.resize(self.cols, Cell::EMPTY);
            row.kind = RowKind::Blank;
            row.key = None;
            row.uid = None;
            row.flags = RowFlags::EMPTY;
            row.stamp = 0;
            if self.out.try_reserve(1).is_err() || self.plan.try_reserve(1).is_err() {
                break;
            }
            self.out.push(row);
            self.plan.push(RowPlan::Copy);
        }
        self.out.truncate(window);
        self.plan.truncate(window);
        let mut spare = self.shells;
        spare.extend(
            self.old
                .into_iter()
                .filter(|r| r.kind != RowKind::Live || r.uid.is_some()),
        );
        Built {
            rows: self.out,
            plan: self.plan,
            locals: self.locals,
            counts: self.counts,
            spare,
        }
    }
}

impl RowSink for FrameRows {
    fn push_live_copy(&mut self, uid: RowUid, _changed_at: u64, flags: RowFlags, cells: &[Cell]) {
        self.push_live_copy_at(
            RowKey {
                line: crate::storage::LineId::ORIGIN,
                start: 0,
            },
            uid,
            _changed_at,
            flags,
            cells,
        );
    }

    fn push_live_keep(&mut self, uid: RowUid) {
        self.push_live_keep_at(
            RowKey {
                line: crate::storage::LineId::ORIGIN,
                start: 0,
            },
            uid,
        );
    }

    fn push_frozen(&mut self, flags: RowFlags, cells: &[Cell]) {
        self.push_built(RowKind::Frozen, None, None, flags, cells);
        self.counts.frozen = self.counts.frozen.saturating_add(1);
    }

    fn push_frozen_at(&mut self, key: RowKey, flags: RowFlags, cells: &[Cell]) {
        self.push_built(RowKind::Frozen, Some(key), None, flags, cells);
        self.counts.frozen = self.counts.frozen.saturating_add(1);
    }

    fn push_live_copy_at(
        &mut self,
        key: RowKey,
        uid: RowUid,
        _changed_at: u64,
        flags: RowFlags,
        cells: &[Cell],
    ) {
        self.push_built(RowKind::Live, Some(key), Some(uid), flags, cells);
        self.counts.copied = self.counts.copied.saturating_add(1);
        let n = u64::try_from(cells.len().min(self.cols)).unwrap_or(u64::MAX);
        self.counts.cells_copied = self.counts.cells_copied.saturating_add(n);
    }

    fn push_live_keep_at(&mut self, key: RowKey, uid: RowUid) {
        if self.out.len() >= self.window || self.failed {
            self.counts.dropped = self.counts.dropped.saturating_add(1);
            return;
        }
        let at = self
            .by_uid
            .binary_search_by_key(&uid.get(), |e| e.0)
            .ok()
            .and_then(|i| self.by_uid.get(i))
            .map(|e| usize::from(e.1));
        let taken = at.and_then(|j| {
            self.old
                .get_mut(j)
                .map(|r| (j, std::mem::take(r)))
                .filter(|(_, r)| r.uid == Some(uid))
        });
        let Some((from, mut row)) = taken else {
            self.counts.lost_kept = self.counts.lost_kept.saturating_add(1);
            self.push_built(RowKind::Blank, None, None, RowFlags::EMPTY, &[]);
            return;
        };
        let here = self.out.len();
        let step = if from == here && row.key == Some(key) {
            self.counts.kept = self.counts.kept.saturating_add(1);
            RowPlan::Keep
        } else {
            self.counts.moved = self.counts.moved.saturating_add(1);
            RowPlan::Move {
                from: u16::try_from(from).unwrap_or(u16::MAX),
            }
        };
        row.key = Some(key);
        self.out.push(row);
        self.plan.push(step);
    }

    fn push_blank(&mut self) {
        self.push_built(RowKind::Blank, None, None, RowFlags::EMPTY, &[]);
    }

    fn push_corrupt(&mut self) {
        let marker = [Cell::new(
            crate::storage::Content::scalar('\u{FFFD}'),
            StyleId::DEFAULT,
            crate::storage::CellFlags::NONE,
        )];
        self.push_built(RowKind::Corrupt, None, None, RowFlags::EMPTY, &marker);
        self.counts.corrupt = self.counts.corrupt.saturating_add(1);
    }

    fn local_style(&mut self, style: &Style) -> StyleId {
        self.locals.style(style)
    }

    fn local_cluster(&mut self, text: &str) -> u32 {
        self.locals.cluster(text)
    }

    fn local_link(&mut self, link: &LinkOwned) -> LinkId {
        self.locals.link(link)
    }
}
