//! The engine reads no entropy and no clock: every seed and every time comes from the host.

use std::fs;
use std::path::{Path, PathBuf};

// `DefaultHasher` is not listed: `DefaultHasher::new()` is zero-keyed and deterministic, `clippy.toml` bans it
// outside the one test oracle in `storage/hash.rs`, and `RandomState` is the entropy source.
const FORBIDDEN: [&str; 9] = [
    "getrandom",
    "SystemTime",
    "Instant",
    "UNIX_EPOCH",
    "std::time",
    "thread_rng",
    "rand::",
    "OsRng",
    "RandomState",
];

/// Files allowed one forbidden token, with why: `(path suffix, token, reason)`.
const ALLOWED: [(&str, &str, &str); 1] = [(
    "src/engine/facade/seed.rs",
    "RandomState",
    "the one place the product draws OS entropy, for the table hash seed",
)];

/// Whether `token` is allow-listed in the file at `path`.
fn allowed(path: &str, token: &str) -> bool {
    ALLOWED
        .iter()
        .any(|(file, tok, _)| path.replace('\\', "/").ends_with(file) && *tok == token)
}

/// Every forbidden token on the code part of each line of the file at `path` (text after `//` is
/// ignored; an allow-listed `(file, token)` pair is skipped).
fn offences(path: &str, source: &str) -> Vec<(usize, &'static str)> {
    let mut found = Vec::new();
    for (n, line) in source.lines().enumerate() {
        let code = line.split("//").next().unwrap_or("");
        for token in FORBIDDEN {
            if code.contains(token) && !allowed(path, token) {
                found.push((n + 1, token));
            }
        }
    }
    found
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("readable source tree") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn the_scanner_finds_what_it_looks_for() {
    let source = "let t = std::time::Instant::now(); // SystemTime\nlet h = RandomState::new();\n// Instant\n";
    assert_eq!(
        offences("src/other.rs", source),
        vec![(1, "Instant"), (1, "std::time"), (2, "RandomState")]
    );
    assert_eq!(offences("src/other.rs", "let x = 1; // getrandom"), vec![]);
    // The allow-list names a file and a token: the same token elsewhere, or another token there, is caught.
    assert_eq!(
        offences("src/engine/facade/seed.rs", "RandomState::new()"),
        vec![]
    );
    assert_eq!(
        offences("src/engine/facade/seed.rs", "Instant::now()"),
        vec![(1, "Instant")]
    );
}

#[test]
fn the_allow_list_has_exactly_one_site_and_it_is_used_once() {
    assert_eq!(ALLOWED.len(), 1);
    let (file, token, _) = ALLOWED[0];
    let source = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file))
        .expect("the allow-listed file exists");
    let uses = source
        .lines()
        .filter(|l| l.split("//").next().unwrap_or("").contains(token))
        .count();
    assert_eq!(
        uses, 1,
        "{token} must appear on exactly one code line of {file}"
    );
}

#[test]
fn engine_crate_has_no_entropy_or_clock() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    assert!(files.len() > 100, "found only {} source files", files.len());
    let mut bad = Vec::new();
    for file in &files {
        let source = fs::read_to_string(file).expect("utf-8 source");
        for (line, token) in offences(&file.display().to_string(), &source) {
            bad.push(format!("{}:{line}: {token}", file.display()));
        }
    }
    assert!(
        bad.is_empty(),
        "entropy or clock in the engine:\n{}",
        bad.join("\n")
    );
}

#[test]
fn the_manifest_pulls_in_no_random_source() {
    let manifest = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .expect("manifest");
    let deps = manifest
        .split("[dependencies]")
        .nth(1)
        .and_then(|rest| rest.split("\n[").next())
        .expect("a dependencies table");
    for name in ["rand", "getrandom", "fastrand", "ahash", "uuid"] {
        assert!(
            !deps.lines().any(|l| l.trim_start().starts_with(name)),
            "{name} in [dependencies]"
        );
    }
}
