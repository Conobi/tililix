//! Records the short git commit as `TILILIX_COMMIT`; builds without git go on without it.

use std::path::Path;
use std::process::Command;

/// Trimmed stdout of `git args` run in this crate; `None` when git fails or is missing.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn main() {
    // The reflog moves on every commit and checkout, packed refs and worktrees included.
    if let Some(log) = git(&[
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "logs/HEAD",
    ]) {
        if Path::new(&log).exists() {
            println!("cargo:rerun-if-changed={log}");
        }
    }
    let commit = git(&["rev-parse", "--short=8", "HEAD"])
        .filter(|c| c.len() == 8 && c.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    if let Some(commit) = commit {
        println!("cargo:rustc-env=TILILIX_COMMIT={commit}");
    }
}
