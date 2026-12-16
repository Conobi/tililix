//! How anchors find their text again after a resize re-lays the rows out.

use super::{AnchorPolicy, DropReason, Place};
use crate::storage::grid::RowFlags;
use crate::storage::ids::{LineId, Pos, RowUid};
use crate::storage::resize::{CursorTrack, PlacedRow};
use crate::storage::screen::Screen;

/// The anchors to re-place, read before the resize changes anything.
pub(crate) struct Probes {
    /// Live anchors: the slot and the old (row, column) as a cursor-style track.
    pub(crate) rows: Vec<(u32, CursorTrack)>,
    /// Stored anchors in the open prefix being rejoined: the slot and the offset in the line.
    pub(crate) heads: Vec<(u32, usize)>,
}

/// Where an anchor lands: an index in the new content (pulled rows, then reflowed rows) and a column.
#[derive(Clone, Copy)]
pub(crate) struct Landing {
    pub(crate) slot: u32,
    pub(crate) idx: usize,
    pub(crate) col: u16,
}

impl Screen {
    /// Probes for the live anchors and, when `rejoined`, the anchors of the open prefix the
    /// resize joins to the top live row. `None` when a reserve fails. Read-only.
    pub(crate) fn anchor_probes(&self, rejoined: bool) -> Option<Probes> {
        let mut p = Probes {
            rows: Vec::new(),
            heads: Vec::new(),
        };
        p.rows.try_reserve_exact(self.anchors.len()).ok()?;
        if self.anchors.has_rows() {
            let cols = self.grid.size().cols.saturating_sub(1);
            self.walk_all(|w| {
                let Some(row) = w.live_row else { return true };
                for &slot in self.anchors.on_row(w.uid) {
                    let col = self.anchors.col_of(slot).unwrap_or(0);
                    let col = u16::try_from(col).unwrap_or(u16::MAX).min(cols);
                    p.rows.push((
                        slot,
                        CursorTrack {
                            row,
                            col,
                            pending_wrap: false,
                        },
                    ));
                }
                true
            });
        }
        if rejoined {
            let line = self.frozen.frozen_end();
            let end = Pos {
                line,
                off: self.frozen.open_cells(),
            };
            for (pos, slot) in self.anchors.frozen_between(Pos { line, off: 0 }, Some(end)) {
                p.heads.try_reserve(1).ok()?;
                p.heads.push((slot, usize::try_from(pos.off).ok()?));
            }
        }
        Some(p)
    }

    /// Landings of the stored anchors the pull takes back (`rows` are the picked rows, oldest
    /// line `oldest`, of which the first `prefix_cells` cells stay stored). Anchors that stay
    /// stored are left alone. Read-only; `None` when a reserve fails.
    pub(crate) fn pulled_landings(
        &self,
        rows: &[(PlacedRow, RowFlags)],
        oldest: Option<LineId>,
        prefix_cells: u32,
        cols: u16,
    ) -> Option<Vec<Landing>> {
        let mut out = Vec::new();
        let Some(oldest) = oldest else {
            return Some(out);
        };
        // The first row index of every picked line: a row that is not a continuation starts one.
        let mut firsts: Vec<usize> = Vec::new();
        firsts.try_reserve_exact(rows.len()).ok()?;
        for (i, (r, _)) in rows.iter().enumerate() {
            if i == 0 || !r.continuation {
                firsts.push(i);
            }
        }
        let from = Pos {
            line: oldest,
            off: prefix_cells,
        };
        let to = Pos {
            line: self.frozen.frozen_end(),
            off: 0,
        };
        for (pos, slot) in self.anchors.frozen_between(from, Some(to)) {
            let k = usize::try_from(pos.line.get().saturating_sub(oldest.get())).ok()?;
            let (Some(&first), end) = (
                firsts.get(k),
                firsts
                    .get(k.saturating_add(1))
                    .copied()
                    .unwrap_or(rows.len()),
            ) else {
                continue; // a line the pick did not reach: it stays stored
            };
            let off = usize::try_from(pos.off).ok()?;
            let line_rows = rows.get(first..end)?;
            let r = line_rows
                .partition_point(|(r, _)| r.start <= off)
                .saturating_sub(1);
            let start = line_rows.get(r).map_or(0, |(r, _)| r.start);
            let col = off
                .saturating_sub(start)
                .min(usize::from(cols.saturating_sub(1)));
            out.try_reserve(1).ok()?;
            out.push(Landing {
                slot,
                idx: first.saturating_add(r),
                col: u16::try_from(col).unwrap_or(0),
            });
        }
        Some(out)
    }

    /// Re-places the anchors after the grid rebuilt. `head` holds the uids of the minted head
    /// rows (content index = position), `lo` the first shown content index. A head row freezes
    /// next (its anchors are `Pending` until `land_frozen`), or is lost when `!keep_history`.
    pub(crate) fn land_anchors(
        &mut self,
        landings: &[Landing],
        head: &[RowUid],
        lo: usize,
        keep_history: bool,
    ) {
        let rows = self.grid.rows();
        for l in landings {
            let col = u32::from(l.col);
            let shown = l
                .idx
                .checked_sub(lo)
                .and_then(|i| u16::try_from(i).ok())
                .filter(|&i| i < rows);
            let place = match (l.idx < lo, shown) {
                (true, _) if keep_history => {
                    head.get(l.idx).map(|&uid| Place::Pending { uid, col })
                }
                (true, _) => {
                    self.anchor_row_lost(l.slot, DropReason::Pruned, 0, col);
                    continue;
                }
                (false, Some(i)) => self
                    .grid
                    .live_row(i)
                    .map(|r| Place::Live { uid: r.uid, col }),
                (false, None) => {
                    self.anchor_row_lost(
                        l.slot,
                        DropReason::Discarded,
                        rows.saturating_sub(1),
                        col,
                    );
                    continue;
                }
            };
            match place {
                Some(place) => self.anchors.set_place(l.slot, place),
                None => self.anchors.drop_slot(l.slot, DropReason::Stale),
            }
        }
    }

    /// Drops a lost anchor, or (clamp policy) moves it to the same column of live row `row`.
    fn anchor_row_lost(&mut self, slot: u32, reason: DropReason, row: u16, col: u32) {
        let clamp = self
            .anchors
            .handle(slot)
            .and_then(|h| self.anchors.entry(h))
            .filter(|e| e.policy == AnchorPolicy::ClampOnChange);
        let target = clamp.and_then(|_| self.grid.live_row(row));
        match target {
            Some(r) => self.anchors.clamp_to(slot, Place::Live { uid: r.uid, col }),
            None => self.anchors.drop_slot(slot, reason),
        }
    }
}
