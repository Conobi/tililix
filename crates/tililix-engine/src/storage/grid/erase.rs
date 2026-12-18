//! Erase, insert and delete of cells and rows.

use std::ops::Range;

use super::row::RowMut;
use super::types::{Fill, FillKind};
use super::Grid;
use crate::storage::cell::{Cell, CellFlags, Content, Wide};
use crate::storage::style::StyleId;

impl RowMut<'_> {
    /// Blanks `start..end` (clamped), grown to whole wide pairs, with `fill`.
    pub(super) fn erase_range(&mut self, start: u16, end: u16, fill: Fill) {
        let cols = self.cols();
        let end = end.min(cols);
        if start >= end {
            return;
        }
        let mut lo = start;
        let mut hi = end;
        if self.cell(lo).wide() == Wide::SpacerTail {
            lo = lo.saturating_sub(1);
        }
        if self.cell(hi.saturating_sub(1)).wide() == Wide::Wide {
            hi = hi.saturating_add(1).min(cols);
        }
        let blank = Cell::new(Content::EMPTY, fill.style, CellFlags::NONE);
        let selective = fill.kind == FillKind::UnprotectedOnly;
        if let Some(span) = self.cells.get_mut(usize::from(lo)..usize::from(hi)) {
            for cell in span {
                if !(selective && cell.protected()) {
                    *cell = blank;
                }
            }
        }
        if fill.style != StyleId::DEFAULT {
            self.grow_extent(hi);
            self.note_style(fill.style);
        }
        self.demote();
        let to_end = end == cols;
        let from_start = start == 0;
        if to_end || from_start {
            self.update_flags(|flags| {
                let flags = if to_end {
                    flags.with_wrap(false)
                } else {
                    flags
                };
                if from_start {
                    flags.with_wrap_continuation(false)
                } else {
                    flags
                }
            });
        }
    }

    /// Blanks any wide pair that straddles the band `left..=right`: no pair crosses an edge.
    pub(super) fn repair_edges(&mut self, left: u16, right: u16) {
        match left.checked_sub(1) {
            Some(before) if self.cell(before).wide() == Wide::Wide => {
                self.set(before, Cell::EMPTY);
                if self.cell(left).wide() == Wide::SpacerTail {
                    self.set(left, Cell::EMPTY);
                }
            }
            _ if self.cell(left).wide() == Wide::SpacerTail => self.set(left, Cell::EMPTY),
            _ => {}
        }
        let after = right.saturating_add(1);
        if after < self.cols() {
            if self.cell(right).wide() == Wide::Wide {
                self.set(right, Cell::EMPTY);
                if self.cell(after).wide() == Wide::SpacerTail {
                    self.set(after, Cell::EMPTY);
                }
            } else if self.cell(after).wide() == Wide::SpacerTail {
                self.set(after, Cell::EMPTY);
            }
        } else if self.cell(right).wide() == Wide::Wide {
            self.set(right, Cell::EMPTY);
        }
    }

    /// ICH (`insert`) or DCH of `n` cells at `col` inside `col..=right`; returns the cells shifted.
    pub(super) fn shift_cells(
        &mut self,
        col: u16,
        n: u16,
        right: u16,
        fill_style: StyleId,
        insert: bool,
    ) -> u16 {
        let cols = self.cols();
        let last = cols.saturating_sub(1);
        let right = right.min(last);
        if col > right || n == 0 {
            return 0;
        }
        let width = right.saturating_sub(col).saturating_add(1);
        let n = n.min(width);
        // Cut every pair the shift would break, and keep a spacer head out of the row's interior.
        if right == last && self.cell(right).wide() == Wide::SpacerHead {
            self.set(right, Cell::EMPTY);
        }
        if self.cell(right).wide() == Wide::Wide {
            self.set(right, Cell::EMPTY);
            let after = right.saturating_add(1);
            if self.cell(after).wide() == Wide::SpacerTail {
                self.set(after, Cell::EMPTY);
            }
        }
        if self.cell(col).wide() == Wide::SpacerTail {
            self.set(col, Cell::EMPTY);
            if let Some(head) = col.checked_sub(1) {
                self.set(head, Cell::EMPTY);
            }
        }
        if !insert && n < width {
            let survivor = col.saturating_add(n);
            if self.cell(survivor).wide() == Wide::SpacerTail {
                self.set(survivor, Cell::EMPTY);
            }
        }
        let blank = Cell::new(Content::EMPTY, fill_style, CellFlags::NONE);
        let k = usize::from(n);
        if let Some(band) = self.cells.get_mut(usize::from(col)..=usize::from(right)) {
            if insert {
                band.rotate_right(k);
                band.iter_mut().take(k).for_each(|cell| *cell = blank);
            } else {
                band.rotate_left(k);
                band.iter_mut().rev().take(k).for_each(|cell| *cell = blank);
            }
        }
        self.repair_edges(col, right);
        self.grow_extent(cols);
        self.demote();
        self.note_style(fill_style);
        width.saturating_sub(n)
    }
}

impl Grid {
    /// Blanks the cells `cols` of `row` with `fill`; a wide pair is erased whole. Reaching the last
    /// column clears `wrap`, starting at column 0 clears `wrap_continuation`. Clears `SIMPLE`.
    pub fn erase_cells(&mut self, row: u16, cols: Range<u16>, fill: Fill) {
        if cols.start >= cols.end.min(self.size.cols) {
            return;
        }
        if let Some(mut r) = self.row_mut(row) {
            r.erase_range(cols.start, cols.end, fill);
        }
    }

    /// Erases whole rows. Kind `All` resets each row (flags included): a blank `SIMPLE` row for the
    /// default fill, a background-filled row otherwise; the `RowUid` stays. Kind `UnprotectedOnly`
    /// is `erase_cells(row, 0..cols, fill)` on each row.
    pub fn erase_rows(&mut self, rows: Range<u16>, fill: Fill) {
        let cols = self.size.cols;
        for r in rows.start..rows.end.min(self.size.rows) {
            let Some(mut row) = self.row_mut(r) else {
                continue;
            };
            match fill.kind {
                FillKind::UnprotectedOnly => row.erase_range(0, cols, fill),
                FillKind::All if fill.style == StyleId::DEFAULT => row.reset_blank(),
                FillKind::All => row.reset_filled(fill.style),
            }
            if fill.kind == FillKind::All && fill.style != StyleId::DEFAULT {
                self.stats.cells_copied = self.stats.cells_copied.saturating_add(u64::from(cols));
            }
        }
    }

    /// ICH: shifts `col..=right_margin` right by `n`; what passes the margin is lost, a pair cut by
    /// the margin is blanked, the inserted cells take `fill.style`. Sets `extent = cols`, clears `SIMPLE`.
    pub fn insert_cells(&mut self, row: u16, col: u16, n: u16, right_margin: u16, fill: Fill) {
        self.shift_in_row(row, col, n, right_margin, fill, true);
    }

    /// DCH: shifts `col+n..=right_margin` left; the freed right end takes `fill.style`.
    pub fn delete_cells(&mut self, row: u16, col: u16, n: u16, right_margin: u16, fill: Fill) {
        self.shift_in_row(row, col, n, right_margin, fill, false);
    }

    // Out of line, once: ICH and DCH through it then stay small enough to inline into their flag-keeping caller.
    #[inline(never)]
    fn shift_in_row(&mut self, row: u16, col: u16, n: u16, right: u16, fill: Fill, insert: bool) {
        if n == 0 || col >= self.size.cols || col > right {
            return;
        }
        let Some(mut r) = self.row_mut(row) else {
            return;
        };
        let moved = r.shift_cells(col, n, right, fill.style, insert);
        self.stats.cells_moved = self.stats.cells_moved.saturating_add(u64::from(moved));
    }
}
