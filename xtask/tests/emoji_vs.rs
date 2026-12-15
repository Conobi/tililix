//! The emoji variation sequence list: parsing the Unicode file, rendering and reading the
//! checked-in Rust list.

use std::fs;
use xtask::cache::cache_dir;
use xtask::emoji_vs::{parse_rendered, parse_sequences, render};
use xtask::fetch::sha256_hex;
use xtask::pins::{EMOJI_VARIATION_SEQUENCES, EMOJI_VS_CODE_POINTS, EMOJI_VS_RANGES};

const SAMPLE: &str = "\
# emoji-variation-sequences.txt
# Date: 2026-01-09, 12:44:43 GMT

0023 FE0E  ; text style;  # (1.1) NUMBER SIGN
0023 FE0F  ; emoji style; # (1.1) NUMBER SIGN
0024 FE0E  ; text style;  # made up, consecutive with 0023
231A FE0E  ; text style;  # (1.1) WATCH
231A FE0F  ; emoji style; # (1.1) WATCH
231B FE0E  ; text style;  # (1.1) HOURGLASS
";

#[test]
fn the_parser_keeps_text_style_bases_and_merges_neighbours() {
    assert_eq!(
        parse_sequences(SAMPLE).expect("parse"),
        [(0x23, 0x24), (0x231A, 0x231B)]
    );
}

#[test]
fn the_parser_rejects_lines_it_does_not_understand() {
    for bad in [
        "0023 FE0D ; text style;\n",
        "0023 FE0E ; emoji style;\n",
        "0023 ; text style;\n",
        "ZZZZ FE0E ; text style;\n",
        "0023 FE0F ; emoji style;\n",
    ] {
        assert!(parse_sequences(bad).is_err(), "accepted {bad:?}");
    }
}

#[test]
fn a_rendered_list_reads_back_unchanged() {
    let ranges = vec![(0x23, 0x23), (0x2A, 0x2A), (0x30, 0x39), (0x231A, 0x231B)];
    let text = render(&ranges, "18.0.0", "abc");
    assert_eq!(parse_rendered(&text).expect("read back"), ranges);
    assert!(text.contains("pub const RANGES: [(u32, u32); 4] = ["));
    assert!(text.contains("source-sha256: abc"));
}

#[test]
fn the_checked_in_list_has_the_pinned_counts_and_is_sorted_and_disjoint() {
    let path = xtask::gen_unicode::repo_root().join(xtask::gen_unicode::EMOJI_VS_FILE);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let ranges = parse_rendered(&text).expect("parse the checked-in list");
    assert_eq!(ranges.len(), EMOJI_VS_RANGES);
    let points: u32 = ranges.iter().map(|&(a, b)| b - a + 1).sum();
    assert_eq!(points as usize, EMOJI_VS_CODE_POINTS);
    for pair in ranges.windows(2) {
        assert!(
            pair[0].1 + 1 < pair[1].0,
            "ranges {pair:?} overlap or touch"
        );
    }
    assert!(ranges.iter().all(|&(a, b)| a <= b));
}

#[test]
fn emoji_vs_list_matches_the_pinned_file() {
    let dir = cache_dir().expect("no cache directory: set TILILIX_XTASK_CACHE or HOME");
    let text = fs::read_to_string(dir.join(EMOJI_VARIATION_SEQUENCES.name)).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; run `cargo xtask fetch-test-data` to fill the cache",
            dir.join(EMOJI_VARIATION_SEQUENCES.name).display()
        )
    });
    assert_eq!(
        sha256_hex(text.as_bytes()),
        EMOJI_VARIATION_SEQUENCES.sha256,
        "the cached file is not the pinned revision"
    );
    let from_file = parse_sequences(&text).expect("parse the pinned file");
    let path = xtask::gen_unicode::repo_root().join(xtask::gen_unicode::EMOJI_VS_FILE);
    let checked_in = parse_rendered(&fs::read_to_string(path).expect("read")).expect("parse");
    assert_eq!(checked_in, from_file);
}
