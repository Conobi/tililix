//! Build script for tililix-vt.
//!
//! Compiles libghostty-vt from the ghostty submodule using Zig, then links
//! the static archive the build installs. No `libghostty-vt.so` is looked up
//! at runtime, so a system copy with the same SONAME but another ABI (Arch's
//! `ghostty` package ships one) can never be loaded instead.

use std::env;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

/// System libraries the archive needs, linked dynamically.
///
/// `libghostty-vt-static.pc` lists none (`Libs.private` is empty at the
/// pinned commit). `nm -u libghostty-vt.a` shows only glibc symbols: Zig's
/// bundled compiler_rt exports weak symbols (no clash with Rust's
/// compiler_builtins) and the vendored C++ (simdutf, highway) defines its
/// own runtime hooks, so no C++ runtime is linked. Recheck after a
/// submodule update.
const SYSTEM_LIBS: &[&str] = &["c"];

/// Environment variable naming Zig's unpacked package directory (`<cache>/p`).
///
/// Set, the Zig build runs with `--system <dir>` and never touches the network.
/// Pair it with an empty `ZIG_GLOBAL_CACHE_DIR`: Zig 0.17 can abort when the
/// default cache holds an archive the directory lacks.
const SYSTEM_DIR_ENV: &str = "TILILIX_ZIG_SYSTEM_DIR";

/// `--system <dir>` for an offline build, nothing when the variable is unset.
///
/// A set but unusable value panics: falling back to a networked build would
/// silently break the offline guarantee the caller asked for.
fn system_args() -> Vec<OsString> {
    let Some(dir) = env::var_os(SYSTEM_DIR_ENV) else {
        return Vec::new();
    };
    let resolved = std::fs::canonicalize(&dir)
        .unwrap_or_else(|e| panic!("{SYSTEM_DIR_ENV}={dir:?} is not usable: {e}"));
    assert!(
        resolved.is_dir(),
        "{SYSTEM_DIR_ENV}={dir:?} is not a directory (expected the `p` directory of a Zig package cache)"
    );
    vec!["--system".into(), resolved.into_os_string()]
}

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let ghostty_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("ghostty");

    // Fail here: skipping the Zig build only moves the error to the final link,
    // as a wall of undefined ghostty_* symbols that never names the cause.
    assert!(
        ghostty_dir.join("build.zig").exists(),
        "the Ghostty submodule is missing at {}; run: git submodule update --init --recursive",
        ghostty_dir.display()
    );

    let zig = find_zig();
    let install_prefix = out_dir.join("ghostty-install");
    let install_prefix_str = format!("{}", install_prefix.display());

    let mut cmd = Command::new(&zig);
    cmd.current_dir(&ghostty_dir).args([
        "build",
        "-Demit-lib-vt=true",
        // Baseline x86-64: the library ships in packages that run on CPUs older than
        // the build machine. Its SIMD code (highway, simdutf) dispatches at run time.
        "-Dcpu=baseline",
        "--release=fast",
        "-p",
        &install_prefix_str,
    ]);

    cmd.args(system_args());

    let status = cmd
        .status()
        .expect("Failed to run zig build. Is Zig 0.17 installed and on PATH?");

    if !status.success() {
        panic!("zig build failed with exit code: {:?}", status.code());
    }

    let lib_dir = install_prefix.join("lib");
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    // `+verbatim` names the exact file, so the linker cannot resolve it to
    // the `.so` the same Zig build installs next to it.
    println!("cargo:rustc-link-lib=static:+verbatim=libghostty-vt.a");
    for lib in SYSTEM_LIBS {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }

    println!(
        "cargo:rerun-if-changed={}",
        lib_dir.join("libghostty-vt.a").display()
    );
    println!("cargo:rerun-if-changed=ghostty/src");
    println!("cargo:rerun-if-changed=ghostty/build.zig");
    println!("cargo:rerun-if-changed=ghostty/build.zig.zon");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ZIG_PATH");
    println!("cargo:rerun-if-env-changed={SYSTEM_DIR_ENV}");

    let include_dir = ghostty_dir.join("include");
    println!("cargo:include={}", include_dir.display());
}

/// Zig release series libghostty-vt's `build.zig.zon` requires
/// (`minimum_zig_version = "0.17.0"`). Any 0.17.x builds it; 0.16 and 0.18 do not.
const ZIG_SERIES: &str = "0.17.";

/// Finds a Zig 0.17.x compiler: `ZIG_PATH`, the local install, then `PATH`.
///
/// Other versions are skipped rather than tried: Ghostty's build rejects
/// older ones, and Zig breaks its build API between minor releases.
fn find_zig() -> String {
    let home = env::var("HOME").unwrap_or_default();

    let mut candidates: Vec<String> = Vec::new();

    if let Ok(path) = env::var("ZIG_PATH") {
        candidates.push(path);
    }

    candidates.extend([
        format!("{home}/.local/zig-x86_64-linux-0.17.1/zig"),
        format!("{home}/.local/bin/zig"),
        "/usr/local/bin/zig".to_string(),
        "zig".to_string(),
    ]);

    for candidate in &candidates {
        if let Ok(output) = Command::new(candidate).arg("version").output() {
            if output.status.success() {
                let version = String::from_utf8_lossy(&output.stdout);
                let version = version.trim();
                if version.starts_with(ZIG_SERIES) {
                    return candidate.clone();
                }
                eprintln!("build.rs: skipping {candidate} (version {version}, need {ZIG_SERIES}x)");
            }
        }
    }

    panic!(
        "Zig 0.17.x not found. libghostty-vt's build.zig.zon requires Zig 0.17 \
         (any 0.17.x works; 0.16 and 0.18 do not). \
         Install it from https://ziglang.org/download/ or set ZIG_PATH."
    );
}
