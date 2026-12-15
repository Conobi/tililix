//! `cargo xtask refresh-emoji-vs`: rebuild the emoji variation sequence list from the pinned file.

use std::io::Write;

/// Usage line for `help`.
pub const USAGE: &str = "refresh-emoji-vs";
/// Summary line for `help`.
pub const SUMMARY: &str = "rebuild the emoji variation sequence list from the pinned Unicode file";

/// Not written yet.
pub fn run(_args: &[String], err: &mut dyn Write) -> u8 {
    crate::cli::not_implemented("refresh-emoji-vs", err)
}
