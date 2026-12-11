//! Cargo never tests build scripts, so this compiles `build.rs` alone and runs
//! it the way cargo would, once per environment.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

const MANIFEST: &str = env!("CARGO_MANIFEST_DIR");

/// The compiled build script, built once per test process.
fn script() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("version_build_script");
        let status = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .args(["--edition", "2021", "--crate-name", "build_script_build"])
            .arg(Path::new(MANIFEST).join("build.rs"))
            .arg("-o")
            .arg(&out)
            .env("CARGO_MANIFEST_DIR", MANIFEST)
            .status()
            .expect("run rustc");
        assert!(status.success(), "build.rs does not compile on its own");
        out
    })
}

/// A fresh `<tmp>/crates/tililix-core` standing in for the crate, so a `VERSION`
/// file at `<tmp>` is the workspace root's; returns `(manifest dir, root)`.
fn tree() -> (PathBuf, PathBuf) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "version_tree_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let manifest = root.join("crates").join("tililix-core");
    std::fs::create_dir_all(&manifest).expect("create the fake crate");
    (manifest, root)
}

/// Runs the script with `TILILIX_VERSION` set to `version` (unset for `None`) and a
/// workspace-root `VERSION` file holding `file` (absent for `None`).
fn run_with(version: Option<&str>, file: Option<&[u8]>) -> Output {
    let (manifest, root) = tree();
    if let Some(bytes) = file {
        std::fs::write(root.join("VERSION"), bytes).expect("write VERSION");
    }
    let mut cmd = Command::new(script());
    cmd.env_remove("TILILIX_VERSION")
        .env("CARGO_MANIFEST_DIR", &manifest);
    if let Some(v) = version {
        cmd.env("TILILIX_VERSION", v);
    }
    cmd.output().expect("run the build script")
}

/// Runs the script with `TILILIX_VERSION` set to `version` (unset for `None`), no `VERSION` file.
fn run(version: Option<&str>) -> Output {
    run_with(version, None)
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn unset_is_a_development_build() {
    let out = run(None);
    assert!(out.status.success());
    let text = stdout(&out);
    assert!(
        text.contains("cargo:rustc-env=TILILIX_BUILD_VERSION=dev\n"),
        "{text}"
    );
    assert!(
        text.contains("cargo:rerun-if-env-changed=TILILIX_VERSION\n"),
        "{text}"
    );
}

#[test]
fn a_release_number_is_exported() {
    let out = run(Some("1.2.3"));
    assert!(out.status.success());
    assert!(stdout(&out).contains("cargo:rustc-env=TILILIX_BUILD_VERSION=1.2.3\n"));
}

#[test]
fn anything_but_x_y_z_breaks_the_build_with_a_clear_message() {
    for bad in [
        "",
        "v1.2.3",
        "1.2",
        "1.2.3-rc1",
        "1.2.3\n",
        " 1.2.3",
        "1.2.3.4",
        "latest",
        "\u{ff11}.\u{ff12}.\u{ff13}",
        "1.2.3\ncargo:rustc-env=EVIL=1",
    ] {
        let out = run(Some(bad));
        assert_eq!(out.status.code(), Some(1), "{bad:?} must fail the build");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("TILILIX_VERSION") && err.contains("X.Y.Z"),
            "{bad:?}: {err}"
        );
        assert!(
            !stdout(&out).contains("TILILIX_BUILD_VERSION"),
            "{bad:?} must export nothing"
        );
        assert!(
            !stdout(&out).contains("EVIL"),
            "{bad:?} leaked into the output"
        );
    }
}

#[test]
fn the_version_file_of_a_source_tarball_names_the_release() {
    for content in ["1.2.3\n", "1.2.3"] {
        let out = run_with(None, Some(content.as_bytes()));
        assert!(out.status.success(), "{content:?}");
        let text = stdout(&out);
        assert!(
            text.contains("cargo:rustc-env=TILILIX_BUILD_VERSION=1.2.3\n"),
            "{content:?}: {text}"
        );
        assert!(text.contains("cargo:rerun-if-changed="), "{text}");
    }
}

#[test]
fn the_environment_variable_wins_over_the_version_file() {
    let out = run_with(Some("4.5.6"), Some(b"1.2.3\n"));
    assert!(out.status.success());
    let text = stdout(&out);
    assert!(text.contains("TILILIX_BUILD_VERSION=4.5.6\n"), "{text}");
    assert!(!text.contains("1.2.3"), "{text}");
}

#[test]
fn a_bad_environment_variable_is_not_rescued_by_the_version_file() {
    let out = run_with(Some("v9"), Some(b"1.2.3\n"));
    assert_eq!(out.status.code(), Some(1));
    assert!(!stdout(&out).contains("TILILIX_BUILD_VERSION"));
}

#[test]
fn a_malformed_version_file_breaks_the_build_like_a_malformed_variable() {
    let bad: [&[u8]; 9] = [
        b"",
        b"\n",
        b"v1.2.3\n",
        b"1.2\n",
        b"1.2.3\n\n",
        b" 1.2.3\n",
        b"1.2.3\r\n",
        b"1.2.3\ncargo:rustc-env=EVIL=1\n",
        b"\xff\xfe1.2.3\n",
    ];
    for content in bad {
        let out = run_with(None, Some(content));
        assert_eq!(
            out.status.code(),
            Some(1),
            "{content:?} must fail the build"
        );
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("VERSION") && err.contains("X.Y.Z"),
            "{content:?}: {err}"
        );
        assert!(
            !stdout(&out).contains("TILILIX_BUILD_VERSION"),
            "{content:?}"
        );
        assert!(!stdout(&out).contains("EVIL"), "{content:?}");
    }
}

#[test]
fn a_version_entry_that_is_not_a_readable_file_breaks_the_build() {
    let (manifest, root) = tree();
    std::fs::create_dir(root.join("VERSION")).expect("create a VERSION directory");
    let out = Command::new(script())
        .env_remove("TILILIX_VERSION")
        .env("CARGO_MANIFEST_DIR", &manifest)
        .output()
        .expect("run the build script");
    assert_eq!(out.status.code(), Some(1));
    assert!(!stdout(&out).contains("TILILIX_BUILD_VERSION"));
}
