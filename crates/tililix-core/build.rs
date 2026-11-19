//! Records the build's version as `TILILIX_BUILD_VERSION` (from `TILILIX_VERSION`,
//! else `dev`) and the short git commit as `TILILIX_COMMIT`; builds without git
//! go on without the commit.

use std::env::{self, VarError};
use std::path::Path;
use std::process::{self, Command};

#[path = "src/release_version.rs"]
mod release_version;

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

/// Stops the build with `why`; a wrong version must never be packaged.
fn fail(why: &str) -> ! {
    eprintln!(
        "error: TILILIX_VERSION is invalid: {why}\n\
         Set it to the release number, for example 1.2.3, or leave it unset for a development build."
    );
    process::exit(1)
}

/// `TILILIX_VERSION` when set and valid, `dev` when unset; an empty or malformed value fails.
fn build_version() -> String {
    match env::var("TILILIX_VERSION") {
        Err(VarError::NotPresent) => "dev".to_owned(),
        Err(VarError::NotUnicode(raw)) => fail(&format!("not valid UTF-8: {raw:?}")),
        Ok(raw) => match release_version::validate(&raw) {
            Ok(version) => version.to_owned(),
            Err(why) => fail(&format!("{why}, got {raw:?}")),
        },
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=TILILIX_VERSION");
    println!("cargo:rustc-env=TILILIX_BUILD_VERSION={}", build_version());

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
