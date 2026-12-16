//! Pins the crate's top-level shape: later plans fill directories, they never add or remove one.

use std::fs;
use std::path::{Path, PathBuf};

const MODULES: [&str; 9] = [
    "storage",
    "parser",
    "effects",
    "unicode",
    "input",
    "graphics",
    "clipboard",
    "engine",
    "readers",
];

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Text of the TOML table that starts at `header`, up to the next table header.
fn section<'a>(text: &'a str, header: &str) -> &'a str {
    let start = text
        .find(header)
        .unwrap_or_else(|| panic!("{header} missing"));
    let body = &text[start + header.len()..];
    match body.find("\n[") {
        Some(end) => &body[..end],
        None => body,
    }
}

#[test]
fn every_module_directory_has_a_documented_mod_rs() {
    for name in MODULES {
        let file = crate_dir().join("src").join(name).join("mod.rs");
        let text = read(&file);
        assert!(
            text.starts_with("//!"),
            "{} must start with a `//!` module docstring",
            file.display()
        );
    }
}

#[test]
fn src_holds_only_lib_sync_and_the_module_directories() {
    let mut found: Vec<String> = fs::read_dir(crate_dir().join("src"))
        .expect("src exists")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    let mut want: Vec<String> = MODULES.iter().map(|m| (*m).to_string()).collect();
    want.push("lib.rs".to_string());
    want.push("sync.rs".to_string());
    want.sort();
    assert_eq!(found, want);
}

#[test]
fn lib_rs_declares_every_module_exactly_once() {
    let lib = read(&crate_dir().join("src/lib.rs"));
    for name in MODULES.iter().chain(["sync"].iter()) {
        let decl = format!("mod {name};");
        let count = lib
            .lines()
            .filter(|l| !l.trim_start().starts_with("//") && l.trim_end().ends_with(&decl))
            .count();
        assert_eq!(count, 1, "lib.rs must contain exactly one `{decl}`");
    }
}

#[test]
fn lib_rs_has_a_docstring_and_forbids_unsafe_code() {
    let lib = read(&crate_dir().join("src/lib.rs"));
    assert!(
        lib.starts_with("//!"),
        "lib.rs must start with the crate docstring"
    );
    assert!(lib.contains("#![forbid(unsafe_code)]"));
}

#[test]
fn the_engine_alone_gets_overflow_checks_in_release() {
    let root = read(&crate_dir().join("../../Cargo.toml"));
    let engine = section(&root, "[profile.release.package.tililix-engine]");
    assert!(engine.contains("overflow-checks = true"));
    if root.contains("\n[profile.release]") {
        assert!(
            !section(&root, "\n[profile.release]").contains("overflow-checks"),
            "the workspace release profile must not set overflow-checks"
        );
    }
    assert!(
        !root.contains("[profile.agent.package.tililix-engine]"),
        "the agent never builds the engine"
    );
}

/// The engine's own dev-dependency that turns on `harness` for its integration tests: the one line that
/// is not inherited from the workspace, since a crate cannot be a workspace dependency of itself.
const SELF_DEV_DEPENDENCY: &str = "tililix-engine = { path = \".\", features = [\"harness\"] }";

/// Dependency names under `header`, failing on any line that does not inherit from the workspace.
fn dependency_names(manifest: &str, header: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut inside = false;
    for line in manifest.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            inside = t == header;
            continue;
        }
        if inside && !t.is_empty() && !t.starts_with('#') {
            assert!(
                t.contains("workspace = true") || t == SELF_DEV_DEPENDENCY,
                "`{t}`: engine dependencies are declared once, in the root [workspace.dependencies]"
            );
            names.push(t.split('=').next().expect("name").trim().to_string());
        }
    }
    names.sort();
    names
}

#[test]
fn dependencies_are_the_declared_set_and_come_from_the_workspace() {
    let manifest = read(&crate_dir().join("Cargo.toml"));
    assert_eq!(
        dependency_names(&manifest, "[dependencies]"),
        ["lz4_flex", "miniz_oxide", "png", "simdutf8"]
    );
    assert_eq!(
        dependency_names(&manifest, "[dev-dependencies]"),
        ["dhat", "proptest", "tililix-engine"]
    );
    assert_eq!(
        dependency_names(&manifest, "[target.'cfg(shuttle)'.dependencies]"),
        ["shuttle"]
    );
}
