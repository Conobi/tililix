//! Cell writers: `impl RowMut` does the work on one row, `impl Grid` is the public API.

use super::flags::RowFlags;
use super::row::{Row, RowMut};
use super::simple::keeps_simple;
use super::types::{CellAttrs, ExtendResult, MixedRun, NarrowRun, NoRoom, PutOutcome};
use super::Grid;
use crate::storage::cell::{Cell, CellFlags, Content, Wide};
use crate::storage::style::StyleId;
use crate::storage::tables::{ParentKey, Tables};
use crate::unicode::{narrow_lone, Printable};

impl RowMut<'_> {
    /// Blanks the other half of a wide pair that overwriting `col` would leave behind.
    pub(super) fn break_pair_at(&mut self, col: u16) {
        match self.cell(col).wide() {
            Wide::Wide => {
                let tail = col.saturating_add(1);
                if self.cell(tail).wide() == Wide::SpacerTail {
                    self.set(tail, Cell::EMPTY);
                    self.note_blank();
                }
            }
            Wide::SpacerTail => {
                if let Some(head) = col.checked_sub(1) {
                    if self.cell(head).wide() == Wide::Wide {
                        self.set(head, Cell::EMPTY);
                        self.note_blank();
                    }
                }
            }
            Wide::Narrow | Wide::SpacerHead => {}
        }
    }

    /// Settles `SIMPLE` and `PLAIN_TEXT` after a write: `kept` is the row's text style when a write that
    /// holds plain scalars only leaves it plain, `None` otherwise. `SIMPLE` is cleared by the caller.
    fn settle_plain(&mut self, kept: Option<StyleId>) {
        match kept {
            Some(text_style) => self.text_style = text_style,
            None => self.demote(),
        }
    }

    /// Writes the printable-ASCII run from `col`, clipped to the row end; returns how many cells it wrote.
    /// One store per cell; pair checks (only on a row that held a wide cell), the `SIMPLE` decision, the extent and the style hint run once.
    pub(super) fn put_printable(
        &mut self,
        col: u16,
        run: Printable<'_>,
        style: StyleId,
        attrs: CellAttrs,
    ) -> u16 {
        let room = usize::from(self.cols().saturating_sub(col));
        let bytes = run.as_bytes();
        let Ok(n) = u16::try_from(bytes.len().min(room)) else {
            return 0;
        };
        if n == 0 {
            return 0;
        }
        let end = col.saturating_add(n);
        // `HAS_WIDE` is a superset hint: a row that never held a wide cell has no pair to break.
        if self.flags.has_wide() {
            self.break_pair_at(col);
            self.break_pair_at(end.saturating_sub(1));
        }
        let kept = keeps_simple(
            self.flags.plain_text(),
            self.extent,
            self.text_style,
            col,
            style,
            attrs,
        );
        let flags = CellFlags::new(Wide::Narrow, attrs.semantic, attrs.protected);
        if let Some(span) = self.cells.get_mut(usize::from(col)..usize::from(end)) {
            for (cell, &byte) in span.iter_mut().zip(bytes) {
                *cell = Cell::new(Content::scalar(char::from(byte)), style, flags);
            }
        }
        self.settle_plain(kept);
        self.grow_extent(end);
        self.note_style(style);
        n
    }

    /// Writes the leading scalars of `text` from `col` as one segment (no cell past column `last`), asking `width(scalar, rest_after_it)` for
    /// each one's cell count (1: one store; 2: head and spacer tail). The run ends at the first scalar the callback
    /// refuses (`None`, or a width other than 1 or 2) or that does not fit the row; what was written stays
    /// written. The left pair check runs just before the first store (a run that writes nothing changes
    /// nothing), the right one once after the last; the row loses `SIMPLE`, and the extent and the style hint are
    /// updated once.
    // Inlined: the width callback owns the caller's per-run state, which must stay in registers across the
    // per-scalar loop; a call through a closure reference would reload it for every scalar.
    #[inline(always)]
    pub(super) fn put_mixed_run<F: FnMut(char, &str) -> Option<u8>>(
        &mut self,
        col: u16,
        last: u16,
        text: &str,
        style: StyleId,
        attrs: CellAttrs,
        mut width: F,
    ) -> MixedRun {
        let room = self.cols().min(last.saturating_add(1)).saturating_sub(col);
        let narrow = CellFlags::new(Wide::Narrow, attrs.semantic, attrs.protected);
        let head = CellFlags::new(Wide::Wide, attrs.semantic, attrs.protected);
        let tail = CellFlags::new(Wide::SpacerTail, attrs.semantic, attrs.protected);
        let had_wide = self.flags.has_wide();
        let (mut run, mut kept, mut any_wide) = (MixedRun::default(), None, false);
        let mut at = usize::from(col);
        let mut scalars = text.chars();
        while let Some(ch) = scalars.next() {
            let after = scalars.as_str();
            let Some(w @ (1 | 2)) = width(ch, after) else {
                break;
            };
            let cells = run.cells.saturating_add(u16::from(w));
            if cells > room {
                break;
            }
            if run.scalars == 0 {
                // `HAS_WIDE` is a superset hint: a row that never held a wide cell has no pair to break.
                if had_wide {
                    self.break_pair_at(col);
                }
                kept = keeps_simple(
                    self.flags.plain_text(),
                    self.extent,
                    self.text_style,
                    col,
                    style,
                    attrs,
                );
            }
            let content = Content::scalar(ch);
            if w == 2 {
                any_wide = true;
                if let Some([first, second]) = self.cells.get_mut(at..at.saturating_add(2)) {
                    *first = Cell::new(content, style, head);
                    *second = Cell::new(Content::EMPTY, style, tail);
                }
            } else if let Some(cell) = self.cells.get_mut(at) {
                *cell = Cell::new(content, style, narrow);
            }
            at = at.saturating_add(usize::from(w));
            run.cells = cells;
            // At most one scalar per cell, so the count cannot pass `room`.
            run.scalars = run.scalars.wrapping_add(1);
            run.bytes = text.len().saturating_sub(after.len());
        }
        if run.scalars == 0 {
            return run;
        }
        let end = col.saturating_add(run.cells);
        // The cell after the run lost its head if the run overwrote it.
        if had_wide && self.cell(end).wide() == Wide::SpacerTail {
            self.set(end, Cell::EMPTY);
            self.note_blank();
        }
        self.clear_simple();
        self.settle_plain(kept);
        if any_wide {
            self.note_wide();
        }
        self.grow_extent(end);
        self.note_style(style);
        run
    }

    /// Writes the leading [`narrow_lone`] scalars of `text` from `col`, one cell each, no cell past column
    /// `last`. The caller ([`Grid::put_narrow_run`]) has checked that at least one scalar fits. Pair checks and
    /// row hints as in [`RowMut::put_mixed_run`], except that a segment of ASCII alone keeps `SIMPLE`.
    pub(super) fn put_narrow_run(
        &mut self,
        col: u16,
        last: u16,
        text: &str,
        style: StyleId,
        attrs: CellAttrs,
    ) -> NarrowRun {
        let mut run = NarrowRun::default();
        let mut rest = text.as_bytes();
        let stop = self.cols().min(last.saturating_add(1));
        let had_wide = self.flags.has_wide();
        if had_wide {
            self.break_pair_at(col);
        }
        let kept = keeps_simple(
            self.flags.plain_text(),
            self.extent,
            self.text_style,
            col,
            style,
            attrs,
        );
        let flags = CellFlags::new(Wide::Narrow, attrs.semantic, attrs.protected);
        let mut ascii = true;
        if let Some(span) = self.cells.get_mut(usize::from(col)..usize::from(stop)) {
            for cell in span {
                let Some((ch, len)) = narrow_lone(rest) else {
                    break;
                };
                *cell = Cell::new(Content::scalar(ch), style, flags);
                rest = rest.get(len..).unwrap_or_default();
                ascii &= ch.is_ascii();
                if run.high.is_none() && ch > '\u{FF}' {
                    run.high = Some(ch);
                }
                run.last = ch;
                // At most one scalar per cell, so the count cannot pass the row.
                run.cells = run.cells.wrapping_add(1);
            }
        }
        run.bytes = text.len().saturating_sub(rest.len());
        let end = col.saturating_add(run.cells);
        // The cell after the run lost its head if the run overwrote it.
        if had_wide && self.cell(end).wide() == Wide::SpacerTail {
            self.set(end, Cell::EMPTY);
            self.note_blank();
        }
        if !ascii {
            self.clear_simple();
        }
        self.settle_plain(kept);
        self.grow_extent(end);
        self.note_style(style);
        run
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
        let kept = if content.cluster_index().is_some() {
            None
        } else {
            keeps_simple(
                self.flags.plain_text(),
                self.extent,
                self.text_style,
                col,
                style,
                attrs,
            )
        };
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
        self.settle_plain(kept);
        if wide {
            self.note_wide();
        }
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
        self.demote();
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
        self.note_wide();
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
            self.note_blank();
        }
        self.clear_simple();
    }

    /// Marks the last cell a spacer head, carrying the writer's `style` and `attrs` as a printed cell
    /// would (libghostty writes the head with the pen), and sets `wrap`.
    pub(super) fn spacer_head(&mut self, style: StyleId, attrs: CellAttrs) {
        let cols = self.cols();
        let last = cols.saturating_sub(1);
        self.break_pair_at(last);
        // A head in the row's text style is plain only in the default style: clearing `wrap` blanks it, and a
        // blank inside styled text would break the one-style rule.
        let kept = keeps_simple(
            self.flags.plain_text(),
            self.extent,
            self.text_style,
            last,
            style,
            attrs,
        )
        .filter(|text_style| *text_style == StyleId::DEFAULT);
        let head = CellFlags::new(Wide::SpacerHead, attrs.semantic, attrs.protected);
        self.set(last, Cell::new(Content::EMPTY, style, head));
        self.grow_extent(cols);
        self.note_style(style);
        self.clear_simple();
        self.settle_plain(kept);
        self.update_flags(|f| f.with_wrap(true).with_has_spacer_head(true));
    }
}

impl Grid {
    /// Writes narrow printable ASCII (`0x20..=0x7E`) from `col` until the row end; returns the cells written.
    /// The caller has already scanned `run`, so nothing is rescanned. The only writer that keeps `SIMPLE`.
    pub fn put_printable(
        &mut self,
        row: u16,
        col: u16,
        run: Printable<'_>,
        style: StyleId,
        attrs: CellAttrs,
    ) -> u16 {
        // An empty run must not stamp the row (`row_mut` does).
        if col >= self.size.cols || run.is_empty() {
            return 0;
        }
        match self.row_mut(row) {
            Some(mut r) => r.put_printable(col, run, style, attrs),
            None => 0,
        }
    }

    /// [`RowMut::put_mixed_run`] on `row`: the leading scalars of `text` that `width` accepts, from `col`
    /// up to column `last` (a right margin) at most.
    /// Clears `SIMPLE`.
    // Inlined with the row writer it wraps, for the same reason.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)] // mirrors the row writer it forwards to, one argument for each input
    pub fn put_mixed_run<F: FnMut(char, &str) -> Option<u8>>(
        &mut self,
        row: u16,
        col: u16,
        last: u16,
        text: &str,
        style: StyleId,
        attrs: CellAttrs,
        width: F,
    ) -> MixedRun {
        // An empty run must not stamp the row (`row_mut` does).
        if col >= self.size.cols || text.is_empty() {
            return MixedRun::default();
        }
        match self.row_mut(row) {
            Some(mut r) => r.put_mixed_run(col, last, text, style, attrs, width),
            None => MixedRun::default(),
        }
    }

    /// [`RowMut::put_narrow_run`] on `row`. A run that writes nothing changes nothing.
    pub fn put_narrow_run(
        &mut self,
        row: u16,
        col: u16,
        last: u16,
        text: &str,
        style: StyleId,
        attrs: CellAttrs,
    ) -> NarrowRun {
        // A run that writes nothing must change nothing, and `row_mut` stamps the row.
        if col >= self.size.cols.min(last.saturating_add(1))
            || narrow_lone(text.as_bytes()).is_none()
        {
            return NarrowRun::default();
        }
        match self.row_mut(row) {
            Some(mut r) => r.put_narrow_run(col, last, text, style, attrs),
            None => NarrowRun::default(),
        }
    }

    /// [`Grid::put_printable`] for arbitrary bytes: writes the leading printable-ASCII run, stopping at the
    /// first other byte, the row end or the end of `bytes`.
    #[inline]
    pub fn put_ascii(
        &mut self,
        row: u16,
        col: u16,
        bytes: &[u8],
        style: StyleId,
        attrs: CellAttrs,
    ) -> u16 {
        let room = usize::from(self.size.cols.saturating_sub(col));
        let clipped = bytes.get(..room.min(bytes.len())).unwrap_or_default();
        self.put_printable(row, col, Printable::prefix_of(clipped), style, attrs)
    }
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
        let parent = match (cell.scalar(), cell.cluster_index()) {
            (Some(ch), _) => ParentKey::Scalar(ch),
            (None, Some(index)) => ParentKey::Cluster(index),
            (None, None) => return ExtendResult::NoCell,
        };
        // A dead cluster has no text to extend: `NoCell`, not a refusal.
        if matches!(parent, ParentKey::Cluster(index) if tables.cluster(index).is_empty()) {
            return ExtendResult::NoCell;
        }
        let child = tables.extend_cluster(parent, mark);
        let Some(content) = child.and_then(Content::cluster) else {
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
    /// width); the engine's hint bits are not changed. A change of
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
            if current.wrap() && !merged.wrap() {
                r.blank_head();
            }
            r.set_flags(merged);
        }
    }
}
