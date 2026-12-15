//! The checked-in table is exactly what the generator makes from the pinned data.

use std::fs;

use xtask::fetch::sha256_hex;
use xtask::gen_unicode::{generate, repo_root, EMOJI_VS_FILE, TABLES_FILE};
use xtask::icu::{ICU_PROPERTIES_VERSION, UNICODE_VERSION};
use xtask::tables::{parse_header, BUDGET_BYTES};

fn read(relative: &str) -> String {
    let path = repo_root().join(relative);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn generated_tables_are_not_stale() {
    let generated = generate(&repo_root()).expect("generate from ICU4X, offline");
    // Not assert_eq!: both sides are hundreds of kilobytes.
    assert!(
        generated == read(TABLES_FILE),
        "{TABLES_FILE} is stale: run `cargo xtask gen-unicode` and review the diff"
    );
}

#[test]
fn generated_tables_match_the_generator_header() {
    let source = read(TABLES_FILE);
    let header = parse_header(&source).expect("the generated file starts with a header");
    assert_eq!(header.unicode, UNICODE_VERSION);
    assert_eq!(header.icu_properties, ICU_PROPERTIES_VERSION);
    assert_eq!(
        header.derive_sha256,
        sha256_hex(include_str!("../src/derive.rs").as_bytes()),
        "derive.rs changed: regenerate the table"
    );
    assert_eq!(
        header.emoji_vs_sha256,
        sha256_hex(read(EMOJI_VS_FILE).as_bytes())
    );
}

#[test]
fn the_generated_table_is_inside_its_budget() {
    let source = read(TABLES_FILE);
    let count = |name: &str| -> usize {
        let line = source
            .lines()
            .find(|l| l.contains(&format!("static {name}:")))
            .unwrap_or_else(|| panic!("{name} missing"));
        let inside = line
            .split('[')
            .nth(1)
            .and_then(|s| s.split(']').next())
            .expect("array type");
        let (element, len) = inside.split_once(';').expect("`type; len`");
        let size = if element.trim() == "u8" { 1 } else { 2 };
        size * len.trim().parse::<usize>().expect("length")
    };
    let total = count("STAGE1") + count("STAGE2") + count("STAGE3");
    assert!(total <= BUDGET_BYTES, "{total} bytes");
}
