//! Hit-testing on a frame without the terminal lock: cells to positions and back, and the
//! visible part of a span. Offset arithmetic is selection's (`readers::selection::offset`).

use super::{CellSpan, Place, SelectionSpan};
use crate::readers::frame::{Frame, FrameRow, RowKind};
use crate::readers::selection::offset::{col_to_off, off_to_col, widen_cols};
use crate::readers::selection::{Hit, Selection};
use crate::readers::view::Mode;
use crate::storage::{LineId, Pos, Wide};

/// Where `pos` falls among the keyed rows: its place and the index in `keyed` of the first
/// keyed row after it.
struct Found {
    place: Place,
    next: usize,
}

fn is_head(row: &FrameRow) -> bool {
    row.cells()
        .last()
        .is_some_and(|c| c.wide() == Wide::SpacerHead)
}

impl Frame {
    /// Rebuilds the index of keyed rows when the frame changed since it was built. A live frame
    /// keys every row, so its index is the identity and costs nothing to keep.
    #[inline]
    pub(in crate::readers) fn rebuild_keyed(&mut self) {
        if self.view.keyed_generation == Some(self.generation) {
            return;
        }
        self.view.keyed_generation = Some(self.generation);
        self.view.keyed_all = self.view.mode == Mode::Live;
        if self.view.keyed_all {
            return;
        }
        self.view.keyed.clear();
        let keyed = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                matches!(r.kind(), RowKind::Live | RowKind::Frozen) && r.key().is_some()
            })
            .map(|(i, _)| u16::try_from(i).unwrap_or(u16::MAX));
        self.view.keyed.extend(keyed);
    }

    /// Rows that carry a key.
    fn keyed_len(&self) -> usize {
        if self.view.keyed_all {
            self.rows.len()
        } else {
            self.view.keyed.len()
        }
    }

    fn keyed_row(&self, i: usize) -> Option<(usize, &FrameRow)> {
        let r = if self.view.keyed_all {
            i
        } else {
            usize::from(*self.view.keyed.get(i)?)
        };
        Some((r, self.rows.get(r)?))
    }

    /// The position of the cell at (`row`, `col`); `None` outside the frame or on a blank or
    /// corrupt row. A spacer head names the first offset of the next row.
    pub fn pos_at(&self, row: usize, col: usize) -> Option<Pos> {
        let r = self.rows.get(row)?;
        let key = match r.kind() {
            RowKind::Live | RowKind::Frozen => r.key()?,
            RowKind::Blank | RowKind::Corrupt => return None,
        };
        let col = u16::try_from(col).ok()?;
        if usize::from(col) >= r.cells().len() {
            return None;
        }
        Some(Pos {
            line: key.line,
            off: col_to_off(key.start, col),
        })
    }

    fn find(&self, pos: Pos) -> Found {
        let (mut lo, mut hi) = (0_usize, self.keyed_len());
        while lo < hi {
            let mid = lo.saturating_add(hi.saturating_sub(lo) / 2);
            let at_or_before = self
                .keyed_row(mid)
                .and_then(|(_, r)| r.key())
                .is_some_and(|k| (k.line.get(), k.start) <= (pos.line.get(), pos.off));
            if at_or_before {
                lo = mid.saturating_add(1);
            } else {
                hi = mid;
            }
        }
        let at = lo;
        let Some((r, row)) = at.checked_sub(1).and_then(|i| self.keyed_row(i)) else {
            return Found {
                place: Place::Above,
                next: 0,
            };
        };
        let (Some(key), Ok(cols)) = (row.key(), u16::try_from(row.cells().len())) else {
            return Found {
                place: Place::Gap,
                next: at,
            };
        };
        let last_keyed = at >= self.keyed_len();
        let place = if key.line == pos.line {
            match off_to_col(key.start, cols, is_head(row), pos.off) {
                Some(c) => Place::At {
                    row: r,
                    col: usize::from(c),
                },
                // past the row with nothing after it on the line in the frame
                None if row.wraps() => {
                    if last_keyed {
                        Place::Below
                    } else {
                        Place::Gap
                    }
                }
                None => Place::At {
                    row: r,
                    col: usize::from(cols.saturating_sub(1)),
                },
            }
        } else if last_keyed {
            Place::Below
        } else {
            Place::Gap
        };
        Found { place, next: at }
    }

    /// The cell showing `pos`. `Above` and `Below` lie outside the frame; `Gap` lies between
    /// two rows of the frame whose lines are not in it (a skipped block). A position past the
    /// end of a line that does not wrap names the row's last column.
    pub fn cell_at(&self, pos: Pos) -> Place {
        self.find(pos).place
    }

    /// The first and last line the frame shows; `None` without a keyed row.
    pub fn view_lines(&self) -> Option<(LineId, LineId)> {
        let first = self.keyed_row(0)?.1.key()?.line;
        let last = self
            .keyed_row(self.keyed_len().checked_sub(1)?)?
            .1
            .key()?
            .line;
        Some((first, last))
    }

    fn last_col(&self, row: usize) -> usize {
        self.rows
            .get(row)
            .map_or(0, |r| r.cells().len().saturating_sub(1))
    }

    /// The cells of the frame between two positions, inclusive and in reading order, clamped
    /// to what the frame shows and widened over wide characters; `None` when both ends lie on
    /// the same outside of the frame.
    pub fn visible_span_between(&self, a: Pos, b: Pos) -> Option<CellSpan> {
        let (a, b) = if (a.line.get(), a.off) <= (b.line.get(), b.off) {
            (a, b)
        } else {
            (b, a)
        };
        let first = self.find(a);
        let first = match first.place {
            Place::At { row, col } => (row, col),
            Place::Above => (self.keyed_row(0)?.0, 0),
            Place::Gap => (self.keyed_row(first.next)?.0, 0),
            Place::Below => return None,
        };
        let last = self.find(b);
        let last = match last.place {
            Place::At { row, col } => (row, col),
            Place::Below => {
                let r = self.keyed_row(self.keyed_len().checked_sub(1)?)?.0;
                (r, self.last_col(r))
            }
            Place::Gap => {
                let r = self.keyed_row(last.next.checked_sub(1)?)?.0;
                (r, self.last_col(r))
            }
            Place::Above => return None,
        };
        if first > last {
            return None;
        }
        let widen = |(row, col): (usize, usize), left: bool| {
            let cells = self.rows.get(row).map(FrameRow::cells)?;
            let cols = u16::try_from(cells.len()).ok()?;
            let c = u16::try_from(col).ok()?;
            let wide = |i: u16| cells.get(usize::from(i)).map_or(Wide::Narrow, |x| x.wide());
            let (lo, hi) = widen_cols(cols, c, c, wide)?;
            Some((row, usize::from(if left { lo } else { hi })))
        };
        Some((widen(first, true)?, widen(last, false)?))
    }

    /// The visible cells of a selection's span.
    pub fn visible_span(&self, selection: &Selection) -> Option<SelectionSpan> {
        let (a, b) = selection.span()?;
        self.visible_span_between(a, b)
    }

    /// The pointer event for the cell at (`row`, `col`), tagged with this frame's live epoch;
    /// `None` where `pos_at` is.
    pub fn hit_at(&self, row: usize, col: usize) -> Option<Hit> {
        let pos = self.pos_at(row, col)?;
        let r = self.rows.get(row)?;
        let uid = match r.id() {
            crate::readers::frame::RowId::Live(uid) => Some(uid),
            _ => None,
        };
        Some(Hit::new(row, col, uid, pos, self.live_epoch()).on_screen(self.screen_key()))
    }
}
