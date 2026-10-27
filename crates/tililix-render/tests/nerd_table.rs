//! The generated Nerd Font constraint table against the Ghostty submodule it was generated
//! from: a submodule bump without rerunning `scripts/gen-nerd-constraints.py` fails here.

use std::path::Path;
use std::process::Command;

#[test]
fn the_constraint_table_matches_the_ghostty_submodule() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let ghostty = root.join("crates/tililix-vt/ghostty");
    let head = Command::new("git")
        .arg("-C")
        .arg(&ghostty)
        .args(["rev-parse", "--short=9", "HEAD"])
        .output()
        .expect("git");
    assert!(
        head.status.success(),
        "the Ghostty submodule is checked out"
    );
    let commit = String::from_utf8(head.stdout).expect("a commit id");
    let check = Command::new("python3")
        .arg(root.join("scripts/gen-nerd-constraints.py"))
        .arg("--check")
        .arg(ghostty.join("src/font/nerd_font_tables.zig"))
        .arg(commit.trim())
        .arg(root.join("crates/tililix-render/src/font/nerd_constraints.rs"))
        .output()
        .expect("python3 and rustfmt");
    assert!(
        check.status.success(),
        "{}{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
}
