//! Rows that scrolled off the top, waiting for the freeze step that turns them into history.

use std::collections::VecDeque;

use crate::storage::grid::{mark_row, Row};
use crate::storage::tables::Marks;

/// FIFO of full-width rows, oldest first, with their byte count. Its rows are mark roots.
#[derive(Default)]
pub(crate) struct PendingRing {
    rows: VecDeque<Row>,
    bytes: u64,
}

impl PendingRing {
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Bytes of cells held.
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn get(&self, index: usize) -> Option<&Row> {
        self.rows.get(index)
    }

    #[allow(dead_code)] // read by the freeze plans
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter()
    }

    pub(crate) fn push(&mut self, row: Row) {
        self.bytes = self.bytes.saturating_add(row_bytes(&row));
        self.rows.push_back(row);
    }

    pub(crate) fn pop_oldest(&mut self) -> Option<Row> {
        let row = self.rows.pop_front()?;
        self.bytes = self.bytes.saturating_sub(row_bytes(&row));
        Some(row)
    }

    pub(crate) fn mark_roots(&self, marks: &mut Marks) {
        for row in &self.rows {
            mark_row(row, marks);
        }
    }
}

/// Bytes of one row's cells.
pub(crate) fn row_bytes(row: &Row) -> u64 {
    u64::from(row.cols()).saturating_mul(8)
}
