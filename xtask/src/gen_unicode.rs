//! `cargo xtask gen-unicode [--check]`: regenerate the engine's Unicode tables.

use std::io::Write;

/// Usage line for `help`.
pub const USAGE: &str = "gen-unicode [--check]";
/// Summary line for `help`.
pub const SUMMARY: &str =
    "regenerate the engine's Unicode tables (--check: compare, write nothing)";

/// Not written yet.
pub fn run(_args: &[String], err: &mut dyn Write) -> u8 {
    crate::cli::not_implemented("gen-unicode", err)
}
