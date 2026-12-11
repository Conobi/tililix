//! Records the build's version as `TILILIX_BUILD_VERSION` (from `TILILIX_VERSION`,
//! else the `VERSION` file a source tarball carries at its root, else `dev`) and the
//! short git commit as `TILILIX_COMMIT`; builds without git go on without the commit.

use std::env::{self, VarError};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

#[path = "src/release_version.rs"]
mod release_version;

/// This crate's directory, as cargo hands it to the build script.
fn manifest_dir() -> PathBuf {
    PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"))
}

/// Trimmed stdout of `git args` run in this crate; `None` when git fails or is missing.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(manifest_dir())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Stops the build naming `what` as the bad version source; a wrong version must never
/// be packaged.
fn fail(what: &str, why: &str) -> ! {
    eprintln!(
        "error: {what} is invalid: {why}\n\
         Set it to the release number, for example 1.2.3, or leave it unset for a development build."
    );
    process::exit(1)
}

/// The workspace root's `VERSION` file (`X.Y.Z`, one optional newline): `None` in a git
/// checkout, which has none. Any other read failure or malformed content fails the build.
fn version_file(path: &Path) -> Option<String> {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == ErrorKind::NotFound => return None,
        Err(e) => fail(
            "the VERSION file",
            &format!("unreadable ({e}), expected a file holding X.Y.Z"),
        ),
    };
    let Ok(text) = String::from_utf8(raw) else {
        fail("the VERSION file", "not valid UTF-8, expected X.Y.Z")
    };
    let text = text.strip_suffix('\n').unwrap_or(&text);
    match release_version::validate(text) {
        Ok(version) => Some(version.to_owned()),
        Err(why) => fail("the VERSION file", &format!("{why}, got {text:?}")),
    }
}

/// `TILILIX_VERSION` when set and valid, else the `VERSION` file, else `dev`; an empty or
/// malformed value fails.
fn build_version(version_path: &Path) -> String {
    match env::var("TILILIX_VERSION") {
        Err(VarError::NotPresent) => version_file(version_path).unwrap_or_else(|| "dev".to_owned()),
        Err(VarError::NotUnicode(raw)) => {
            fail("TILILIX_VERSION", &format!("not valid UTF-8: {raw:?}"))
        }
        Ok(raw) => match release_version::validate(&raw) {
            Ok(version) => version.to_owned(),
            Err(why) => fail("TILILIX_VERSION", &format!("{why}, got {raw:?}")),
        },
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=TILILIX_VERSION");
    let version_path = manifest_dir().join("..").join("..").join("VERSION");
    // Only when present: cargo treats a missing path as always stale, which would rebuild
    // every checkout. A VERSION appearing in an already-built tree is missed on purpose:
    // tarball builds are fresh builds.
    if version_path.exists() {
        println!("cargo:rerun-if-changed={}", version_path.display());
    }
    println!(
        "cargo:rustc-env=TILILIX_BUILD_VERSION={}",
        build_version(&version_path)
    );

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
