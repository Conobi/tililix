//! The koi-and-sakura example shader: it builds under every dialect with every Tililix
//! function and its small 32-bit buffer, its first frame at fixed inputs matches a golden,
//! the pond fills a header strip and stays faint, and a bell scatters the koi. The flood fixtures differ only in the grid read; the
//! hang-check fixture builds and is never drawn.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fixture::{refresh, Fixture};
use golden_common::Image;
use shaded::{changed_fraction, dialect_caps, inline, load, settle_shader, worst_diff};
use tililix_render::gl::{GlApi, GlCaps};
use tililix_render::shader::inputs::{PaneInputs, TextTrack};
use tililix_render::shader::library::{FailureKind, ShaderId, ShaderLibrary, ShaderStatus};
use tililix_render::shader::source::ShaderSource;
use tililix_render::shader::tililix::{BufferPrecision, BufferSize, BufferSpec, TililixFunction};
use tililix_render::testing::{apis_under_test, Driver, EglHarness};
use tililix_render::types::{FrameParams, ShaderFrame, SlotId, StackEntry, StackStep};
use tililix_vt::snapshot::Snapshot;

/// `text_hash("/home/user")`: the pond's tint is fixed.
const DIRECTORY_HASH: u32 = 0xF448_83B6;
const FRAME_US: i64 = 16_667;
const START_US: i64 = 5_000_000;
/// A compiler error with the word the koi look for, and a prompt for the cursor.
const SCENE: &[u8] =
    b"$ make\r\ncc -o koi koi.c\r\nkoi.c:12: \x1b[1;31merror\x1b[0m: expected ';'\r\n$ ";

fn koi_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/shaders/koi-and-sakura.glsl")
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/shaders/tililix")
        .join(name)
}

/// Compiles `source` under `caps` into a fresh library.
fn compiled(
    gl: &tililix_render::gl::Gl,
    caps: &GlCaps,
    source: &Arc<ShaderSource>,
) -> (ShaderLibrary, ShaderId, ShaderStatus) {
    let mut lib = ShaderLibrary::new(caps);
    let id = lib.request(gl, source);
    let status = settle_shader(&mut lib, gl, id);
    (lib, id, status)
}

#[test]
fn koi_and_sakura_builds_under_every_dialect() {
    let koi = load(&koi_path());
    let layout = koi.tililix().expect("a Tililix shader");
    for f in [
        TililixFunction::BufferA,
        TililixFunction::MoveLetter,
        TililixFunction::Warp,
        TililixFunction::Background,
        TililixFunction::Cursor,
        TililixFunction::Front,
    ] {
        assert!(layout.functions.has(f), "{f:?} missing");
    }
    assert_eq!(
        layout.buffers[0],
        Some(BufferSpec {
            size: BufferSize::Fixed {
                width: 32,
                height: 32
            },
            precision: BufferPrecision::Full,
        })
    );
    assert!(layout.uses_grid, "it looks for `error` in the grid");
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        for caps in dialect_caps(api, h.gl().caps()) {
            match compiled(h.gl(), &caps, &koi).2 {
                ShaderStatus::Ready => assert!(caps.float_targets, "{api:?} {:?}", caps.version),
                ShaderStatus::Failed(f) if f.kind == FailureKind::NeedsFloatBuffers => {
                    assert!(!caps.float_targets, "{api:?} {:?}", caps.version);
                }
                other => panic!("{api:?} {:?}: {other:?}", caps.version),
            }
        }
    }
}

#[test]
fn the_flood_and_hang_check_fixtures_build_and_the_flood_pair_differs_only_in_the_grid_read() {
    let read = |name: &str| std::fs::read_to_string(fixture_path(name)).expect("fixture");
    let (grid, nogrid) = (read("flood_grid.glsl"), read("flood_nogrid.glsl"));
    let differing = grid
        .lines()
        .zip(nogrid.lines())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(grid.lines().count(), nogrid.lines().count());
    assert_eq!(differing, 2, "the description line and the grid read only");
    let sources = ["flood_grid.glsl", "flood_nogrid.glsl", "endless_loop.glsl"]
        .map(|n| load(&fixture_path(n)));
    assert!(sources[0].tililix().is_some_and(|l| l.uses_grid));
    assert!(sources[1].tililix().is_some_and(|l| !l.uses_grid));
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        for caps in dialect_caps(api, h.gl().caps()) {
            for source in &sources {
                assert_eq!(
                    compiled(h.gl(), &caps, source).2,
                    ShaderStatus::Ready,
                    "{api:?} {:?}",
                    caps.version
                );
            }
        }
    }
}

/// Pane inputs of frame `n`: a fixed directory; the bell at frame `bell` once reached.
fn inputs(n: i64, bell: Option<i64>) -> PaneInputs {
    PaneInputs {
        directory: TextTrack {
            hash: DIRECTORY_HASH,
            changed_us: Some(0),
        },
        bell_us: bell.filter(|b| *b <= n).map(|b| START_US + b * FRAME_US),
        ..PaneInputs::default()
    }
}

/// Draws frames 0..=max(keep) of `koi` over `SCENE` at 60 Hz and returns the images of the
/// frames in `keep`; `None` where the context has no float targets.
fn run(api: GlApi, koi: &Arc<ShaderSource>, bell: Option<i64>, keep: &[i64]) -> Option<Vec<Image>> {
    run_in(api, koi, bell, keep, 0).map(|(images, _)| images)
}

/// `run` in a pane with an `inset` px header strip; also the unshaded frame.
fn run_in(
    api: GlApi,
    koi: &Arc<ShaderSource>,
    bell: Option<i64>,
    keep: &[i64],
    inset: u32,
) -> Option<(Vec<Image>, Image)> {
    let mut fx = Fixture::new(api, "Fira Code", 12.0);
    if !fx.gl().caps().float_targets {
        eprintln!("{api:?}: no float targets, koi-and-sakura cannot run here");
        return None;
    }
    let mut term = fx.terminal(6, 40);
    let mut snap = Snapshot::new();
    refresh(&mut term, &mut snap, SCENE);
    let caps = fx.gl().caps().clone();
    let (lib, id, status) = compiled(fx.gl(), &caps, koi);
    assert_eq!(status, ShaderStatus::Ready, "{api:?}");
    let slot = SlotId(1);
    let steps = [StackStep {
        slot,
        program: lib.program(id).expect("ready"),
    }];
    let mut p = fx.params(&snap);
    p.cursor_visible = true;
    p.top_inset_px = inset;
    p.size_px.1 += inset;
    let last = *keep.iter().max().expect("a frame to keep");
    let mut images = Vec::new();
    for n in 0..=last {
        p.shader = Some(ShaderFrame {
            stack: vec![StackEntry { slot, shader: id }],
            anim_seq: n.unsigned_abs(),
            frame_time: Duration::from_micros((n * FRAME_US).unsigned_abs()),
            now_us: START_US + n * FRAME_US,
            inputs: inputs(n, bell),
        });
        let (_, img) = fx.draw_shaded(&snap, &p, &steps);
        if keep.contains(&n) {
            images.push(img);
        }
    }
    let (_, plain) = fx.draw(&snap, &FrameParams { shader: None, ..p });
    Some((images, plain))
}

/// The pond covers a split pane's header strip like the rest of the pane (no flat band), and
/// stays faint there: its water a few levels off the scheme's background, so text over it
/// keeps its contrast.
#[test]
fn the_pond_fills_the_header_strip_and_stays_faint() {
    for api in apis_under_test() {
        let Some((images, plain)) = run_in(api, &load(&koi_path()), None, &[0], 34) else {
            continue;
        };
        let strip = (plain.width * 34 * 4) as usize;
        let pixels = |img: &Image| img.pixels[..strip].as_chunks::<4>().0.to_vec();
        let (pond, flat) = (pixels(&images[0]), pixels(&plain));
        let off: Vec<u32> = pond
            .iter()
            .zip(&flat)
            .map(|(a, b)| (0..3).map(|c| u32::from(a[c].abs_diff(b[c]))).sum())
            .collect();
        let shaded = off.iter().filter(|&&d| d > 0).count() as f64 / off.len() as f64;
        assert!(
            shaded > 0.9,
            "{api:?}: only {shaded} of the strip shows the pond"
        );
        // The median pixel is open water: koi and petals cover little of the strip.
        let mut sorted = off.clone();
        sorted.sort_unstable();
        let median = f64::from(sorted[sorted.len() / 2]) / 3.0;
        eprintln!("{api:?}: the water is {median:.1} levels off the background");
        assert!(
            (1.0..=12.0).contains(&median),
            "{api:?}: the water is {median:.1} levels off the background"
        );
    }
}

#[test]
fn koi_and_sakura_first_frame_matches_its_golden() {
    for api in apis_under_test() {
        let Some(images) = run(api, &load(&koi_path()), None, &[0]) else {
            continue;
        };
        let tag = match api {
            GlApi::Gles30 => "es",
            GlApi::Gl33Core => "gl",
        };
        golden_common::assert_golden(
            "koi_and_sakura",
            &format!("first_frame_{tag}"),
            &images[0],
            golden_common::GL,
        );
    }
}

/// koi-and-sakura without its tab koi: only the pane koi, which buffer A swims, can answer
/// a bell.
fn pane_koi_only() -> Arc<ShaderSource> {
    let text = std::fs::read_to_string(koi_path()).expect("the koi shader");
    let tab_koi = "const int TAB_KOI = 3;";
    assert!(text.contains(tab_koi), "the tab koi count moved");
    inline(&text.replace(tab_koi, "const int TAB_KOI = 0;"))
}

/// A bell changes the pond within 0.5 s: with every koi, and with the pane koi alone (so the
/// fish buffer A swims do scatter, not only the tab koi diving).
#[test]
fn a_bell_scatters_the_koi() {
    for (what, koi) in [
        ("every koi", load(&koi_path())),
        ("pane koi only", pane_koi_only()),
    ] {
        for api in apis_under_test() {
            let (Some(calm), Some(rung)) = (
                run(api, &koi, None, &[9, 40]),
                run(api, &koi, Some(10), &[9, 40]),
            ) else {
                continue;
            };
            assert_eq!(
                worst_diff(&calm[0], &rung[0]),
                0,
                "{what}, {api:?}: same frames before the bell"
            );
            let moved = changed_fraction(&calm[1], &rung[1]);
            assert!(
                moved > 0.002,
                "{what}, {api:?}: only {moved} of the pane changed 0.5 s after the bell"
            );
        }
    }
}
