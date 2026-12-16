use std::fs;

use xtask::cache::cache_dir;
use xtask::diacritics::{
    parse, parse_rendered, ranges, render, DIACRITICS_FILE, ENTRIES, RANGES, ROWCOLUMN_DIACRITICS,
};
use xtask::fetch::sha256_hex;
use xtask::gen_unicode::repo_root;

fn pinned() -> Vec<u32> {
    let dir = cache_dir().expect("no cache directory: set TILILIX_XTASK_CACHE or HOME");
    let path = dir.join(ROWCOLUMN_DIACRITICS.name);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; run `cargo xtask diacritics` to fill the cache",
            path.display()
        )
    });
    assert_eq!(
        sha256_hex(text.as_bytes()),
        ROWCOLUMN_DIACRITICS.sha256,
        "the cached file is not the pinned revision"
    );
    parse(&text).expect("the pinned file parses")
}

#[test]
fn the_pinned_file_has_the_known_counts() {
    let cps = pinned();
    assert_eq!(cps.len(), ENTRIES);
    assert_eq!(ranges(&cps).len(), RANGES);
    assert_eq!(cps.first(), Some(&0x305));
    assert_eq!(cps.last(), Some(&0x1D244));
}

#[test]
fn the_checked_in_table_is_what_the_generator_writes() {
    let want = render(&ranges(&pinned()), ROWCOLUMN_DIACRITICS.sha256);
    let path = repo_root().join(DIACRITICS_FILE);
    let have = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(have, want, "stale table: run `cargo xtask diacritics`");
}

#[test]
fn a_changed_table_is_detected_and_the_rendering_reads_back() {
    let rendered = render(&ranges(&pinned()), ROWCOLUMN_DIACRITICS.sha256);
    assert_eq!(
        parse_rendered(&rendered).expect("read back"),
        ranges(&pinned())
    );
    let edited = rendered.replacen("(0x0305,", "(0x0306,", 1);
    assert_ne!(edited, rendered);
    assert_ne!(
        parse_rendered(&edited).expect("still parses"),
        ranges(&pinned())
    );
}

#[test]
fn parse_rejects_an_unsorted_or_duplicate_list() {
    assert!(parse("0305;A\n0305;B\n").is_err());
    assert!(parse("0306;A\n0305;B\n").is_err());
    assert!(parse("zz;A\n").is_err());
    assert_eq!(
        parse("# note\n\n0305;A\n030D;B\n").expect("ok"),
        vec![0x305, 0x30D]
    );
}

#[test]
fn ranges_merge_neighbours_and_number_entries_in_order() {
    assert_eq!(
        ranges(&[0x305, 0x306, 0x307, 0x30D, 0x1D242, 0x1D243]),
        vec![(0x305, 0x307, 0), (0x30D, 0x30D, 3), (0x1D242, 0x1D243, 4)]
    );
}
