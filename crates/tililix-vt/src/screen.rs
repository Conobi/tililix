//! Terminal screen buffer representation.
//!
//! Manages the grid of cells that makes up the visible terminal display,
//! using a flat `Vec<Cell>` with stride-based indexing for cache locality.
//! Includes dirty-tracking via generation counters for efficient rendering.

use std::sync::Arc;

use crate::cell::{Cell, CellAttributes, CellFlags};

/// The visible screen buffer.
///
/// Maintains a flat cell grid with per-row dirty tracking via
/// generation counters. The grid is populated by [`Terminal::screen()`]
/// from the libghostty-vt render state.
pub struct Screen {
    cells: Vec<Cell>,
    stride: usize,
    rows: usize,
    cols: usize,
    row_generations: Vec<u64>,
    generation: u64,
    row_wraps: Vec<bool>,
}

impl Screen {
    /// Create a new screen with the given dimensions, filled with blank cells.
    pub fn new(rows: usize, cols: usize) -> Self {
        Self {
            cells: (0..rows * cols).map(|_| Cell::default()).collect(),
            stride: cols,
            rows,
            cols,
            row_generations: vec![0; rows],
            generation: 0,
            row_wraps: vec![false; rows],
        }
    }

    /// Get a cell at (row, col).
    ///
    /// # Panics
    ///
    /// Panics if `row` or `col` is out of bounds.
    pub fn cell(&self, row: usize, col: usize) -> &Cell {
        &self.cells[row * self.stride + col]
    }

    /// Get a full row as a slice.
    ///
    /// # Panics
    ///
    /// Panics if `row` is out of bounds.
    pub fn row(&self, row: usize) -> &[Cell] {
        &self.cells[row * self.stride..(row + 1) * self.stride]
    }

    /// Number of rows.
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Number of columns.
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// Resize the screen. Existing data is cleared -- `sync_screen()`
    /// repopulates from the C API after any resize.
    pub fn resize(&mut self, rows: usize, cols: usize) {
        self.cells.clear();
        self.cells.resize_with(rows * cols, Cell::default);
        self.stride = cols;
        self.rows = rows;
        self.cols = cols;
        self.row_generations.resize(rows, 0);
        self.row_wraps.resize(rows, false);
        self.generation += 1;
    }

    /// Check if a row has been modified since the given generation.
    pub fn row_dirty_since(&self, row: usize, since: u64) -> bool {
        self.row_generations[row] > since
    }

    /// Get the current generation counter.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Returns `true` if the given row is soft-wrapped.
    pub fn is_row_wrapped(&self, row: usize) -> bool {
        self.row_wraps.get(row).copied().unwrap_or(false)
    }

    /// Set the soft-wrap flag for a row.
    pub(crate) fn set_row_wrap(&mut self, row: usize, wrapped: bool) {
        if row < self.row_wraps.len() {
            self.row_wraps[row] = wrapped;
        }
    }

    /// Update a cell in-place using the new compact representation.
    ///
    /// Only bumps the row generation if the cell actually changed.
    #[inline]
    pub(crate) fn update_cell(
        &mut self,
        row: usize,
        col: usize,
        c: char,
        flags: CellFlags,
        attrs: CellAttributes,
        extra: Option<Arc<Vec<char>>>,
    ) -> bool {
        let idx = row * self.stride + col;
        let changed = self.cells[idx].update(c, flags, attrs, extra);
        if changed {
            self.generation += 1;
            self.row_generations[row] = self.generation;
        }
        changed
    }

    /// Ensure the grid has exactly `rows` x `cols` dimensions.
    pub(crate) fn ensure_capacity(&mut self, rows: usize, cols: usize) {
        if self.rows != rows || self.cols != cols {
            self.resize(rows, cols);
        }
    }
}
