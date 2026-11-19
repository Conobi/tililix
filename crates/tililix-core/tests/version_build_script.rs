//! Cargo never tests build scripts, so this compiles `build.rs` alone and runs
//! it the way cargo would, once per environment.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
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

/// Runs the script with `TILILIX_VERSION` set to `version` (unset for `None`).
fn run(version: Option<&str>) -> Output {
    let mut cmd = Command::new(script());
    cmd.env_remove("TILILIX_VERSION")
        .env("CARGO_MANIFEST_DIR", MANIFEST);
    if let Some(v) = version {
        cmd.env("TILILIX_VERSION", v);
    }
    cmd.output().expect("run the build script")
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
