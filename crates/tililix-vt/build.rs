//! Build script for tililix-vt.
//!
//! Compiles libghostty-vt from the ghostty submodule using Zig,
//! then links the resulting shared library. Copies the .so and
//! soname symlink to `target/<profile>/lib/` so the binary can
//! find it via RUNPATH at runtime.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let ghostty_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("ghostty");

    if !ghostty_dir.join("build.zig").exists() {
        println!(
            "cargo:warning=ghostty submodule not found at {}. \
             Run: git submodule update --init --recursive",
            ghostty_dir.display()
        );
        return;
    }

    let zig = find_zig();
    let install_prefix = out_dir.join("ghostty-install");
    let install_prefix_str = format!("{}", install_prefix.display());

    let mut cmd = Command::new(&zig);
    cmd.current_dir(&ghostty_dir).args([
        "build",
        "-Demit-lib-vt=true",
        "--release=fast",
        "-p",
        &install_prefix_str,
    ]);

    let status = cmd
        .status()
        .expect("Failed to run zig build. Is Zig 0.16 installed and on PATH?");

    if !status.success() {
        panic!("zig build failed with exit code: {:?}", status.code());
    }

    let lib_dir = install_prefix.join("lib");
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-lib=dylib=ghostty-vt");

    println!("cargo:rustc-link-lib=dylib=c");
    println!("cargo:rustc-link-lib=dylib=m");
    println!("cargo:rustc-link-lib=dylib=stdc++");

    copy_so_to_target_lib(&out_dir, &lib_dir);

    println!("cargo:rerun-if-changed=ghostty/src");
    println!("cargo:rerun-if-changed=ghostty/build.zig");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ZIG_PATH");

    let include_dir = ghostty_dir.join("include");
    println!("cargo:include={}", include_dir.display());
}

/// Copy the shared library and soname symlink to `target/<profile>/lib/`.
fn copy_so_to_target_lib(out_dir: &std::path::Path, zig_lib_dir: &std::path::Path) {
    use std::fs;
    use std::os::unix::fs::symlink;

    let so_file = "libghostty-vt.so.0.1.0";
    let so_soname = "libghostty-vt.so.0";

    let src = zig_lib_dir.join(so_file);
    if !src.exists() {
        println!(
            "cargo:warning=Post-build: {} not found at {}, skipping copy",
            so_file,
            zig_lib_dir.display()
        );
        return;
    }

    let target_profile_dir = match find_target_profile_dir(out_dir) {
        Some(d) => d,
        None => {
            println!(
                "cargo:warning=Post-build: could not determine target/<profile>/ from OUT_DIR={}",
                out_dir.display()
            );
            return;
        }
    };

    let dest_dir = target_profile_dir.join("lib");
    fs::create_dir_all(&dest_dir).unwrap_or_else(|e| {
        panic!("Failed to create {}: {}", dest_dir.display(), e);
    });

    let dest_file = dest_dir.join(so_file);
    let dest_link = dest_dir.join(so_soname);

    let tmp_file = dest_dir.join(format!("{}.tmp", so_file));
    if let Err(e) = fs::copy(&src, &tmp_file) {
        println!(
            "cargo:warning=Post-build: failed to copy {} to {}: {}",
            src.display(),
            tmp_file.display(),
            e
        );
        return;
    }
    if let Err(e) = fs::rename(&tmp_file, &dest_file) {
        println!(
            "cargo:warning=Post-build: failed to rename {} to {}: {}",
            tmp_file.display(),
            dest_file.display(),
            e
        );
        return;
    }

    let _ = fs::remove_file(&dest_link);
    if let Err(e) = symlink(so_file, &dest_link) {
        println!(
            "cargo:warning=Post-build: failed to create symlink {} -> {}: {}",
            dest_link.display(),
            so_file,
            e
        );
        return;
    }

    eprintln!(
        "Post-build: copied {} and symlink {} to {}",
        so_file,
        so_soname,
        dest_dir.display()
    );
}

/// Walk up from `out_dir` to find the `target/<profile>/` directory.
fn find_target_profile_dir(out_dir: &std::path::Path) -> Option<PathBuf> {
    let mut dir = out_dir.to_path_buf();
    for _ in 0..10 {
        dir = dir.parent()?.to_path_buf();
        if dir.join("build").is_dir() && dir.file_name().map(|n| n != "build").unwrap_or(false) {
            return Some(dir);
        }
    }
    None
}

/// Zig release series libghostty-vt's `build.zig.zon` requires
/// (`minimum_zig_version = "0.16.0"`).
const ZIG_SERIES: &str = "0.16.";

/// Finds a Zig 0.16.x compiler: `ZIG_PATH`, the local install, then `PATH`.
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
        format!("{home}/.local/zig-x86_64-linux-0.16.0/zig"),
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
        "Zig 0.16.x not found. libghostty-vt's build.zig.zon requires Zig 0.16.0. \
         Install from https://ziglang.org/download/ or set ZIG_PATH."
    );
}
