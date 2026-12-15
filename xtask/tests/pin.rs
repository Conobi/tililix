//! The Unicode data comes from one pinned ICU4X release, for the whole workspace.

use std::fs;

fn read(path: &str) -> String {
    let full = format!("{}/{path}", env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(&full).unwrap_or_else(|e| panic!("{full}: {e}"))
}

/// Versions of the lock packages called `name`.
fn locked_versions(lock: &str, name: &str) -> Vec<String> {
    let header = format!("name = \"{name}\"");
    lock.lines()
        .collect::<Vec<_>>()
        .windows(2)
        .filter(|pair| pair[0] == header)
        .filter_map(|pair| pair[1].strip_prefix("version = \""))
        .map(|v| v.trim_end_matches('"').to_string())
        .collect()
}

#[test]
fn icu_properties_is_pinned_exactly_and_locked_once() {
    assert!(
        read("Cargo.toml").contains(r#"icu_properties = "=2.4.0""#),
        "xtask must pin icu_properties with `=2.4.0`"
    );
    assert_eq!(
        locked_versions(&read("../Cargo.lock"), "icu_properties"),
        ["2.4.0"]
    );
}

#[test]
fn the_segmenter_oracle_links_and_splits_a_combining_pair() {
    let segmenter = icu_segmenter::GraphemeClusterSegmenter::new();
    let breaks: Vec<usize> = segmenter.segment_str("e\u{301}x").collect();
    assert_eq!(breaks, [0, 3, 4]);
}
