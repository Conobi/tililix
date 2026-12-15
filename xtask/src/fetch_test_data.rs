//! `cargo xtask fetch-test-data`: download pinned test data into the cache outside the repository.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::cache::cache_dir;
use crate::fetch::{curl, fetch_verified, Downloader, FetchError};
use crate::pins::{EMOJI_VARIATION_SEQUENCES, GRAPHEME_BREAK_TEST};

/// Usage line for `help`.
pub const USAGE: &str = "fetch-test-data";
/// Summary line for `help`.
pub const SUMMARY: &str = "fetch the pinned Unicode test files into the cache directory";

/// Provides every pinned file in `dir`; returns their paths in pin order. The first failure
/// stops the command.
pub fn fetch_all(dir: &Path, download: &Downloader<'_>) -> Result<Vec<PathBuf>, FetchError> {
    [&EMOJI_VARIATION_SEQUENCES, &GRAPHEME_BREAK_TEST]
        .into_iter()
        .map(|pin| fetch_verified(pin, dir, download))
        .collect()
}

/// Fetches the pinned files into the cache directory.
pub fn run(args: &[String], err: &mut dyn Write) -> u8 {
    if !args.is_empty() {
        let _ = writeln!(err, "usage: cargo xtask {USAGE}");
        return 2;
    }
    let dir = match cache_dir() {
        Ok(dir) => dir,
        Err(e) => {
            let _ = writeln!(err, "xtask fetch-test-data: {e}");
            return 1;
        }
    };
    match fetch_all(&dir, &curl) {
        Ok(paths) => {
            for path in paths {
                let _ = writeln!(err, "xtask fetch-test-data: {}", path.display());
            }
            0
        }
        Err(e) => {
            let _ = writeln!(err, "xtask fetch-test-data: {e}");
            1
        }
    }
}
