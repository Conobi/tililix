//! The modules that answer queries never build reply bytes themselves: a source scan for the escape hatches.

use std::path::Path;

const MODULES: &[&str] = &["reports", "colours", "meta", "screens", "resize"];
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

#[test]
fn the_scan_finds_a_planted_pattern() {
    assert!("let x = write_reply(a);".contains(FORBIDDEN[0]));
}
