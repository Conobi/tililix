//! `packaging/zig.env` pins the Zig that container builds download, once per
//! architecture; it must stay in the series `build.rs` accepts and keep both URLs
//! of an architecture on the same file.

use std::collections::HashMap;
use std::path::PathBuf;

/// The architectures the release builds for (Rust/kernel spelling, as in the keys).
const ARCHES: [&str; 2] = ["x86_64", "aarch64"];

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
fn every_arch_has_both_urls_on_the_same_tarball() {
    let pin = pin();
    for arch in ARCHES {
        let file = format!("zig-{arch}-linux-{}.tar.xz", pin["ZIG_VERSION"]);
        let url = &pin[&format!("ZIG_URL_{arch}")];
        let mirror = &pin[&format!("ZIG_MIRROR_URL_{arch}")];
        assert!(url.starts_with("https://ziglang.org/download/"), "{url}");
        assert!(
            url.ends_with(&format!("/{}/{file}", pin["ZIG_VERSION"])),
            "{url}"
        );
        assert!(mirror.starts_with("https://"), "{mirror}");
        assert!(mirror.ends_with(&format!("/{file}")), "{mirror}");
        assert_ne!(url, mirror);
    }
}

#[test]
fn every_checksum_is_a_distinct_sha256() {
    let pin = pin();
    let sums: Vec<&String> = ARCHES
        .iter()
        .map(|arch| &pin[&format!("ZIG_SHA256_{arch}")])
        .collect();
    for sum in &sums {
        assert_eq!(sum.len(), 64, "{sum}");
        assert!(
            sum.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "{sum}"
        );
    }
    assert_ne!(
        sums[0], sums[1],
        "two architectures cannot share one tarball"
    );
}

#[test]
fn no_key_is_left_without_an_arch_suffix() {
    let pin = pin();
    for key in ["ZIG_SHA256", "ZIG_URL", "ZIG_MIRROR_URL"] {
        assert!(
            !pin.contains_key(key),
            "{key} must be per-arch (a bare key would silently mean one of them)"
        );
    }
}
