//! Unicode placeholder runs.

pub mod diacritics;
mod run;

pub use run::{placeholder_cell, PlaceholderCell, PlaceholderRun, RunScanner, PLACEHOLDER};
