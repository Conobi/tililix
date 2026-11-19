//! `packaging/zig.env` pins the Zig that container builds download; it must stay
//! in the series `build.rs` accepts and keep both URLs on the same file.

use std::collections::HashMap;
use std::path::PathBuf;

fn pin() -> HashMap<String, String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packaging/zig.env");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (k, v) = l
                .split_once('=')
                .unwrap_or_else(|| panic!("not KEY=value: {l:?}"));
            assert!(
                !v.contains(['"', '\'', ' ', '$']),
                "{k} must be a bare value, sh-sourceable: {v:?}"
            );
            (k.to_owned(), v.to_owned())
        })
        .collect()
}

#[test]
fn the_pin_is_in_the_series_the_build_script_accepts() {
    let pin = pin();
    assert!(
        pin["ZIG_VERSION"].starts_with("0.17."),
        "{}",
        pin["ZIG_VERSION"]
    );
}

#[test]
fn both_urls_name_the_same_tarball() {
    let pin = pin();
    let file = format!("zig-x86_64-linux-{}.tar.xz", pin["ZIG_VERSION"]);
    assert!(
        pin["ZIG_URL"].starts_with("https://ziglang.org/download/"),
        "{}",
        pin["ZIG_URL"]
    );
    assert!(
        pin["ZIG_URL"].ends_with(&format!("/{}/{file}", pin["ZIG_VERSION"])),
        "{}",
        pin["ZIG_URL"]
    );
    assert!(
        pin["ZIG_MIRROR_URL"].starts_with("https://"),
        "{}",
        pin["ZIG_MIRROR_URL"]
    );
    assert!(
        pin["ZIG_MIRROR_URL"].ends_with(&format!("/{file}")),
        "{}",
        pin["ZIG_MIRROR_URL"]
    );
    assert_ne!(pin["ZIG_URL"], pin["ZIG_MIRROR_URL"]);
}

#[test]
fn the_checksum_is_a_sha256() {
    let sum = &pin()["ZIG_SHA256"];
    assert_eq!(sum.len(), 64, "{sum}");
    assert!(
        sum.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "{sum}"
    );
}
