//! Golden-image comparison for renderer tests: PNG goldens under `tests/goldens/<lane>/`,
//! per-channel tolerance, failure images under `<target>/golden-failures/<lane>/`.
//! `TILILIX_UPDATE_GOLDENS=1` writes each golden on its first call in the process and
//! compares on later calls (set only by `scripts/render-goldens.sh`).

#![allow(dead_code)] // each including test uses a subset

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Top-down pixels, no row padding; `channels` = 1 (gray8 coverage) or 4 (RGBA8 as read
/// back, premultiplied for GL output).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub channels: u8,
    pub pixels: Vec<u8>,
}

/// A pixel is bad when a channel differs by more than `per_channel`; the image fails when
/// bad pixels exceed `max_bad_fraction` of all pixels or any channel differs by more than
/// `hard_limit`.
#[derive(Debug, Clone, Copy)]
pub struct Tolerance {
    pub per_channel: u8,
    pub max_bad_fraction: f64,
    pub hard_limit: u8,
}

/// Sprites: every byte equal.
pub const EXACT: Tolerance = Tolerance {
    per_channel: 0,
    max_bad_fraction: 0.0,
    hard_limit: 0,
};
/// Font rasters.
pub const RASTER: Tolerance = Tolerance {
    per_channel: 8,
    max_bad_fraction: 0.005,
    hard_limit: 64,
};
/// GL frames on llvmpipe, both APIs.
pub const GL: Tolerance = Tolerance {
    per_channel: 2,
    max_bad_fraction: 0.001,
    hard_limit: 48,
};

/// "WxHxC" of an image.
fn shape(image: &Image) -> String {
    format!("{}x{}x{}", image.width, image.height, image.channels)
}

/// Shapes and buffer lengths agree and the channel count is 1 or 4.
fn same_shape(expected: &Image, actual: &Image) -> bool {
    let len = actual.width as usize * actual.height as usize * usize::from(actual.channels);
    shape(expected) == shape(actual)
        && matches!(actual.channels, 1 | 4)
        && expected.pixels.len() == len
        && actual.pixels.len() == len
}

/// Largest channel difference of each pixel; `same_shape` must hold.
fn pixel_diffs(expected: &Image, actual: &Image) -> Vec<u8> {
    let channels = usize::from(actual.channels);
    expected
        .pixels
        .chunks_exact(channels)
        .zip(actual.pixels.chunks_exact(channels))
        .map(|(e, a)| {
            e.iter()
                .zip(a)
                .map(|(x, y)| x.abs_diff(*y))
                .max()
                .unwrap_or(0)
        })
        .collect()
}

/// `Err` with the reason when `actual` is not within `tol` of `expected`.
pub fn compare(expected: &Image, actual: &Image, tol: Tolerance) -> Result<(), String> {
    if !same_shape(expected, actual) {
        return Err(format!(
            "shape {} ({} bytes) differs from the golden {} ({} bytes)",
            shape(actual),
            actual.pixels.len(),
            shape(expected),
            expected.pixels.len()
        ));
    }
    let diffs = pixel_diffs(expected, actual);
    let worst = diffs.iter().copied().max().unwrap_or(0);
    let bad = diffs.iter().filter(|&&d| d > tol.per_channel).count();
    let fraction = bad as f64 / diffs.len().max(1) as f64;
    if worst <= tol.hard_limit && fraction <= tol.max_bad_fraction {
        return Ok(());
    }
    Err(format!(
        "{bad} bad pixels ({:.3} %), worst channel diff {worst}",
        fraction * 100.0
    ))
}

/// Gray image: black where equal, at least 64 where any channel differs.
fn diff_image(expected: &Image, actual: &Image) -> Option<Image> {
    same_shape(expected, actual).then(|| Image {
        width: actual.width,
        height: actual.height,
        channels: 1,
        pixels: pixel_diffs(expected, actual)
            .into_iter()
            .map(|d| {
                if d == 0 {
                    0
                } else {
                    d.saturating_mul(4).max(64)
                }
            })
            .collect(),
    })
}

/// Reads an 8-bit gray or RGBA PNG.
pub fn read_png(path: &Path) -> Image {
    let file = File::open(path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut reader = png::Decoder::new(BufReader::new(file))
        .read_info()
        .unwrap_or_else(|e| panic!("png header of {}: {e}", path.display()));
    let mut pixels = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut pixels)
        .unwrap_or_else(|e| panic!("png data of {}: {e}", path.display()));
    assert_eq!(info.bit_depth, png::BitDepth::Eight, "{}", path.display());
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::Rgba => 4,
        other => panic!("{} has colour type {other:?}", path.display()),
    };
    pixels.truncate(info.buffer_size());
    Image {
        width: info.width,
        height: info.height,
        channels,
        pixels,
    }
}

/// Writes an 8-bit gray or RGBA PNG, creating its directory.
pub fn write_png(path: &Path, image: &Image) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("mkdir {}: {e}", dir.display()));
    }
    let file = File::create(path).unwrap_or_else(|e| panic!("create {}: {e}", path.display()));
    let mut encoder = png::Encoder::new(BufWriter::new(file), image.width, image.height);
    encoder.set_color(match image.channels {
        1 => png::ColorType::Grayscale,
        4 => png::ColorType::Rgba,
        n => panic!("cannot write a {n}-channel PNG"),
    });
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(&image.pixels).expect("png data");
}

/// `tests/goldens/<lane>/<name>.png` of the render crate.
pub fn golden_path(lane: &str, name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/goldens")
        .join(lane)
        .join(format!("{name}.png"))
}

/// `$CARGO_TARGET_DIR/golden-failures/<lane>`, else the workspace's `target/`.
pub fn failure_dir(lane: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    target.join("golden-failures").join(lane)
}

/// True the first time (lane, name) is claimed in this process: that call writes the golden.
pub fn claim_update(lane: &str, name: &str) -> bool {
    static CLAIMED: OnceLock<Mutex<HashSet<(String, String)>>> = OnceLock::new();
    CLAIMED
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert((lane.to_owned(), name.to_owned()))
}

/// Lane and golden names are `[a-z0-9_]`, so they never leave the goldens directory.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Compares with tests/goldens/<lane>/<name>.png; on failure writes `<name>.actual.png` and
/// `<name>.diff.png` under `failure_dir(lane)` and panics. With TILILIX_UPDATE_GOLDENS=1 it
/// writes the golden on the first call for (lane, name) in the process and compares on later
/// calls, so the GLES run writes and the GL 3.3 run checks.
pub fn assert_golden(lane: &str, name: &str, actual: &Image, tol: Tolerance) {
    assert!(
        plain(lane) && plain(name),
        "golden names are [a-z0-9_]: {lane}/{name}"
    );
    let golden = golden_path(lane, name);
    let updating = std::env::var_os("TILILIX_UPDATE_GOLDENS").is_some_and(|v| v == "1");
    if updating && claim_update(lane, name) {
        write_png(&golden, actual);
        return;
    }
    assert!(
        golden.is_file(),
        "missing golden {}; generate it with scripts/render-goldens.sh {name}",
        golden.display()
    );
    let expected = read_png(&golden);
    if let Err(reason) = compare(&expected, actual, tol) {
        let dir = failure_dir(lane);
        write_png(&dir.join(format!("{name}.actual.png")), actual);
        if let Some(diff) = diff_image(&expected, actual) {
            write_png(&dir.join(format!("{name}.diff.png")), &diff);
        }
        panic!("golden {lane}/{name}: {reason}; see {}", dir.display());
    }
}
