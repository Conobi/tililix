//! `cargo xtask diacritics [--check]`: generate the Kitty row/column diacritics table.

use std::io::Write;

/// Usage line for `help`.
pub const USAGE: &str = "diacritics [--check]";
/// Summary line for `help`.
pub const SUMMARY: &str = "generate the Kitty diacritics table (--check: compare, write nothing)";

/// Not written yet.
pub fn run(_args: &[String], err: &mut dyn Write) -> u8 {
    crate::cli::not_implemented("diacritics", err)
}
