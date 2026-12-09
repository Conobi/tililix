//! The Zig build of libghostty-vt must target the baseline CPU, never the build machine's.

#[test]
fn build_script_passes_baseline_cpu_to_zig() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/build.rs"))
        .expect("build.rs is readable");
    assert!(
        src.contains("\"-Dcpu=baseline\""),
        "build.rs must pass -Dcpu=baseline to `zig build`: a package built for the build machine's CPU raises SIGILL on older CPUs"
    );
}

#[test]
fn build_script_looks_for_zig_under_the_host_architecture() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/build.rs"))
        .expect("build.rs is readable");
    assert!(
        !src.contains("zig-x86_64-linux"),
        "build.rs must build the Zig install path from env::consts::ARCH, not hardcode x86_64"
    );
}
