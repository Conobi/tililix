//! Self-tests of the golden-image helpers every renderer image test relies on.

mod golden_common;

use golden_common::{
    assert_golden, claim_update, compare, failure_dir, read_png, write_png, Image, Tolerance,
    EXACT, GL, RASTER,
};

/// 4×4 gray checker; the committed `selftest/checker` golden.
fn checker() -> Image {
    let pixels = (0..16)
        .map(|i| if (i / 4 + i % 4) % 2 == 0 { 0 } else { 255 })
        .collect();
    Image {
        width: 4,
        height: 4,
        channels: 1,
        pixels,
    }
}

fn updating() -> bool {
    std::env::var_os("TILILIX_UPDATE_GOLDENS").is_some_and(|v| v == "1")
}

#[test]
fn identical_images_match_exactly() {
    assert_eq!(compare(&checker(), &checker(), EXACT), Ok(()));
}

#[test]
fn a_shape_change_is_a_mismatch() {
    let mut wide = checker();
    wide.width = 8;
    wide.pixels.extend([0; 16]);
    let reason = compare(&checker(), &wide, RASTER).expect_err("mismatch");
    assert!(reason.contains("4x4x1"), "{reason}");
}

#[test]
fn per_channel_tolerance_and_bad_fraction() {
    let base = Image {
        width: 10,
        height: 10,
        channels: 4,
        pixels: vec![100; 400],
    };
    let mut near = base.clone();
    near.pixels[0] = 102;
    assert_eq!(compare(&base, &near, GL), Ok(()), "within 2 per channel");
    let mut off = base.clone();
    off.pixels[0] = 103;
    assert!(
        compare(&base, &off, GL).is_err(),
        "1 % of pixels bad > 0.1 %"
    );
    let looser = Tolerance {
        max_bad_fraction: 0.01,
        ..GL
    };
    assert_eq!(compare(&base, &off, looser), Ok(()), "1 % ≤ 1 %");
}

#[test]
fn the_hard_limit_fails_a_single_pixel() {
    let base = Image {
        width: 100,
        height: 100,
        channels: 1,
        pixels: vec![0; 10_000],
    };
    let mut spike = base.clone();
    spike.pixels[5] = 65;
    let reason = compare(&base, &spike, RASTER).expect_err("over the hard limit");
    assert!(reason.contains("worst channel diff 65"), "{reason}");
}

#[test]
fn png_round_trip_keeps_gray_and_rgba() {
    let dir = std::env::temp_dir().join(format!("tililix-golden-selftest-{}", std::process::id()));
    let rgba = Image {
        width: 2,
        height: 1,
        channels: 4,
        pixels: vec![1, 2, 3, 4, 250, 251, 252, 253],
    };
    for image in [checker(), rgba] {
        let path = dir.join(format!("{}.png", image.channels));
        write_png(&path, &image);
        assert_eq!(read_png(&path), image);
    }
    std::fs::remove_dir_all(&dir).expect("remove the temporary directory");
}

/// In update mode the first call per (lane, name) writes, later calls compare, so one
/// image test looping over two GL APIs writes with the first and checks with the second.
#[test]
fn update_mode_claims_each_golden_once_per_process() {
    assert!(claim_update("selftest", "claim_probe"));
    assert!(!claim_update("selftest", "claim_probe"));
    assert!(claim_update("selftest", "claim_probe_other"));
}

#[test]
fn selftest_golden_matches_the_committed_file() {
    assert_golden("selftest", "checker", &checker(), EXACT);
}

#[test]
fn selftest_golden_mismatch_panics_and_writes_failure_images() {
    if updating() {
        return; // an update run must never write this image as the golden
    }
    let failures = failure_dir("selftest");
    for stale in ["checker.actual.png", "checker.diff.png"] {
        let _ = std::fs::remove_file(failures.join(stale)); // absent is fine
    }
    let mut inverted = checker();
    inverted.pixels.iter_mut().for_each(|p| *p = 255 - *p);
    let result =
        std::panic::catch_unwind(|| assert_golden("selftest", "checker", &inverted, EXACT));
    assert!(result.is_err(), "a mismatch fails the test");
    assert!(failures.join("checker.actual.png").is_file());
    assert!(failures.join("checker.diff.png").is_file());
}
