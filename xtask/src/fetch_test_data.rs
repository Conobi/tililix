//! `cargo xtask fetch-test-data`: download pinned test data into the cache outside the repository.

use std::io::Write;

/// Usage line for `help`.
pub const USAGE: &str = "fetch-test-data";
/// Summary line for `help`.
pub const SUMMARY: &str = "fetch the pinned Unicode test files into the cache directory";

/// Not written yet.
pub fn run(_args: &[String], err: &mut dyn Write) -> u8 {
    crate::cli::not_implemented("fetch-test-data", err)
}
