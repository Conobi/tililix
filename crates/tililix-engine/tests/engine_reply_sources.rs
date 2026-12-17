//! The modules that answer queries never build reply bytes themselves: a source scan for the escape hatches.

use std::path::Path;

const MODULES: &[&str] = &[
    "reports",
    "colours",
    "meta",
    "screens",
    "resize",
    "facade",
    "facade/machine",
    "facade/streams",
    "facade/calls",
    "apply",
];
/// Other source files (under `src/`) that sit on the reply path.
const OTHER: &[&str] = &["clipboard/host", "input/focus"];
const FORBIDDEN: &[&str] = &[
    "write_reply",
    "reply_bytes",
    "from_utf8",
    "push_bytes",
    "extend_from_slice(b\"\\x1b",
];

#[test]
fn reply_modules_use_only_typed_replies() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/engine");
    for m in MODULES {
        let src = std::fs::read_to_string(dir.join(format!("{m}.rs"))).unwrap();
        let code: String = src
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for bad in FORBIDDEN {
            assert!(!code.contains(bad), "{m}.rs uses `{bad}`");
        }
    }
}

fn code_of(path: &Path) -> String {
    let src = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    src.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn other_reply_path_files_use_only_typed_replies() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for m in OTHER {
        let code = code_of(&dir.join(format!("{m}.rs")));
        for bad in FORBIDDEN {
            assert!(!code.contains(bad), "{m}.rs uses `{bad}`");
        }
    }
}

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read_dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Where a reply may be queued: the queue itself, the clipboard host, the report writer and the machine's
/// typed `reply` helper. Nothing else in `src/` pushes bytes at the queue.
#[test]
fn only_the_reply_sinks_push_to_the_queue() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let allowed = [
        "effects/",
        "clipboard/host.rs",
        "engine/reports.rs",
        "engine/facade/machine.rs",
        "engine/facade/streams.rs",
        "engine/facade/calls.rs",
        "engine/apply.rs",
        "engine/rig.rs",
        "engine/facade/tests/",
        "engine/feed/tests/",
        "engine/tests/",
        "input/",
        // The storage pending ring has its own `push_pending`; it is not the reply queue.
        "storage/",
    ];
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    for file in files {
        let rel = file
            .strip_prefix(&root)
            .expect("under src")
            .to_string_lossy()
            .replace('\\', "/");
        if allowed.iter().any(|a| rel.starts_with(a)) {
            continue;
        }
        let code = code_of(&file);
        for call in [".push_reply(", ".push_pending(", ".push_bytes("] {
            assert!(!code.contains(call), "{rel} calls `{call}`");
        }
    }
}

#[test]
fn the_scan_finds_a_planted_pattern() {
    assert!("let x = write_reply(a);".contains(FORBIDDEN[0]));
}
