//! The koi-pond example shader: it builds under every dialect with its functions and its
//! small 32-bit buffer, its first frame at fixed inputs matches a golden, and a click rings
//! the water. The theme's layers keep the still pond near each scheme's background, short of
//! the text; a context tint pulls its colours toward the context's hue, the pond fills the
//! header strip, and its count of costly calls per pixel (KOI_COUNT_COST) stays under the
//! measured ceiling. The flood fixtures differ only in the grid read; the hang-check fixture
//! builds and is never drawn.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fixture::{refresh, Fixture};
use golden_common::Image;
use shaded::{changed_fraction, decode, dialect_caps, inline, load, settle_shader, worst_diff};
use tililix_render::gl::{GlApi, GlCaps};
use tililix_render::shader::inputs::{Click, MouseInputs, PaneInputs, TextTrack};
use tililix_render::shader::library::{FailureKind, ShaderId, ShaderLibrary, ShaderStatus};
use tililix_render::shader::source::ShaderSource;
use tililix_render::shader::tililix::{BufferPrecision, BufferSize, BufferSpec, TililixFunction};
use tililix_render::testing::{apis_under_test, Driver, EglHarness};
use tililix_render::types::{AgeInputs, FrameParams, ShaderFrame, SlotId, StackEntry, StackStep};
use tililix_vt::snapshot::Snapshot;

/// `text_hash("/home/user")`: a fixed working directory.
const DIRECTORY_HASH: u32 = 0xF448_83B6;
const FRAME_US: i64 = 16_667;
const START_US: i64 = 5_000_000;
/// A compiler error in red, and a prompt for the cursor.
const SCENE: &[u8] =
    b"$ make\r\ncc -o koi koi.c\r\nkoi.c:12: \x1b[1;31merror\x1b[0m: expected ';'\r\n$ ";

fn koi_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/shaders/koi-pond.glsl")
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
fn koi_pond_builds_under_every_dialect() {
    let koi = load(&koi_path());
    let layout = koi.tililix().expect("a Tililix shader");
    for f in [
        TililixFunction::BufferA,
        TililixFunction::Background,
        TililixFunction::Warp,
    ] {
        assert!(layout.functions.has(f), "{f:?} missing");
    }
    for f in [
        TililixFunction::MoveLetter,
        TililixFunction::Cursor,
        TililixFunction::Front,
    ] {
        assert!(!layout.functions.has(f), "{f:?} should be gone");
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
    assert!(
        layout.uses_grid,
        "the pond calms around the text it reads in the grid"
    );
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

/// A press at frame `at`, `position` pane px from the bottom-left.
#[derive(Clone, Copy)]
struct Press {
    at: i64,
    position: [f32; 2],
}

/// Pane inputs of frame `n`: a fixed directory; `press` once reached.
fn inputs(n: i64, press: Option<Press>) -> PaneInputs {
    PaneInputs {
        directory: TextTrack {
            hash: DIRECTORY_HASH,
            changed_us: Some(0),
        },
        mouse: MouseInputs {
            click: press.filter(|p| p.at <= n).map(|p| Click {
                position: p.position,
                at_us: START_US + p.at * FRAME_US,
            }),
            ..MouseInputs::default()
        },
        ..PaneInputs::default()
    }
}

/// Rows of the pane `run` draws: 480 px, tall enough for two koi loops to fit.
const RUN_ROWS: usize = 24;

/// Draws frames 0..=max(keep) of `koi` over `SCENE` in a `RUN_ROWS` × 40 pane at 60 Hz,
/// `press` given once reached, and returns the images of the frames in `keep`; `None` where
/// the context has no float targets.
fn run(
    api: GlApi,
    koi: &Arc<ShaderSource>,
    press: Option<Press>,
    keep: &[i64],
) -> Option<Vec<Image>> {
    run_in(api, koi, press, keep, 0).map(|(images, _)| images)
}

/// `run` in a pane with an `inset` px header strip; also the unshaded frame.
fn run_in(
    api: GlApi,
    koi: &Arc<ShaderSource>,
    press: Option<Press>,
    keep: &[i64],
    inset: u32,
) -> Option<(Vec<Image>, Image)> {
    let mut fx = Fixture::new(api, "Fira Code", 12.0);
    if !fx.gl().caps().float_targets {
        eprintln!("{api:?}: no float targets, koi-pond cannot run here");
        return None;
    }
    let mut term = fx.terminal(RUN_ROWS, 40);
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
            inputs: inputs(n, press),
            age: AgeInputs::default(),
        });
        let (_, img) = fx.draw_shaded(&snap, &p, &steps);
        if keep.contains(&n) {
            images.push(img);
        }
    }
    let (_, plain) = fx.draw(&snap, &FrameParams { shader: None, ..p });
    Some((images, plain))
}

#[test]
fn koi_pond_first_frame_matches_its_golden() {
    for api in apis_under_test() {
        let Some(images) = run(api, &load(&koi_path()), None, &[0]) else {
            continue;
        };
        let tag = match api {
            GlApi::Gles30 => "es",
            GlApi::Gl33Core => "gl",
        };
        golden_common::assert_golden(
            "koi_pond",
            &format!("first_frame_{tag}"),
            &images[0],
            golden_common::GL,
        );
    }
}

/// A click on the text rings the water within 0.5 s: the ring spreads from the press
/// (buffer A keeps it) and ripples the letters it crosses.
#[test]
fn a_click_rings_the_water() {
    let koi = load(&koi_path());
    let press = Press {
        at: 10,
        position: [200.0, 60.0],
    };
    for api in apis_under_test() {
        let (Some(calm), Some(rung)) = (
            run(api, &koi, None, &[9, 40]),
            run(api, &koi, Some(press), &[9, 40]),
        ) else {
            continue;
        };
        assert_eq!(
            worst_diff(&calm[0], &rung[0]),
            0,
            "{api:?}: same frames before the click"
        );
        let moved = changed_fraction(&calm[1], &rung[1]);
        eprintln!("{api:?}: {moved:.4} of the pane changed 0.5 s after the click");
        assert!(
            moved > 0.002,
            "{api:?}: only {moved} of the pane changed 0.5 s after the click"
        );
    }
}

/// A colour scheme as `data/themes/<name>.toml` gives it: sRGB bytes.
struct Scheme {
    background: [u8; 3],
    foreground: [u8; 3],
    ansi: [[u8; 3]; 16],
}

/// The ANSI keys of a theme file, in palette order.
const ANSI_KEYS: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];

/// The bundled theme `name`: its `key = "#RRGGBB"` lines (the files are that flat).
fn scheme(name: &str) -> Scheme {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/themes")
        .join(format!("{name}.toml"));
    let text = std::fs::read_to_string(&path).expect("theme file");
    let colour = |key: &str| -> [u8; 3] {
        let line = text
            .lines()
            .find(|l| l.split('=').next().map(str::trim) == Some(key))
            .unwrap_or_else(|| panic!("{name}: no `{key}`"));
        let hex = line.split('"').nth(1).expect("a quoted colour");
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex colour");
        [byte(1), byte(3), byte(5)]
    };
    Scheme {
        background: colour("background"),
        foreground: colour("foreground"),
        ansi: ANSI_KEYS.map(colour),
    }
}

/// Dark, saturated, grey, light, and light and warm: the schemes the theme's layers must suit.
const SCHEMES: [&str; 5] = [
    "aci",
    "dracula",
    "gruvbox-dark",
    "github-light",
    "solarized-light",
];

/// The floor and the water alone (no caustics, koi, rings or lily pads), undithered: what
/// most of the pane shows.
const STILL_WATER: [&str; 2] = ["KOI_LAYERS_OFF", "KOI_NO_DITHER"];

/// The shader's text, for knobs, switches and constants.
fn koi_text() -> String {
    std::fs::read_to_string(koi_path()).expect("koi-pond shader")
}

/// `text` with a `#define` line for each of `switches` (a name, or a name and a value) right
/// after its `#pragma tililix` marker, where the shader's test switches look for them.
/// Panics when the shader has no `#ifdef` for one, so a stale switch cannot silently test
/// the defaults.
fn with_defines(text: &str, switches: &[&str]) -> String {
    const MARKER: &str = "#pragma tililix\n";
    let at = text.find(MARKER).expect("the marker line") + MARKER.len();
    let mut defines = String::new();
    for switch in switches {
        let name = switch.split_whitespace().next().expect("a switch name");
        assert!(
            text.contains(&format!("#ifdef {name}\n")),
            "the shader has no `#ifdef {name}`"
        );
        defines.push_str(&format!("#define {switch}\n"));
    }
    format!("{}{defines}{}", &text[..at], &text[at..])
}

/// The value of the shader's one `const float <name> = <value>;` line.
fn shader_const(text: &str, name: &str) -> f64 {
    let line = text
        .lines()
        .find(|line| {
            let mut words = line.split_whitespace();
            words.next() == Some("const") && words.nth(1) == Some(name)
        })
        .unwrap_or_else(|| panic!("the shader has no `const float {name}`"));
    let start = line.find(" = ").expect("an initialiser") + 3;
    let end = line[start..].find(';').expect("a const line ends with ;") + start;
    line[start..end]
        .trim()
        .parse()
        .unwrap_or_else(|e| panic!("`{name}`: {e}"))
}

/// sRGB encoding of a linear value in 0..=1.
fn encode(v: f64) -> f64 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// OKLab of linear sRGB, Björn Ottosson's matrices as in the shader.
fn oklab([r, g, b]: [f64; 3]) -> [f64; 3] {
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

/// Linear sRGB of OKLab, unclamped.
fn linear_from_oklab([l, a, b]: [f64; 3]) -> [f64; 3] {
    let l3 = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m3 = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s3 = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    [
        4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
        -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
        -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3,
    ]
}

/// OKLab of sRGB bytes.
fn oklab_of(rgb: [u8; 3]) -> [f64; 3] {
    oklab(rgb.map(decode))
}

/// The sRGB bytes nearest OKLab `lab`, each channel clamped to the gamut.
fn bytes_of(lab: [f64; 3]) -> [u8; 3] {
    linear_from_oklab(lab).map(|v| (255.0 * encode(v.clamp(0.0, 1.0))).round() as u8)
}

/// OKLab L between two neighbouring 8-bit grey levels around lightness `l`: what a byte
/// read-back can add to a measured L (the harness cannot read floats back).
fn one_level(l: f64) -> f64 {
    let byte = (255.0 * encode(l.clamp(0.0, 1.0).powi(3)))
        .round()
        .clamp(0.0, 254.0) as u8;
    oklab_of([byte + 1; 3])[0] - oklab_of([byte; 3])[0]
}

/// OKLab of read-back pixels, memoised: a pond frame holds a few thousand distinct colours.
#[derive(Default)]
struct Labs(HashMap<[u8; 3], [f64; 3]>);

impl Labs {
    /// Every pixel of an opaque frame, top row first.
    fn of(&mut self, image: &Image) -> Vec<[f64; 3]> {
        image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| {
                assert_eq!(p[3], 255, "the pond panes are opaque");
                let rgb = [p[0], p[1], p[2]];
                *self.0.entry(rgb).or_insert_with(|| oklab_of(rgb))
            })
            .collect()
    }
}

/// Hue of OKLab `(a, b)`, degrees in 0..360.
fn hue(a: f64, b: f64) -> f64 {
    b.atan2(a).to_degrees().rem_euclid(360.0)
}

/// The signed shorter arc from hue `from` to hue `to`, degrees in (-180, 180].
fn arc(from: f64, to: f64) -> f64 {
    let d = (to - from).rem_euclid(360.0);
    if d > 180.0 {
        d - 360.0
    } else {
        d
    }
}

/// The mean OKLab L of a frame's pixels.
fn mean_l(labs: &[[f64; 3]]) -> f64 {
    labs.iter().map(|c| c[0]).sum::<f64>() / labs.len() as f64
}

/// The pond tests' pane, in cells of 12 pt Fira Code (10 × 20 px): 800 × 500 px.
const POND_ROWS: usize = 25;
const POND_COLS: usize = 80;

/// A pane drawing one shader with a scheme's colours, frame after frame. The library is
/// kept (and dropped first) because the steps name its programs.
struct PondPane {
    _lib: ShaderLibrary,
    fx: Fixture,
    snap: Snapshot,
    id: ShaderId,
    steps: [StackStep; 1],
    params: FrameParams,
    context: [f32; 4],
}

impl PondPane {
    /// `koi` in a `rows` × `cols` pane over `scene` (the cursor shows when there is text),
    /// `scheme`'s colours with `drawn` as the pane background (a tint when it differs from
    /// the scheme's), `inset` px of header strip on top. `None` without float targets.
    fn new(
        api: GlApi,
        koi: &Arc<ShaderSource>,
        scheme: &Scheme,
        drawn: [u8; 3],
        (rows, cols): (usize, usize),
        scene: &[u8],
        inset: u32,
    ) -> Option<Self> {
        let fx = Fixture::new(api, "Fira Code", 12.0);
        if !fx.gl().caps().float_targets {
            eprintln!("{api:?}: no float targets, koi-pond cannot run here");
            return None;
        }
        let mut term = fx.terminal(rows, cols);
        let t = |c: [u8; 3]| (c[0], c[1], c[2]);
        let palette: Vec<_> = scheme.ansi.iter().map(|&c| t(c)).collect();
        term.set_default_colors(t(scheme.foreground), t(scheme.background), None, &palette);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, scene);
        let caps = fx.gl().caps().clone();
        let (lib, id, status) = compiled(fx.gl(), &caps, koi);
        assert_eq!(status, ShaderStatus::Ready, "{api:?}");
        let steps = [StackStep {
            slot: SlotId(1),
            program: lib.program(id).expect("ready"),
        }];
        let mut params = fx.params(&snap);
        params.cursor_visible = !scene.is_empty();
        params.background.rgb = drawn;
        params.top_inset_px = inset;
        params.size_px.1 += inset;
        Some(Self {
            _lib: lib,
            fx,
            snap,
            id,
            steps,
            params,
            context: [0.0; 4],
        })
    }

    /// The pond tests' pane: `POND_ROWS` × `POND_COLS`, no text, no header strip, GL 3.3.
    fn pond(koi: &Arc<ShaderSource>, scheme: &Scheme, drawn: [u8; 3]) -> Self {
        let pane = Self::new(
            GlApi::Gl33Core,
            koi,
            scheme,
            drawn,
            (POND_ROWS, POND_COLS),
            b"",
            0,
        )
        .expect("GL 3.3 on llvmpipe has float targets");
        assert_eq!(
            pane.fx.metrics.height, 20,
            "12 pt Fira Code at 96 dpi should give 20 px cells"
        );
        pane
    }

    /// The pane with context colour `rgb` (raw sRGB, as Tililix resolves it), or none: what
    /// `tililixPaneContextColor` carries, alpha 1 with a context and 0 without.
    fn with_context(mut self, rgb: Option<[u8; 3]>) -> Self {
        self.context = rgb.map_or([0.0; 4], |[r, g, b]| {
            [
                f32::from(r) / 255.0,
                f32::from(g) / 255.0,
                f32::from(b) / 255.0,
                1.0,
            ]
        });
        self
    }

    /// Frame `n` at 60 Hz from a fixed start, read back.
    fn draw(&mut self, n: i64) -> Image {
        self.params.shader = Some(ShaderFrame {
            stack: vec![StackEntry {
                slot: self.steps[0].slot,
                shader: self.id,
            }],
            anim_seq: n.unsigned_abs(),
            frame_time: Duration::from_micros((n * FRAME_US).unsigned_abs()),
            now_us: START_US + n * FRAME_US,
            inputs: PaneInputs {
                pane_context: self.context,
                ..inputs(n, None)
            },
            age: AgeInputs::default(),
        });
        self.fx.draw_shaded(&self.snap, &self.params, &self.steps).1
    }

    /// The same pane without the shader.
    fn plain(&mut self) -> Image {
        let params = FrameParams {
            shader: None,
            ..self.params.clone()
        };
        self.fx.draw(&self.snap, &params).1
    }
}

/// The theme's layers keep the still pond (floor and water alone, as most of the pane shows
/// them) on the background's side of the text on every scheme: no pixel's OKLab L reaches the
/// text's, and the mean lies within MEAN_L_GAP of the background's. On a dark background the
/// dark stack (difference, then screen with the background) only lightens: no channel falls
/// under the background's.
#[test]
fn the_theme_keeps_the_pond_near_the_background() {
    let text = koi_text();
    let dark_below = shader_const(&text, "THEME_LIGHT_LOW");
    let koi = inline(&with_defines(&text, &STILL_WATER));
    let mut labs = Labs::default();
    for name in SCHEMES {
        let s = scheme(name);
        let (lbg, lfg) = (oklab_of(s.background)[0], oklab_of(s.foreground)[0]);
        let image = PondPane::pond(&koi, &s, s.background).draw(0);
        let frame = labs.of(&image);
        let mean = mean_l(&frame);
        let furthest = frame.iter().map(|c| (c[0] - lbg).abs()).fold(0.0, f64::max);
        let darkest = image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| (0..3).map(move |c| i32::from(p[c]) - i32::from(s.background[c])))
            .min()
            .expect("pixels");
        eprintln!(
            "{name}: background L {lbg:.4}, text L {lfg:.4}; pond mean L {mean:.4}, at most \
             {furthest:.4} off; a channel {darkest} levels from the background's at least"
        );
        assert!(
            (mean - lbg).abs() <= MEAN_L_GAP,
            "{name}: mean L {mean:.4}, background {lbg:.4}"
        );
        assert!(
            furthest < (lfg - lbg).abs(),
            "{name}: a pixel {furthest:.4} off the background, the text {:.4}",
            (lfg - lbg).abs()
        );
        if lbg < dark_below {
            assert!(
                darkest >= 0,
                "{name}: a channel {darkest} levels under the background"
            );
        }
    }
}

/// How far the still pond's mean OKLab L may lie from the background's: the light schemes'
/// 0.283, measured, plus 10 %.
const MEAN_L_GAP: f64 = 0.31;

/// Tililix's red context colour, raw sRGB as `tililixPaneContextColor` carries it. Its OKLab
/// hue (29°) is the hue the pond's tint pulls toward.
const RED_CONTEXT: [u8; 3] = [0xFF, 0x00, 0x00];

/// aci tinted toward `RED_CONTEXT`, standing in for a root or ssh pane. Tililix computes the
/// tint in HCT (`tililix_core::context::tinted_background`, out of this crate's reach); this
/// is an OKLCH approximation of a strong (0.6) tint: lightness +0.03, chroma 0.05, red's hue.
const ACI_RED: [u8; 3] = [0x33, 0x15, 0x11];

/// The unit OKLab (a, b) of colour `rgb`'s hue.
fn hue_direction(rgb: [u8; 3]) -> [f64; 2] {
    let [_, a, b] = oklab_of(rgb);
    let chroma = a.hypot(b);
    [a / chroma, b / chroma]
}

/// `background` moved by `m` in OKLab (a, b) toward `toward`'s hue, lightness kept: a tint
/// of strength `m`, to the nearest sRGB bytes.
fn tinted(background: [u8; 3], toward: [u8; 3], m: f64) -> [u8; 3] {
    let [l, a, b] = oklab_of(background);
    let [da, db] = hue_direction(toward);
    bytes_of([l, a + m * da, b + m * db])
}

/// OKLab chroma under which a pixel reads as grey: "mud", where a tint cancels a colour
/// instead of colouring it.
const MUD_CHROMA: f64 = 0.015;

/// What the tint test reads of a frame's colour: the mean OKLab (a, b), the share of mud
/// pixels (chroma under `MUD_CHROMA`), and the texture's colour variation, the RMS distance
/// of each pixel's (a, b) from that mean.
struct Tinting {
    mean_ab: [f64; 2],
    mud: f64,
    texture: f64,
}

/// The `Tinting` of a frame's OKLab pixels.
fn tinting(labs: &[[f64; 3]]) -> Tinting {
    let n = labs.len() as f64;
    let a = labs.iter().map(|c| c[1]).sum::<f64>() / n;
    let b = labs.iter().map(|c| c[2]).sum::<f64>() / n;
    let mud = labs
        .iter()
        .filter(|c| c[1].hypot(c[2]) < MUD_CHROMA)
        .count() as f64
        / n;
    let spread = labs
        .iter()
        .map(|c| (c[1] - a).powi(2) + (c[2] - b).powi(2))
        .sum::<f64>()
        / n;
    Tinting {
        mean_ab: [a, b],
        mud,
        texture: spread.sqrt(),
    }
}

/// A strong red context tint pulls the pond's colour toward red: the frame-mean (a, b) moves
/// at least TINT_PULL along the tint's hue and ends within 30° of it, mud rises by at most 5
/// points, the colour texture keeps at least 0.65 of its RMS, and the mean lightness stays
/// within TINT_L_DRIFT (and a level) of the untinted pond's, since the tint turns the water's
/// hue and keeps its lightness. A faint tint moves the mean less.
#[test]
fn a_context_tint_pulls_the_pond_toward_its_hue() {
    let s = scheme("aci");
    let d = hue_direction(RED_CONTEXT);
    let toward = hue(d[0], d[1]);
    let faint_bg = tinted(s.background, RED_CONTEXT, 0.01);
    // The palette's steps flatten the texture and the lightness this weighs; it is the
    // theme's tint under test, not the pixel art.
    let koi = inline(&with_defines(
        &koi_text(),
        &[STILL_WATER[0], STILL_WATER[1], "KOI_NO_PALETTE"],
    ));
    let mut labs = Labs::default();
    let mut frame = |drawn: [u8; 3], context: Option<[u8; 3]>| {
        labs.of(&PondPane::pond(&koi, &s, drawn)
            .with_context(context)
            .draw(0))
    };
    let plain_labs = frame(s.background, None);
    let red_labs = frame(ACI_RED, Some(RED_CONTEXT));
    let faint = tinting(&frame(faint_bg, Some(RED_CONTEXT)));
    let (plain, red) = (tinting(&plain_labs), tinting(&red_labs));
    let along = |t: &Tinting| {
        (t.mean_ab[0] - plain.mean_ab[0]) * d[0] + (t.mean_ab[1] - plain.mean_ab[1]) * d[1]
    };
    let off = arc(toward, hue(red.mean_ab[0], red.mean_ab[1])).abs();
    let (plain_l, red_l) = (mean_l(&plain_labs), mean_l(&red_labs));
    eprintln!(
        "tint hue {toward:.1}: the mean moves {:.4} along it ({:.4} faint) and ends {off:.1} \
         off it; mud {:.1} -> {:.1} %; texture {:.4} -> {:.4} ({:.2}x); mean L {plain_l:.4} \
         -> {red_l:.4}",
        along(&red),
        along(&faint),
        100.0 * plain.mud,
        100.0 * red.mud,
        plain.texture,
        red.texture,
        red.texture / plain.texture,
    );
    assert!(
        (red_l - plain_l).abs() <= TINT_L_DRIFT + one_level(plain_l),
        "mean L {plain_l:.4} untinted, {red_l:.4} tinted"
    );
    assert!(
        along(&red) >= TINT_PULL,
        "the mean moved {:.4} along the tint",
        along(&red)
    );
    assert!(off <= 30.0, "the mean's hue ends {off:.1}° from the tint's");
    assert!(
        red.mud - plain.mud <= 0.05,
        "mud {:.3} -> {:.3}",
        plain.mud,
        red.mud
    );
    assert!(
        red.texture >= 0.65 * plain.texture,
        "texture {:.4} -> {:.4}",
        plain.texture,
        red.texture
    );
    assert!(
        along(&faint) < along(&red),
        "a faint tint moved the mean {:.4}, a strong one {:.4}",
        along(&faint),
        along(&red)
    );
}

/// How far the tint may move the mean lightness, less a level: 0.0121 measured at full
/// resolution, 0.0150 with the pond in blocks, which read the floor at a coarser mip level.
const TINT_L_DRIFT: f64 = 0.013;

/// The least the strong tint moves the frame-mean (a, b) along its hue.
const TINT_PULL: f64 = 0.03;

/// The pond covers a split pane's header strip like the rest of the pane: no flat band.
#[test]
fn the_pond_fills_the_header_strip() {
    const INSET: u32 = 34;
    let koi = inline(&with_defines(&koi_text(), &["KOI_NO_DITHER"]));
    for api in apis_under_test() {
        for name in SCHEMES {
            let s = scheme(name);
            let Some(mut pane) = PondPane::new(api, &koi, &s, s.background, (6, 40), SCENE, INSET)
            else {
                continue;
            };
            let (shaded, plain) = (pane.draw(0), pane.plain());
            let strip = (plain.width * INSET * 4) as usize;
            let differs = shaded.pixels[..strip]
                .as_chunks::<4>()
                .0
                .iter()
                .zip(plain.pixels[..strip].as_chunks::<4>().0)
                .filter(|(a, b)| a[..3] != b[..3])
                .count() as f64
                / f64::from(plain.width * INSET);
            eprintln!(
                "{api:?} {name}: {:.0} % of the strip shaded",
                100.0 * differs
            );
            assert!(
                differs > 0.9,
                "{api:?} {name}: only {differs:.2} of the strip shaded"
            );
        }
    }
}

/// Each pixel's count of costly calls (texture reads, Voronoi seeds, value noise, gamut
/// clips, koi, lily pad and lily draws, OKLab conversions) as the KOI_COUNT_COST build
/// paints it: red the count's low byte, green its high byte, blue 0.
fn cost_counts(image: &Image) -> Vec<u32> {
    image
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            assert_eq!(p[2], 0, "a cost pixel has no blue");
            u32::from(p[0]) + 256 * u32::from(p[1])
        })
        .collect()
}

/// The pond's cost per pixel, measured with the koi's rings and the lily pads, plus 10 %.
const COST_MEAN_CEILING: f64 = 96.4;
const COST_MAX_CEILING: u32 = 129;

/// The pond's first frame on aci, every layer on, costs no more per pixel than measured.
#[test]
fn the_pond_costs_no_more_than_measured() {
    let text = koi_text();
    let koi = inline(&with_defines(&text, &["KOI_COUNT_COST"]));
    let s = scheme("aci");
    let counts = cost_counts(&PondPane::pond(&koi, &s, s.background).draw(0));
    let mean = f64::from(counts.iter().sum::<u32>()) / counts.len() as f64;
    let max = counts.iter().copied().max().expect("pixels");
    let min = counts.iter().copied().min().expect("pixels");
    eprintln!("cost per pixel: mean {mean:.1}, max {max}, min {min}");
    assert!(
        min >= 4,
        "every pixel reads the floor three times and converts it to OKLab, not {min} calls"
    );
    assert!(
        mean <= COST_MEAN_CEILING,
        "mean {mean:.1} calls a pixel, ceiling {COST_MEAN_CEILING}"
    );
    assert!(
        max <= COST_MAX_CEILING,
        "{max} calls on a pixel, ceiling {COST_MAX_CEILING}"
    );
}
