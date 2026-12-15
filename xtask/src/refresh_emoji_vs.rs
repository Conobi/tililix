//! `cargo xtask refresh-emoji-vs`: rebuild the emoji variation sequence list from the pinned file.

use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::Path;

use crate::cache::cache_dir;
use crate::emoji_vs::{parse_sequences, render};
use crate::fetch::{curl, fetch_verified, Downloader};
use crate::gen_unicode::{repo_root, EMOJI_VS_FILE};
use crate::icu::UNICODE_VERSION;
use crate::pins::{EMOJI_VARIATION_SEQUENCES, EMOJI_VS_CODE_POINTS, EMOJI_VS_RANGES};

/// Usage line for `help`.
pub const USAGE: &str = "refresh-emoji-vs";
/// Summary line for `help`.
pub const SUMMARY: &str = "rebuild the emoji variation sequence list from the pinned Unicode file";

/// Fetches the pinned file into the cache and rewrites the engine's list under `root`;
/// returns the number of ranges. The counts of the pinned revision are a second check.
pub fn refresh(root: &Path, download: &Downloader<'_>) -> Result<usize, Box<dyn Error>> {
    let pin = &EMOJI_VARIATION_SEQUENCES;
    let path = fetch_verified(pin, &cache_dir()?, download)?;
    let ranges = parse_sequences(&fs::read_to_string(path)?)?;
    let points: u32 = ranges.iter().map(|&(first, last)| last - first + 1).sum();
    if ranges.len() != EMOJI_VS_RANGES || points as usize != EMOJI_VS_CODE_POINTS {
        return Err(format!(
            "the pinned file gave {} ranges and {points} code points, expected {EMOJI_VS_RANGES} and {EMOJI_VS_CODE_POINTS}",
            ranges.len()
        )
        .into());
    }
    fs::write(
        root.join(EMOJI_VS_FILE),
        render(&ranges, UNICODE_VERSION, pin.sha256),
    )?;
    Ok(ranges.len())
}

/// Rewrites `unicode/emoji_vs.rs` from the pinned Unicode file.
pub fn run(args: &[String], err: &mut dyn Write) -> u8 {
    if !args.is_empty() {
        let _ = writeln!(err, "usage: cargo xtask {USAGE}");
        return 2;
    }
    match refresh(&repo_root(), &curl) {
        Ok(count) => {
            let _ = writeln!(
                err,
                "xtask refresh-emoji-vs: wrote {EMOJI_VS_FILE} ({count} ranges)"
            );
            0
        }
        Err(e) => {
            let _ = writeln!(err, "xtask refresh-emoji-vs: {e}");
            1
        }
    }
}
