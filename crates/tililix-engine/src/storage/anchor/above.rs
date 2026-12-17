//! Rows between an anchor and the live grid, counted from a per-screen table of the newest
//! closed lines so a flood of queries costs one build.

use super::Place;
use crate::storage::freeze::id_of;
use crate::storage::line_api::{line_rows, row_before, LineMap, LineText};
use crate::storage::screen::Screen;
use crate::storage::{Anchor, Pos};
use std::collections::BTreeMap;

/// Most rows `rows_above_live` counts; a farther anchor reports this.
pub const ROWS_ABOVE_CAP: u32 = 16_384;

/// The key a table is valid for: the store's end, tail and clear epochs, its first line and the width.
type Key = (u64, u64, u64, u64, u16);

/// Rows of the newest closed lines at one width, with the suffix sums.
pub(crate) struct TailRows {
    key: Key,
    first_id: u64,
    suffix: Vec<u64>,
}

/// What many `rows_above_live_with` queries of one capture share: the rows of the open line
/// and, per long line, one walk that answers every anchor on it. Valid for one screen state:
/// make a new one per capture.
#[derive(Default)]
pub struct AboveScan {
    open_rows: Option<u64>,
    maps: BTreeMap<u64, LineMap>,
    walks: u32,
}

impl AboveScan {
    /// Lines walked so far: one per wrapped line asked about, however many anchors it holds.
    pub fn walks(&self) -> u32 {
        self.walks
    }
}

impl Screen {
    /// Times the newest-lines table was rebuilt; a flood of queries on one key builds once.
    #[doc(hidden)]
    pub fn above_builds(&self) -> u64 {
        self.above_builds.get()
    }

    /// Rows from `a` down to the first live row, at most [`ROWS_ABOVE_CAP`]; `None` when the
    /// anchor is dropped or stale.
    pub fn rows_above_live(&self, a: Anchor) -> Option<u32> {
        self.rows_above(a, None)
    }

    /// [`Screen::rows_above_live`] for many anchors of one capture: the open line's rows are
    /// computed once and each wrapped line is walked once, whatever number of anchors it holds.
    pub fn rows_above_live_with(&self, scan: &mut AboveScan, a: Anchor) -> Option<u32> {
        self.rows_above(a, Some(scan))
    }

    fn rows_above(&self, a: Anchor, scan: Option<&mut AboveScan>) -> Option<u32> {
        let e = self.anchors.entry(a)?;
        match e.place? {
            Place::Live { .. } => Some(0),
            Place::Pending { uid, .. } => {
                let n = self.pending.len();
                let i = self.pending.iter().position(|r| r.uid() == uid)?;
                Some(clamp(
                    u64::try_from(n.saturating_sub(i)).unwrap_or(u64::MAX),
                ))
            }
            Place::Frozen(pos) => Some(clamp(self.rows_above_frozen(pos, scan)?)),
        }
    }

    fn rows_above_frozen(&self, pos: Pos, scan: Option<&mut AboveScan>) -> Option<u64> {
        let width = self.size().cols.max(1);
        let f = &self.frozen;
        let key = (
            f.frozen_end().get(),
            f.tail_epoch(),
            f.clear_epoch(),
            f.first_line().get(),
            width,
        );
        let stale = self.above.borrow().as_ref().is_none_or(|t| t.key != key);
        if stale {
            let t = self.build_tail_rows(key, width)?;
            *self.above.borrow_mut() = Some(t);
            self.above_builds
                .set(self.above_builds.get().saturating_add(1));
        }
        let table = self.above.borrow();
        let t = table.as_ref()?;
        let line = pos.line.get();
        if line < t.first_id {
            return Some(u64::from(ROWS_ABOVE_CAP));
        }
        let idx = usize::try_from(line.saturating_sub(t.first_id)).ok()?;
        let below = t.suffix.get(idx).copied().unwrap_or(0);
        let open_rows = || {
            f.open_line()
                .map_or(0, |l| u64::from(line_rows(&LineText::from(&l), width)))
        };
        let (open, before) = match scan {
            None => (open_rows(), self.rows_before_in_line(pos, width)?),
            Some(scan) => {
                let open = *scan.open_rows.get_or_insert_with(open_rows);
                (open, self.rows_before_mapped(scan, pos, width)?)
            }
        };
        Some(
            below
                .saturating_add(open)
                .saturating_add(u64::try_from(self.pending.len()).unwrap_or(u64::MAX))
                .saturating_sub(before),
        )
    }

    fn rows_before_in_line(&self, pos: Pos, width: u16) -> Option<u64> {
        let f = &self.frozen;
        let line = if pos.line == f.frozen_end() {
            LineText::from(&f.open_line()?)
        } else {
            if f.line_cells(pos.line)? <= u32::from(width) {
                return Some(u64::from(
                    crate::storage::wrap::row_col_of(pos.off, width).0,
                ));
            }
            LineText::from(&f.line(pos.line)?.ok()?)
        };
        Some(u64::from(row_before(&line, width, pos.off)))
    }

    /// `rows_before_in_line` through the scan's per-line maps.
    fn rows_before_mapped(&self, scan: &mut AboveScan, pos: Pos, width: u16) -> Option<u64> {
        let f = &self.frozen;
        let open = pos.line == f.frozen_end();
        let cells = if open {
            f.open_cells()
        } else {
            f.line_cells(pos.line)?
        };
        if cells <= u32::from(width) {
            return self.rows_before_in_line(pos, width);
        }
        let id = pos.line.get();
        if !scan.maps.contains_key(&id) {
            let line = if open {
                LineText::from(&f.open_line()?)
            } else {
                LineText::from(&f.line(pos.line)?.ok()?)
            };
            scan.walks = scan.walks.saturating_add(1);
            scan.maps.insert(id, LineMap::new(line, width));
        }
        match scan.maps.get_mut(&id)?.row_before(pos.off) {
            Some(rows) => Some(u64::from(rows)),
            None => self.rows_before_in_line(pos, width),
        }
    }

    fn build_tail_rows(&self, key: Key, width: u16) -> Option<TailRows> {
        let f = &self.frozen;
        let (first, end) = (f.first_line().get(), f.frozen_end().get());
        let mut rev: Vec<u32> = Vec::new();
        let (mut id, mut sum) = (end, 0_u64);
        while id > first && sum < u64::from(ROWS_ABOVE_CAP) {
            id = id.saturating_sub(1);
            let lid = id_of(id);
            let rows = if f.line_cells(lid)? <= u32::from(width) {
                1
            } else {
                line_rows(&LineText::from(&f.line(lid)?.ok()?), width)
            };
            rev.try_reserve(1).ok()?;
            rev.push(rows);
            sum = sum.saturating_add(u64::from(rows));
        }
        let mut suffix = vec![0_u64; rev.len()];
        let mut acc = 0_u64;
        for (slot, rows) in suffix.iter_mut().rev().zip(rev.iter()) {
            // `rev` runs newest first, `suffix` oldest first: walk both from the newest
            acc = acc.saturating_add(u64::from(*rows));
            *slot = acc;
        }
        Some(TailRows {
            key,
            first_id: id,
            suffix,
        })
    }
}

fn clamp(rows: u64) -> u32 {
    u32::try_from(rows.min(u64::from(ROWS_ABOVE_CAP))).unwrap_or(ROWS_ABOVE_CAP)
}
