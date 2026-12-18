//! A live row, and the guard that is the only way to change one.
//!
//! `Row`'s fields are visible to the `grid` module tree only. Every mutation goes through
//! [`RowMut`], whose constructor stamps the row, so a writer cannot forget the stamp, and whose
//! flag funnel is the one place `live_epoch` learns of a chain change.

use std::ops::{Deref, DerefMut};

use super::flags::RowFlags;
use crate::storage::cell::Cell;
use crate::storage::cell::Wide;
use crate::storage::ids::RowUid;
use crate::storage::style::StyleId;

/// Cells a wrapped row adds to its unwrapped line: its columns minus a spacer head.
pub(crate) fn unwrapped_len(cells: &[Cell]) -> u32 {
    let head = cells
        .last()
        .is_some_and(|cell| cell.wide() == Wide::SpacerHead);
    u32::try_from(cells.len())
        .unwrap_or(u32::MAX)
        .saturating_sub(u32::from(head))
}

/// A read-only view of one row: its cells, its flags and the `extent` hint (cells from `extent`
/// on are known blank). Plain borrows, so a row stored any other way can build one.
#[derive(Clone, Copy)]
pub(crate) struct RowView<'a> {
    pub(crate) cells: &'a [Cell],
    pub(crate) flags: RowFlags,
    pub(crate) extent: u16,
}

/// One live row object. Scrolling moves these between screen rows by slot, never cell by cell.
#[derive(Debug)]
pub(crate) struct Row {
    pub(super) cells: Box<[Cell]>,
    pub(super) flags: RowFlags,
    pub(super) extent: u16,
    pub(super) text_style: StyleId,
    pub(super) uid: RowUid,
    pub(super) changed_at: u64,
}

/// A blank row is `SIMPLE` and `PLAIN_TEXT` and holds no wide cell or spacer head.
const BLANK_FLAGS: RowFlags = RowFlags::EMPTY.with_simple(true).with_plain_text(true);

impl Row {
    /// A blank `SIMPLE` row of `cols` cells.
    pub(super) fn blank(cols: u16, uid: RowUid, stamp: u64) -> Row {
        Row {
            cells: vec![Cell::EMPTY; usize::from(cols)].into_boxed_slice(),
            flags: BLANK_FLAGS,
            extent: 0,
            text_style: StyleId::DEFAULT,
            uid,
            changed_at: stamp,
        }
    }

    /// The row as a read-only view.
    pub(crate) fn view(&self) -> RowView<'_> {
        RowView {
            cells: &self.cells,
            flags: self.flags.host_view(),
            extent: self.extent,
        }
    }

    /// The cells, `cols` of them.
    pub(crate) fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// The flags.
    pub(crate) fn flags(&self) -> RowFlags {
        self.flags
    }

    /// One past the rightmost cell written since the row was blank (conservative).
    pub(crate) fn extent(&self) -> u16 {
        self.extent
    }

    /// The one style of a `SIMPLE` or `PLAIN_TEXT` row.
    pub(crate) fn text_style(&self) -> StyleId {
        self.text_style
    }

    /// The row's identity.
    pub(crate) fn uid(&self) -> RowUid {
        self.uid
    }

    /// The write clock value of the last change.
    pub(crate) fn changed_at(&self) -> u64 {
        self.changed_at
    }

    /// Columns.
    pub(crate) fn cols(&self) -> u16 {
        u16::try_from(self.cells.len()).unwrap_or(u16::MAX)
    }

    /// Cells this row adds to its unwrapped line when it wraps.
    pub(crate) fn unwrapped_cells(&self) -> u32 {
        unwrapped_len(&self.cells)
    }

    /// The cell at `col`; the empty cell outside the row.
    pub(super) fn cell(&self, col: u16) -> Cell {
        self.cells
            .get(usize::from(col))
            .copied()
            .unwrap_or(Cell::EMPTY)
    }

    /// Back to a blank `SIMPLE` row, identity untouched (the pool clears rows this way).
    pub(super) fn clear(&mut self) {
        self.cells.fill(Cell::EMPTY);
        self.flags = BLANK_FLAGS;
        self.extent = 0;
        self.text_style = StyleId::DEFAULT;
    }

    /// A pooled row takes a new identity.
    pub(super) fn renew(&mut self, uid: RowUid, stamp: u64) {
        self.uid = uid;
        self.changed_at = stamp;
    }
}

/// The stamping, flag-funnelling handle on a live row.
pub(super) struct RowMut<'a> {
    row: &'a mut Row,
    live_epoch: &'a mut u64,
}

impl<'a> RowMut<'a> {
    /// Stamps the row with `stamp`: holding a `RowMut` means the row changed.
    pub(super) fn new(row: &'a mut Row, live_epoch: &'a mut u64, stamp: u64) -> RowMut<'a> {
        row.changed_at = stamp;
        RowMut { row, live_epoch }
    }

    /// Replaces the flags; a change of `wrap` or `wrap_continuation` bumps `live_epoch`.
    pub(super) fn set_flags(&mut self, new: RowFlags) {
        let old = self.row.flags;
        if old.wrap() != new.wrap() || old.wrap_continuation() != new.wrap_continuation() {
            *self.live_epoch = self.live_epoch.saturating_add(1);
        }
        self.row.flags = new;
    }

    pub(super) fn update_flags(&mut self, edit: impl FnOnce(RowFlags) -> RowFlags) {
        let new = edit(self.row.flags);
        self.set_flags(new);
    }

    /// Writes one cell; ignored outside the row.
    pub(super) fn set(&mut self, col: u16, cell: Cell) {
        if let Some(slot) = self.row.cells.get_mut(usize::from(col)) {
            *slot = cell;
        }
    }

    /// Raises `extent` to at least `end`.
    pub(super) fn grow_extent(&mut self, end: u16) {
        self.row.extent = self.row.extent.max(end);
    }

    /// Records that a cell now has `style` (the `STYLED` hint).
    pub(super) fn note_style(&mut self, style: StyleId) {
        if style != StyleId::DEFAULT {
            self.update_flags(|f| f.with_styled(true));
        }
    }

    /// Records that a cell now holds a cluster (the `GRAPHEME` hint).
    pub(super) fn note_cluster(&mut self) {
        self.update_flags(|f| f.with_grapheme(true));
    }

    /// Any writer other than `put_ascii` calls this.
    pub(super) fn clear_simple(&mut self) {
        if self.row.flags.simple() {
            self.update_flags(|f| f.with_simple(false));
        }
    }

    /// The row is no longer `SIMPLE` nor `PLAIN_TEXT`: a writer that cannot vouch for plain text calls this.
    /// Neither bit is a chain flag, so the flags are stored directly (no `live_epoch` check).
    // Two flag stores called from every writer's tail: inlined so the hot print loops pay no call.
    #[inline]
    pub(super) fn demote(&mut self) {
        self.row.flags = self.row.flags.with_simple(false).with_plain_text(false);
    }

    /// A blank cell was written inside the extent: a row whose text has a style cannot call it plain.
    // One compare and a flag store on the per-cell blank path: inlined for the same reason as `demote`.
    #[inline]
    pub(super) fn note_blank(&mut self) {
        if self.row.text_style != StyleId::DEFAULT {
            self.demote();
        }
    }

    /// Records that a wide or tail cell now sits on the row (the `HAS_WIDE` hint).
    pub(super) fn note_wide(&mut self) {
        if !self.row.flags.has_wide() {
            self.update_flags(|f| f.with_has_wide(true));
        }
    }

    /// The whole row blank in the default style: a blank `SIMPLE` row, flags reset.
    pub(super) fn reset_blank(&mut self) {
        self.row.cells.fill(Cell::EMPTY);
        self.row.extent = 0;
        self.row.text_style = StyleId::DEFAULT;
        self.set_flags(BLANK_FLAGS);
    }

    /// The whole row blank in `style`: background-filled, `extent = cols`, flags reset.
    pub(super) fn reset_filled(&mut self, style: StyleId) {
        let blank = Cell::new(
            crate::storage::cell::Content::EMPTY,
            style,
            crate::storage::cell::CellFlags::NONE,
        );
        self.row.cells.fill(blank);
        self.row.extent = self.row.cols();
        self.row.text_style = StyleId::DEFAULT;
        self.set_flags(RowFlags::EMPTY.with_styled(style != StyleId::DEFAULT));
    }
}

impl Deref for RowMut<'_> {
    type Target = Row;

    fn deref(&self) -> &Row {
        self.row
    }
}

impl DerefMut for RowMut<'_> {
    fn deref_mut(&mut self) -> &mut Row {
        self.row
    }
}
