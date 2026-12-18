//! The live grid: rows of 8-byte cells behind a slot table, and the writers behaviour calls.

mod check;
mod effect;
mod erase;
mod flags;
mod geometry;
#[cfg(test)]
mod hints_tests;
mod order;
mod rebuild;
mod row;
mod shift;
mod simple;
mod stats;
mod types;
mod write;

pub use check::GridFault;
pub use effect::{Flag, FlagEffect, HeadFill, Op, Stale};
pub use flags::{RowFlags, RowPrompt};
pub use geometry::{Region, Size, SizeError, MAX_GRID_CELLS};
pub use stats::Stats;
pub use types::{
    CellAttrs, ExtendResult, Fill, FillKind, LiveRow, MixedRun, NarrowRun, NoRoom, PutOutcome,
    Width,
};

use crate::storage::cell::Cell;
use crate::storage::ids::{Gen, RowUid};
use crate::storage::stamp::Clock;
use crate::storage::tables::{Marks, Tables};
use order::Order;
use row::RowMut;

pub(crate) use row::{unwrapped_len, Row, RowView};
pub(crate) use shift::Shift;

const SPARE_EXTRA_MIN: u64 = 2;
const SPARE_EXTRA_MAX: u64 = 128;
/// The pending ring's byte cap before a freeze tier exists (spec `FreezeTier::max_pending_bytes`).
pub(crate) const DEFAULT_PENDING_BYTES: u64 = 1 << 20;

/// Rows kept for reuse: the screen's rows plus a few batches, fewer when rows are very wide.
fn spare_capacity(size: Size, pending_bytes: u64) -> usize {
    let row_bytes = u64::from(size.cols).saturating_mul(8).max(8);
    let extra = pending_bytes
        .checked_div(row_bytes)
        .unwrap_or(0)
        .clamp(SPARE_EXTRA_MIN, SPARE_EXTRA_MAX);
    usize::from(size.rows).saturating_add(usize::try_from(extra).unwrap_or(0))
}

/// The live grid of one screen: `rows * cols` cells in fixed row slots, a screen-row to slot
/// permutation, a spare-row pool, a write clock and the counters. `Send`, not `Sync`.
pub struct Grid {
    size: Size,
    slots: Vec<Row>,
    order: Order,
    spare: Vec<Row>,
    spare_cap: usize,
    clock: Clock,
    live_epoch: u64,
    next_uid: u64,
    stats: Stats,
}

impl Grid {
    /// A blank grid; the size is raised to at least 1x1 and refused above [`MAX_GRID_CELLS`].
    pub fn new(size: Size) -> Result<Grid, SizeError> {
        let size = Size::checked(size.rows, size.cols)?;
        let mut grid = Grid {
            size,
            slots: Vec::with_capacity(usize::from(size.rows)),
            order: Order::identity(size.rows),
            spare: Vec::new(),
            spare_cap: spare_capacity(size, DEFAULT_PENDING_BYTES),
            clock: Clock::new(),
            live_epoch: 0,
            next_uid: 1,
            stats: Stats::default(),
        };
        for _ in 0..size.rows {
            let uid = grid.fresh_uid();
            let stamp = grid.clock.now();
            grid.slots.push(Row::blank(size.cols, uid, stamp));
        }
        Ok(grid)
    }

    /// Rows and columns.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Rows.
    pub fn rows(&self) -> u16 {
        self.size.rows
    }

    /// Columns.
    pub fn cols(&self) -> u16 {
        self.size.cols
    }

    /// Bumps whenever the numbering of live lines may have changed (spec 2.4).
    pub fn live_epoch(&self) -> u64 {
        self.live_epoch
    }

    /// The counters since the last reset.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Zeroes the counters.
    pub fn reset_stats(&mut self) {
        self.stats = Stats::default();
    }

    /// The cell at `(row, col)`; the empty cell outside the grid.
    pub fn cell(&self, row: u16, col: u16) -> Cell {
        self.row_at(row).map_or(Cell::EMPTY, |r| r.cell(col))
    }

    /// The row's cells; empty outside the grid.
    pub fn row_cells(&self, row: u16) -> &[Cell] {
        let empty: &[Cell] = &[];
        self.row_at(row).map_or(empty, Row::cells)
    }

    /// The row's flags as a reader sees them: engine-owned hints hidden; none outside the grid.
    pub fn row_flags(&self, row: u16) -> RowFlags {
        self.raw_row_flags(row).host_view()
    }

    /// The row's flags with the engine-owned hints, for the engine's own rules; never for a reader.
    pub(crate) fn raw_row_flags(&self, row: u16) -> RowFlags {
        self.row_at(row).map_or(RowFlags::EMPTY, Row::flags)
    }

    /// The raw flags, for tests that assert the hints.
    #[cfg(any(test, feature = "harness"))]
    #[doc(hidden)]
    pub fn hint_flags(&self, row: u16) -> RowFlags {
        self.raw_row_flags(row)
    }

    /// The style of a `PLAIN_TEXT` row's text: grid bookkeeping hidden from readers, for tests and trace digests.
    #[cfg(any(test, feature = "harness"))]
    #[doc(hidden)]
    pub fn hint_text_style(&self, row: u16) -> crate::storage::style::StyleId {
        self.row_at(row)
            .map_or(crate::storage::style::StyleId::DEFAULT, Row::text_style)
    }

    /// One past the rightmost cell written since the row was blank; every later cell is empty.
    pub fn row_extent(&self, row: u16) -> u16 {
        self.row_at(row).map_or(0, Row::extent)
    }

    /// A row with its stamp and identity, for readers.
    pub fn live_row(&self, row: u16) -> Option<LiveRow<'_>> {
        self.row_at(row).map(|r| LiveRow {
            cells: r.cells(),
            flags: r.flags(),
            changed_at: r.changed_at(),
            uid: r.uid(),
        })
    }

    /// The text of a cluster cell; empty for any other cell.
    pub fn cluster<'t>(tables: &'t Tables, cell: &Cell) -> &'t str {
        cell.cluster_index()
            .map_or("", |index| tables.cluster(index))
    }

    /// The slot holding screen row `row`.
    pub fn slot_of_row(&self, row: u16) -> Option<u16> {
        self.order.slot_of(row)
    }

    /// The screen row slot `slot` is at.
    pub fn row_of_slot(&self, slot: u16) -> Option<u16> {
        self.order.row_of(slot)
    }

    /// Bytes of cells in every row object this grid keeps, spares included.
    pub fn footprint_bytes(&self) -> u64 {
        let rows = self.slots.len().saturating_add(self.spare.len());
        u64::try_from(rows)
            .unwrap_or(u64::MAX)
            .saturating_mul(u64::from(self.size.cols))
            .saturating_mul(8)
    }

    /// Marks every style and cluster the rows reach: the roots of a sweep.
    pub fn mark_roots(&self, marks: &mut Marks) {
        for row in &self.slots {
            mark_row(row, marks);
        }
    }

    pub(crate) fn row_at(&self, row: u16) -> Option<&Row> {
        let slot = self.order.slot_of(row)?;
        self.slots.get(usize::from(slot))
    }

    /// The stamping handle on a screen row; counts the stamp.
    fn row_mut(&mut self, row: u16) -> Option<RowMut<'_>> {
        let slot = self.order.slot_of(row)?;
        let entry = self.slots.get_mut(usize::from(slot))?;
        self.stats.rows_stamped = self.stats.rows_stamped.saturating_add(1);
        Some(RowMut::new(entry, &mut self.live_epoch, self.clock.now()))
    }

    fn fresh_uid(&mut self) -> RowUid {
        let uid = RowUid::from_raw(self.next_uid);
        self.next_uid = self.next_uid.saturating_add(1);
        uid
    }

    pub(crate) fn begin_capture(&mut self) -> Gen {
        self.clock.capture()
    }

    pub(crate) fn bump_live_epoch(&mut self) {
        self.live_epoch = self.live_epoch.saturating_add(1);
    }

    pub(crate) fn stats_mut(&mut self) -> &mut Stats {
        &mut self.stats
    }

    /// Re-sizes the spare pool for a new pending-ring byte cap.
    pub(crate) fn tune_spare(&mut self, pending_bytes: u64) {
        self.spare_cap = spare_capacity(self.size, pending_bytes);
        self.spare.truncate(self.spare_cap);
    }
}

/// Marks what one row reaches. A `SIMPLE` row has one style and no cluster; a row with neither
/// hint is all default; any other row is scanned up to its extent (later cells are empty).
pub(crate) fn mark_row(row: &Row, marks: &mut Marks) {
    let flags = row.flags();
    if flags.simple() {
        marks.style(row.text_style());
        return;
    }
    if !flags.styled() && !flags.grapheme() {
        return;
    }
    for cell in row.cells().iter().take(usize::from(row.extent())) {
        marks.cell(cell);
    }
}
