//! Search highlights as functions of a frame: matches, as positions, become cell runs.

mod cells;

pub use cells::{locate_joined_byte, row_byte_columns, SearchCells, SearchRun};
