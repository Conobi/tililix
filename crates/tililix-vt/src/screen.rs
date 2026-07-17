//! Terminal screen buffer representation.
//!
//! Manages the grid of cells that makes up the visible terminal display,
//! including dirty-tracking via generation counters for efficient rendering.
//! The cell grid is populated from the libghostty-vt render state.

use crate::cell::{Cell, CellAttributes};

/// The visible screen buffer.
///
/// Maintains a 2D grid of cells with per-row dirty tracking via
/// generation counters. The grid is populated by [`Terminal::screen()`]
/// from the libghostty-vt render state.
pub struct Screen {
    /// 2D grid of cells (rows x cols).
    cells: Vec<Vec<Cell>>,
    /// Number of rows.
    rows: usize,
    /// Number of columns.
    cols: usize,
    /// Generation counter per row (for dirty tracking).
    row_generations: Vec<u64>,
    /// Global generation counter.
    generation: u64,
    /// Per-row soft-wrap flag.
    row_wraps: Vec<bool>,
}

impl Screen {
    /// Create a new screen with the given dimensions, filled with blank cells.
    pub fn new(rows: usize, cols: usize) -> Self {
        let cells = (0..rows)
            .map(|_| (0..cols).map(|_| Cell::default()).collect())
            .collect();
        Self {
            cells,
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
        &self.cells[row][col]
    }

    /// Get a full row as a slice.
    ///
    /// # Panics
    ///
    /// Panics if `row` is out of bounds.
    pub fn row(&self, row: usize) -> &[Cell] {
        &self.cells[row]
    }

    /// Number of rows.
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Number of columns.
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// Resize the screen. New cells are filled with blanks; excess is truncated.
    pub fn resize(&mut self, rows: usize, cols: usize) {
        for row in &mut self.cells {
            row.resize_with(cols, Cell::default);
        }
        self.cells
            .resize_with(rows, || (0..cols).map(|_| Cell::default()).collect());
        self.row_generations.resize(rows, 0);
        self.row_wraps.resize(rows, false);
        self.rows = rows;
        self.cols = cols;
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

    /// Update a cell in-place, reusing existing heap allocations.
    ///
    /// Only bumps the row generation if the cell actually changed.
    #[inline]
    pub(crate) fn update_cell_in_place(
        &mut self,
        row: usize,
        col: usize,
        grapheme: &str,
        attrs: CellAttributes,
    ) -> bool {
        let changed = self.cells[row][col].update_in_place(grapheme, attrs);
        if changed {
            self.generation += 1;
            self.row_generations[row] = self.generation;
        }
        changed
    }

    /// Ensure the grid has exactly `rows` x `cols` dimensions,
    /// reusing existing allocations where possible.
    pub(crate) fn ensure_capacity(&mut self, rows: usize, cols: usize) {
        for row in &mut self.cells {
            if row.len() < cols {
                row.reserve(cols - row.len());
                while row.len() < cols {
                    row.push(Cell::default());
                }
            } else if row.len() > cols {
                row.truncate(cols);
            }
        }
        if self.cells.len() < rows {
            self.cells.reserve(rows - self.cells.len());
            while self.cells.len() < rows {
                let mut new_row = Vec::with_capacity(cols);
                new_row.resize_with(cols, Cell::default);
                self.cells.push(new_row);
            }
        } else if self.cells.len() > rows {
            self.cells.truncate(rows);
        }
        self.row_generations.resize(rows, 0);
        self.row_wraps.resize(rows, false);
        self.rows = rows;
        self.cols = cols;
    }
}
