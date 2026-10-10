//! The test shader corpus: every file matches its recorded SHA-256 and has a manifest entry,
//! third-party files keep their licences, and the validator accepts or refuses each file as
//! the compile tests expect.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tililix_render::shader::source::{validate, SourceError};

const KEYS: [&str; 6] = ["file", "source", "commit", "licence", "sha256", "purpose"];

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/shaders")
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(corpus().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Every `*.glsl` of the corpus, sorted.
fn shader_files() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(corpus())
        .expect("tests/shaders exists")
        .map(|entry| {
            entry
                .expect("readable entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.ends_with(".glsl"))
        .collect();
    names.sort();
    names
}

/// `SHA256SUMS`: file name → hex digest (lines `<sha256>  tests/shaders/<file>`).
fn sums() -> BTreeMap<String, String> {
    String::from_utf8(read("SHA256SUMS"))
        .expect("UTF-8")
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (hash, path) = line.split_once("  ").expect("`<sha256>  <path>` lines");
            let name = path
                .strip_prefix("tests/shaders/")
                .expect("paths relative to the crate");
            (name.to_owned(), hash.to_owned())
        })
        .collect()
}

/// `MANIFEST.toml`'s `[[shader]]` tables (flat `key = "value"` lines), keyed by `file`.
fn manifest() -> BTreeMap<String, BTreeMap<String, String>> {
    let text = String::from_utf8(read("MANIFEST.toml")).expect("UTF-8");
    let mut tables: Vec<BTreeMap<String, String>> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line == "[[shader]]" {
            tables.push(BTreeMap::new());
        } else if !line.is_empty() && !line.starts_with('#') {
            let (key, value) = line.split_once(" = ").expect("`key = \"value\"` lines");
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .expect("string values");
            tables
                .last_mut()
                .expect("keys inside a [[shader]] table")
                .insert(key.to_owned(), value.to_owned());
        }
    }
    tables
        .into_iter()
        .map(|table| (table["file"].clone(), table))
        .collect()
}

#[test]
fn every_corpus_file_matches_its_checksum() {
    let sums = sums();
    let files = shader_files();
    assert_eq!(files.len(), 20);
    assert_eq!(sums.keys().cloned().collect::<Vec<_>>(), files);
    for name in &files {
        assert_eq!(hex(&read(name)), sums[name], "{name}");
    }
}

#[test]
fn the_manifest_records_every_file() {
    let sums = sums();
    let manifest = manifest();
    assert_eq!(
        manifest.keys().collect::<Vec<_>>(),
        sums.keys().collect::<Vec<_>>()
    );
    for (name, table) in &manifest {
        assert_eq!(table.keys().count(), KEYS.len(), "{name}: {table:?}");
        for key in KEYS {
            assert!(
                table.get(key).is_some_and(|v| !v.is_empty()),
                "{name}: {key}"
            );
        }
        assert_eq!(table["sha256"], sums[name], "{name}");
        if table["source"].starts_with("https://") {
            let commit = &table["commit"];
            assert!(
                commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
                "{name}: {commit}"
            );
            let (_, licence_file) = table["licence"]
                .split_once(", ")
                .expect("`<licence>, <file>`");
            assert!(!read(licence_file).is_empty(), "{name}: {licence_file}");
        }
    }
}

#[test]
fn third_party_licences_are_present() {
    let text = |name: &str| String::from_utf8(read(name)).expect("UTF-8");
    assert!(text("LICENSE-sahaj-b-cursor-shaders.txt").contains("Copyright (c) 2026 Sahaj Bhatt"));
    assert!(text("LICENSE-0xhckr-vhs.txt").contains("Copyright (c) 2026 Alex Brinsmead"));
    assert!(text("UNLICENSE-0xhckr-crt.txt").contains("LICENSE = UNLICENSE"));
    assert!(text("vhs.glsl").contains("// License: MIT"));
    assert!(text("crt.glsl").contains("LICENSE = UNLICENSE"));
}

#[test]
fn the_validator_accepts_the_corpus_and_refuses_the_bad_files() {
    const DEFINES_NORMALIZE: [&str; 7] = [
        "cursor_sweep.glsl",
        "cursor_tail.glsl",
        "cursor_warp.glsl",
        "rectangle_boom_cursor.glsl",
        "ripple_cursor.glsl",
        "ripple_rectangle_cursor.glsl",
        "sonic_boom_cursor.glsl",
    ];
    for name in shader_files() {
        let result = validate(read(&name));
        let expected = match name.as_str() {
            "version_line.glsl" => Some(SourceError::VersionDirective { line: 2 }),
            "extension_line.glsl" => Some(SourceError::ExtensionDirective { line: 2 }),
            "reserved_ident.glsl" => Some(SourceError::Reserved {
                line: 2,
                ident: "_tl_gain".to_owned(),
            }),
            "nul_byte.glsl" => Some(SourceError::Nul { line: 2 }),
            _ => None,
        };
        match (expected, result) {
            (Some(error), result) => assert_eq!(result.err(), Some(error), "{name}"),
            (None, Ok(source)) => assert_eq!(
                source.defines_normalize(),
                DEFINES_NORMALIZE.contains(&name.as_str()),
                "{name}"
            ),
            (None, Err(error)) => panic!("{name}: {error}"),
        }
    }
    let ghostty =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../tililix-vt/ghostty/src/renderer/shaders");
    for name in [
        "test_shadertoy_crt.glsl",
        "test_shadertoy_focus.glsl",
        "test_shadertoy_invalid.glsl",
    ] {
        let bytes = std::fs::read(ghostty.join(name))
            .unwrap_or_else(|e| panic!("{name} (is the Ghostty submodule checked out?): {e}"));
        let source = validate(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!source.defines_normalize(), "{name}");
    }
}
