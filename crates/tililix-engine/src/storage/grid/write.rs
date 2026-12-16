//! Cell writers: `impl RowMut` does the work on one row, `impl Grid` is the public API.

use super::flags::RowFlags;
use super::row::{Row, RowMut};
use super::simple::keeps_simple;
use super::types::{CellAttrs, ExtendResult, NoRoom, PutOutcome};
use super::Grid;
use crate::storage::cell::{Cell, CellFlags, Content, Wide};
use crate::storage::style::StyleId;
use crate::storage::tables::Tables;

impl RowMut<'_> {
    /// Blanks the other half of a wide pair that overwriting `col` would leave behind.
    pub(super) fn break_pair_at(&mut self, col: u16) {
        match self.cell(col).wide() {
            Wide::Wide => {
                let tail = col.saturating_add(1);
                if self.cell(tail).wide() == Wide::SpacerTail {
                    self.set(tail, Cell::EMPTY);
                }
            }
            Wide::SpacerTail => {
                if let Some(head) = col.checked_sub(1) {
                    if self.cell(head).wide() == Wide::Wide {
                        self.set(head, Cell::EMPTY);
                    }
                }
            }
            Wide::Narrow | Wide::SpacerHead => {}
        }
    }

    /// Writes the leading printable-ASCII bytes of `bytes` from `col`; returns how many fit.
    pub(super) fn put_ascii(
        &mut self,
        col: u16,
        bytes: &[u8],
        style: StyleId,
        attrs: CellAttrs,
    ) -> u16 {
        let room = usize::from(self.cols().saturating_sub(col));
        let run = printable_prefix(bytes.get(..room).unwrap_or(bytes));
        let Ok(n) = u16::try_from(run) else { return 0 };
        if n == 0 {
            return 0;
        }
        let end = col.saturating_add(n);
        self.break_pair_at(col);
        self.break_pair_at(end.saturating_sub(1));
        let kept = keeps_simple(
            self.flags.simple(),
            self.extent,
            self.text_style,
            col,
            style,
            attrs,
        );
        let flags = CellFlags::new(Wide::Narrow, attrs.semantic, attrs.protected);
        if let Some(span) = self.cells.get_mut(usize::from(col)..usize::from(end)) {
            // One style-and-flags store per cell, then only the content word.
            span.fill(Cell::new(Content::EMPTY, style, flags));
            for (cell, &byte) in span.iter_mut().zip(bytes) {
                cell.set_content(Content::scalar(char::from(byte)));
            }
        }
        match kept {
            Some(text_style) => self.text_style = text_style,
            None => self.clear_simple(),
        }
        self.grow_extent(end);
        self.note_style(style);
        n
    }

    /// Writes `content` as a narrow or wide cell at `col`, breaking any pair it overlaps.
    pub(super) fn put_content(
        &mut self,
        col: u16,
        content: Content,
        wide: bool,
        style: StyleId,
        attrs: CellAttrs,
    ) -> PutOutcome {
        let width: u16 = if wide { 2 } else { 1 };
        if !fits(self.cols(), col, width) {
            return PutOutcome::NoRoom;
        }
        let tail = col.saturating_add(1);
        self.break_pair_at(col);
        if wide {
            self.break_pair_at(tail);
        }
        let kind = if wide { Wide::Wide } else { Wide::Narrow };
        self.set(
            col,
            Cell::new(
                content,
                style,
                CellFlags::new(kind, attrs.semantic, attrs.protected),
            ),
        );
        if wide {
            let flags = CellFlags::new(Wide::SpacerTail, attrs.semantic, attrs.protected);
            self.set(tail, Cell::new(Content::EMPTY, style, flags));
        }
        self.clear_simple();
        self.grow_extent(col.saturating_add(width));
        self.note_style(style);
        if content.cluster_index().is_some() {
            self.note_cluster();
        }
        PutOutcome::Written
    }

    /// Replaces the content of a non-empty cell, keeping its style and flags.
    pub(super) fn replace_content(&mut self, col: u16, content: Content) {
        let cell = self.cell(col);
        self.set(col, Cell::new(content, cell.style(), cell.flags()));
        self.clear_simple();
        self.note_cluster();
    }

    /// Turns the narrow cell at `col` into a wide one with a tail at `col + 1`.
    pub(super) fn widen(&mut self, col: u16) {
        let cell = self.cell(col);
        let tail = col.saturating_add(1);
        self.break_pair_at(tail);
        self.set(
            col,
            Cell::new(
                cell.content(),
                cell.style(),
                cell.flags().with_wide(Wide::Wide),
            ),
        );
        self.set(
            tail,
            Cell::new(
                Content::EMPTY,
                cell.style(),
                cell.flags().with_wide(Wide::SpacerTail),
            ),
        );
        self.clear_simple();
        self.grow_extent(col.saturating_add(2));
    }

    /// Turns the wide cell at `col` narrow and blanks its tail.
    pub(super) fn narrow(&mut self, col: u16) {
        let cell = self.cell(col);
        self.set(
            col,
            Cell::new(
                cell.content(),
                cell.style(),
                cell.flags().with_wide(Wide::Narrow),
            ),
        );
        let tail = col.saturating_add(1);
        if self.cell(tail).wide() == Wide::SpacerTail {
            self.set(tail, Cell::EMPTY);
        }
        self.clear_simple();
    }

    /// Marks the last cell a spacer head, carrying the writer's `style` and `attrs` as a printed cell
    /// would (libghostty writes the head with the pen), and sets `wrap`.
    pub(super) fn spacer_head(&mut self, style: StyleId, attrs: CellAttrs) {
        let cols = self.cols();
        let last = cols.saturating_sub(1);
        self.break_pair_at(last);
        let head = CellFlags::new(Wide::SpacerHead, attrs.semantic, attrs.protected);
        self.set(last, Cell::new(Content::EMPTY, style, head));
        self.grow_extent(cols);
        self.note_style(style);
        self.clear_simple();
        self.update_flags(|f| f.with_wrap(true));
    }
}

impl Grid {
    /// Writes narrow printable ASCII (`0x20..=0x7E`) from `col` until the first other byte, the row
    /// end or the end of `bytes`; returns the cells written. The only writer that keeps `SIMPLE`.
    pub fn put_ascii(
        &mut self,
        row: u16,
        col: u16,
        bytes: &[u8],
        style: StyleId,
        attrs: CellAttrs,
    ) -> u16 {
        if col >= self.size.cols || !bytes.first().is_some_and(|b| (0x20..=0x7E).contains(b)) {
            return 0;
        }
        match self.row_mut(row) {
            Some(mut r) => r.put_ascii(col, bytes, style, attrs),
            None => 0,
        }
    }
}

/// Length of the leading run of printable ASCII (`0x20..=0x7E`) in `bytes`.
fn printable_prefix(bytes: &[u8]) -> usize {
    const LANE: usize = 16;
    let mut done = 0usize;
    for chunk in bytes.chunks_exact(LANE) {
        // Branch-free per lane so the compiler vectorizes the check.
        if !chunk
            .iter()
            .fold(true, |ok, &b| ok & (b.wrapping_sub(0x20) < 0x5F))
        {
            break;
        }
        done = done.saturating_add(LANE);
    }
    let tail = bytes.get(done..).unwrap_or_default();
    done.saturating_add(
        tail.iter()
            .take_while(|&&b| (0x20..=0x7E).contains(&b))
            .count(),
    )
}

/// Whether `width` columns starting at `col` lie inside a row of `cols`.
fn fits(cols: u16, col: u16, width: u16) -> bool {
    u32::from(col).saturating_add(u32::from(width)) <= u32::from(cols)
}

impl Grid {
    fn put_at(
        &mut self,
        row: u16,
        col: u16,
        content: Content,
        wide: bool,
        style: StyleId,
        attrs: CellAttrs,
    ) -> PutOutcome {
        if !fits(self.size.cols, col, if wide { 2 } else { 1 }) {
            return PutOutcome::NoRoom;
        }
        match self.row_mut(row) {
            Some(mut r) => r.put_content(col, content, wide, style, attrs),
            None => PutOutcome::NoRoom,
        }
    }

    /// Writes one scalar of `width` 1 (narrow) or more (wide, two cells). Width 0 is refused; a
    /// wide cell at the last column is refused (`NoRoom`: the printer sets a spacer head and wraps).
    /// Overwriting half of a wide pair blanks the other half. Clears `SIMPLE`.
    pub fn put(
        &mut self,
        row: u16,
        col: u16,
        ch: char,
        width: u8,
        style: StyleId,
        attrs: CellAttrs,
    ) -> PutOutcome {
        if width == 0 {
            return PutOutcome::ZeroWidth;
        }
        self.put_at(row, col, Content::scalar(ch), width > 1, style, attrs)
    }

    /// Writes a multi-scalar cluster through the pool; a refused cluster degrades to its first scalar.
    #[allow(clippy::too_many_arguments)] // the argument list is the spec's
    pub fn put_cluster(
        &mut self,
        tables: &mut Tables,
        row: u16,
        col: u16,
        cluster: &str,
        width: u8,
        style: StyleId,
        attrs: CellAttrs,
    ) -> PutOutcome {
        let mut scalars = cluster.chars();
        let Some(first) = scalars.next() else {
            return PutOutcome::ZeroWidth;
        };
        if width == 0 {
            return PutOutcome::ZeroWidth;
        }
        let wide = width > 1;
        if row >= self.size.rows || !fits(self.size.cols, col, if wide { 2 } else { 1 }) {
            return PutOutcome::NoRoom;
        }
        let content = if scalars.next().is_none() {
            Content::scalar(first)
        } else {
            tables
                .intern_cluster(cluster)
                .and_then(Content::cluster)
                .unwrap_or(Content::scalar(first))
        };
        self.put_at(row, col, content, wide, style, attrs)
    }

    /// Appends a combining or joining scalar to the cell's cluster (a lone scalar becomes one).
    pub fn extend_cell(
        &mut self,
        tables: &mut Tables,
        row: u16,
        col: u16,
        mark: char,
    ) -> ExtendResult {
        let cell = self.cell(row, col);
        if matches!(cell.wide(), Wide::SpacerTail | Wide::SpacerHead) {
            return ExtendResult::NoCell;
        }
        self.scratch.clear();
        if let Some(ch) = cell.scalar() {
            self.scratch.push(ch);
        } else if let Some(index) = cell.cluster_index() {
            self.scratch.push_str(tables.cluster(index));
        }
        if self.scratch.is_empty() {
            return ExtendResult::NoCell;
        }
        self.scratch.push(mark);
        // `intern_cluster` refuses a cluster over the caps, which is `ClusterFull` below.
        let Some(content) = tables
            .intern_cluster(&self.scratch)
            .and_then(Content::cluster)
        else {
            return ExtendResult::ClusterFull;
        };
        match self.row_mut(row) {
            Some(mut r) => {
                r.replace_content(col, content);
                ExtendResult::Extended
            }
            None => ExtendResult::NoCell,
        }
    }

    /// VS16: turns a narrow cell wide, writing a spacer tail at `col + 1`. An empty or already-wide
    /// cell is left alone (`Ok`); the last column has no room.
    pub fn widen_to_wide(&mut self, row: u16, col: u16) -> Result<(), NoRoom> {
        let cell = self.cell(row, col);
        if cell.wide() != Wide::Narrow || cell.content() == Content::EMPTY {
            return Ok(());
        }
        if !fits(self.size.cols, col, 2) {
            return Err(NoRoom);
        }
        match self.row_mut(row) {
            Some(mut r) => {
                r.widen(col);
                Ok(())
            }
            None => Err(NoRoom),
        }
    }

    /// VS15: turns a wide cell narrow and blanks its tail; a no-op on any other cell.
    pub fn narrow_to_narrow(&mut self, row: u16, col: u16) {
        if self.cell(row, col).wide() != Wide::Wide {
            return;
        }
        if let Some(mut r) = self.row_mut(row) {
            r.narrow(col);
        }
    }

    /// Marks the last cell of the row a spacer head and sets `wrap` (a one-column row has none).
    pub fn set_spacer_head(&mut self, row: u16) {
        self.set_spacer_head_with(row, StyleId::DEFAULT, CellAttrs::default());
    }

    /// `set_spacer_head` for a head that carries the pen's `style` and `attrs` (protection, semantic).
    pub fn set_spacer_head_with(&mut self, row: u16, style: StyleId, attrs: CellAttrs) {
        if self.size.cols < 2 {
            return;
        }
        if let Some(mut r) = self.row_mut(row) {
            r.spacer_head(style, attrs);
        }
    }

    /// Sets the host-owned flags (wrap, continuation, prompt, placeholder, no-reflow, legacy
    /// width); `SIMPLE`, `STYLED` and `GRAPHEME` are the engine's and are not changed. A change of
    /// nothing stamps nothing. Clearing `wrap` blanks a spacer head, which only a wrapped row may hold.
    pub fn set_row_flags(&mut self, row: u16, flags: RowFlags) {
        let Some(current) = self.row_at(row).map(Row::flags) else {
            return;
        };
        let merged = current.with_settable_from(flags);
        if merged == current {
            return;
        }
        if let Some(mut r) = self.row_mut(row) {
            let last = r.cols().saturating_sub(1);
            if current.wrap() && !merged.wrap() && r.cell(last).wide() == Wide::SpacerHead {
                r.set(last, Cell::EMPTY);
            }
            r.set_flags(merged);
        }
    }
}
