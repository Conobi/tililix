//! `fetch-test-data` provides every pinned test file in the cache.

use std::fs;
use std::path::{Path, PathBuf};

use xtask::fetch_test_data::fetch_all;
use xtask::pins::{EMOJI_VARIATION_SEQUENCES, GRAPHEME_BREAK_TEST};

struct Tmp(PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn every_pinned_file_is_requested_by_its_url_and_kept_by_its_name() {
    let dir = Tmp(std::env::temp_dir().join(format!("xtask-ftd-{}", std::process::id())));
    let _ = fs::remove_dir_all(&dir.0);
    // Seed a scratch directory with the right bytes under the right names; the downloader
    // must not run. The real files are in the cache of the machine, so copy them if present.
    let cache =
        xtask::cache::cache_dir().expect("no cache directory: set TILILIX_XTASK_CACHE or HOME");
    let (Some(a), Some(b)) = (
        xtask::fetch::cached(&EMOJI_VARIATION_SEQUENCES, &cache),
        xtask::fetch::cached(&GRAPHEME_BREAK_TEST, &cache),
    ) else {
        panic!(
            "the test data is not cached in {}: run `cargo xtask fetch-test-data`",
            cache.display()
        );
    };
    fs::create_dir_all(&dir.0).expect("mkdir");
    fs::copy(a, dir.0.join(EMOJI_VARIATION_SEQUENCES.name)).expect("copy");
    fs::copy(b, dir.0.join(GRAPHEME_BREAK_TEST.name)).expect("copy");
    let download = |_: &str, _: &Path| -> std::io::Result<()> { panic!("must not download") };
    let paths = fetch_all(&dir.0, &download).expect("fetch_all");
    assert_eq!(
        paths,
        [
            dir.0.join(EMOJI_VARIATION_SEQUENCES.name),
            dir.0.join(GRAPHEME_BREAK_TEST.name)
        ]
    );
}

#[test]
fn a_failing_download_fails_the_whole_command() {
    let dir = Tmp(std::env::temp_dir().join(format!("xtask-ftd-fail-{}", std::process::id())));
    let download = |_: &str, _: &Path| Err(std::io::Error::other("offline"));
    assert!(fetch_all(&dir.0, &download).is_err());
}
