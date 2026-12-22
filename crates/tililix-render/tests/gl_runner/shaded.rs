//! Helpers of the shader tests: corpus paths, inline shaders, shader lists over the
//! per-shader library (`Chain`), waiting for compiles, caps variants, the scenes, image
//! comparisons and per-API goldens. Included next to `fixture`.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tililix_render::compat::testing::Term;
use tililix_render::compat::Snapshot;
use tililix_render::gl::{Gl, GlApi, GlCaps};
use tililix_render::shader::dialect::ShaderExtensions;
use tililix_render::shader::inputs::PaneInputs;
use tililix_render::shader::library::{ShaderId, ShaderLibrary, ShaderStatus};
use tililix_render::shader::source::{validate, ShaderSource};
use tililix_render::types::{AgeInputs, ShaderFrame, SlotId, StackEntry, StackStep};

use crate::fixture::{refresh, Fixture, KITTY_LAYERS};
use crate::golden_common::{self, Image};

/// Samples the scene where it is drawn: the frame must equal the unshaded one.
pub const PASSTHROUGH: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = texture(iChannel0, fragCoord / iResolution.xy);
}
";
/// Opaque red below the pane's middle, opaque blue above (y up).
pub const HALVES: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = fragCoord.y < iResolution.y * 0.5 ? vec4(1.0, 0.0, 0.0, 1.0) : vec4(0.0, 0.0, 1.0, 1.0);
}
";
/// The previous pass with red and blue swapped.
pub const SWAP_RB: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec4 c = texture(iChannel0, fragCoord / iResolution.xy);
    fragColor = vec4(c.b, c.g, c.r, c.a);
}
";
/// Red = fract(iTime): moves with pane time only.
pub const TIME_RED: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = vec4(fract(iTime), 0.0, 0.0, 1.0);
}
";
/// iFrame / 255, iTime / 10, iResolution.y / 1000 in linear red, green, blue.
pub const FEED: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = vec4(float(iFrame) / 255.0, iTime / 10.0, iResolution.y / 1000.0, 1.0);
}
";
/// White inside the rectangle `iCurrentCursor` describes (top-left corner, y up), black outside.
pub const CURSOR_BOX: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec4 c = iCurrentCursor;
    bool inside = fragCoord.x >= c.x && fragCoord.x < c.x + c.z
        && fragCoord.y <= c.y && fragCoord.y > c.y - c.w;
    fragColor = inside ? vec4(1.0) : vec4(0.0, 0.0, 0.0, 1.0);
}
";
/// Compiles nowhere: an undeclared identifier.
pub const BROKEN: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = vec4(undeclared_name);
}
";

/// Coloured words, a background run, a second and a third line; cursor after `three`.
pub const SCENE_BYTES: &[u8] =
    b"\x1b[1;31mred\x1b[0m \x1b[32mgreen\x1b[0m \x1b[44;97m blue \x1b[0m\r\nline two\r\n\x1b[33mthree\x1b[0m";

/// `tests/shaders/`, the vendored corpus.
pub fn corpus_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/shaders")
}

/// The corpus file named `name`, at any depth under `tests/shaders/`.
pub fn corpus_path(name: &str) -> PathBuf {
    find(&corpus_dir(), name).unwrap_or_else(|| panic!("{name} is not in the corpus"))
}

/// Depth-first search of `dir` for a file called `name`.
fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(hit) = find(&path, name) {
                return Some(hit);
            }
        } else if path.file_name().is_some_and(|f| f == name) {
            return Some(path);
        }
    }
    None
}

/// Ghostty's own test shaders, read from the submodule.
pub fn ghostty_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../tililix-vt/ghostty/src/renderer/shaders")
        .join(name)
}

/// The validated source at `path`.
pub fn load(path: &Path) -> Arc<ShaderSource> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    Arc::new(validate(bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
}

/// The validated corpus file `name`.
pub fn corpus(name: &str) -> Arc<ShaderSource> {
    load(&corpus_path(name))
}

/// A validated inline shader.
pub fn inline(text: &str) -> Arc<ShaderSource> {
    Arc::new(validate(text.as_bytes().to_vec()).expect("valid inline shader"))
}

/// `caps` with parallel compile off: without a worker, `request_chain` compiles and links at once.
pub fn without_parallel(caps: &GlCaps) -> GlCaps {
    GlCaps {
        shader_extensions: ShaderExtensions {
            parallel_compile: false,
            ..caps.shader_extensions
        },
        ..caps.clone()
    }
}

/// `caps` claiming `version`: a lower dialect on the same context.
pub fn at_version(caps: &GlCaps, version: (u32, u32)) -> GlCaps {
    GlCaps {
        version,
        ..caps.clone()
    }
}

/// Shaders requested together, in order, each with its own pane slot: the unit the shader
/// tests stack and render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain {
    pub shaders: Vec<ShaderId>,
    pub slots: Vec<SlotId>,
}

/// A `Chain`'s state as one: the first failing shader (its index, its log), else compiling
/// until every shader is ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainStatus {
    Compiling,
    Ready,
    Failed { file: usize, log: Vec<String> },
}

/// A slot id no other call of this process returned.
pub fn fresh_slot() -> SlotId {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    SlotId(NEXT.fetch_add(1, Ordering::Relaxed))
}

/// Requests every source (one reference each) with a fresh slot per entry.
pub fn request_chain(lib: &mut ShaderLibrary, gl: &Gl, sources: &[Arc<ShaderSource>]) -> Chain {
    Chain {
        shaders: sources
            .iter()
            .map(|source| lib.request(gl, source))
            .collect(),
        slots: sources.iter().map(|_| fresh_slot()).collect(),
    }
}

/// Drops the chain's references.
pub fn release_chain(lib: &mut ShaderLibrary, gl: &Gl, chain: &Chain) {
    for shader in &chain.shaders {
        lib.release(gl, *shader);
    }
}

/// `hold_compiling` on every shader of the chain.
pub fn hold_chain(lib: &mut ShaderLibrary, chain: &Chain, hold: bool) {
    for shader in &chain.shaders {
        lib.hold_compiling(*shader, hold);
    }
}

/// The chain's state as one (`ChainStatus`).
pub fn chain_status(lib: &ShaderLibrary, chain: &Chain) -> ChainStatus {
    let mut compiling = false;
    for (file, shader) in chain.shaders.iter().enumerate() {
        match lib.status(*shader) {
            ShaderStatus::Failed(failure) => {
                return ChainStatus::Failed {
                    file,
                    log: failure.log,
                }
            }
            ShaderStatus::Compiling => compiling = true,
            ShaderStatus::Ready => {}
        }
    }
    if compiling {
        ChainStatus::Compiling
    } else {
        ChainStatus::Ready
    }
}

/// The steps a pane renders the chain with; None until every shader is ready.
pub fn steps(lib: &ShaderLibrary, chain: &Chain) -> Option<Vec<StackStep>> {
    chain
        .slots
        .iter()
        .zip(&chain.shaders)
        .map(|(slot, shader)| {
            lib.program(*shader).map(|program| StackStep {
                slot: *slot,
                program,
            })
        })
        .collect()
}

/// Polls until `shader` leaves `Compiling`, as the app's poll timer would; fails the test
/// with the status after 5 min, a hang guard only: with a cold Mesa cache, koi-pond's tests
/// running side by side on llvmpipe take over 30 s each.
pub fn settle_shader(lib: &mut ShaderLibrary, gl: &Gl, shader: ShaderId) -> ShaderStatus {
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        lib.poll(gl);
        let status = lib.status(shader);
        if status != ShaderStatus::Compiling {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "shader {shader:?} still {status:?} after 5 min"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Settles every shader of the chain, then its state as one.
pub fn settle(lib: &mut ShaderLibrary, gl: &Gl, chain: &Chain) -> ChainStatus {
    for shader in &chain.shaders {
        settle_shader(lib, gl, *shader);
    }
    chain_status(lib, chain)
}

/// A library on `fx`'s context holding the ready chain of `sources`.
pub fn library_with(fx: &Fixture, sources: &[Arc<ShaderSource>]) -> (ShaderLibrary, Chain) {
    let mut lib = ShaderLibrary::new(fx.gl().caps());
    let chain = request_chain(&mut lib, fx.gl(), sources);
    let status = settle(&mut lib, fx.gl(), &chain);
    assert_eq!(status, ChainStatus::Ready, "{:?}", fx.api);
    (lib, chain)
}

/// The shader half of a frame: `chain`'s entries at animation step `seq`, pane time and
/// instant `ms` milliseconds, default inputs.
pub fn at(chain: &Chain, seq: u64, ms: u64) -> Option<ShaderFrame> {
    Some(ShaderFrame {
        stack: chain
            .slots
            .iter()
            .zip(&chain.shaders)
            .map(|(slot, shader)| StackEntry {
                slot: *slot,
                shader: *shader,
            })
            .collect(),
        anim_seq: seq,
        frame_time: Duration::from_millis(ms),
        now_us: i64::try_from(ms).unwrap_or(i64::MAX).saturating_mul(1_000),
        inputs: PaneInputs::default(),
        age: AgeInputs::default(),
    })
}

/// `SCENE_BYTES` on 3 × 20 cells of Fira Code 12 pt.
pub fn scene(api: GlApi) -> (Fixture, Term, Snapshot) {
    let fx = Fixture::new(api, "Fira Code", 12.0);
    let mut term = fx.terminal(3, 20);
    let mut snap = Snapshot::new();
    refresh(&mut term, &mut snap, SCENE_BYTES);
    (fx, term, snap)
}

/// `scene` plus Kitty images in all three layers and a selection: everything a pass samples.
pub fn rich_scene(api: GlApi) -> (Fixture, Term, Snapshot) {
    let fx = Fixture::new(api, "Fira Code", 12.0);
    let mut term = fx.kitty_terminal(3, 20);
    let mut snap = Snapshot::new();
    for layer in KITTY_LAYERS {
        refresh(&mut term, &mut snap, layer);
    }
    refresh(&mut term, &mut snap, SCENE_BYTES);
    snap.set_selection(Some(((0, 2), (1, 4))));
    (fx, term, snap)
}

/// Largest channel difference between two images of one size.
pub fn worst_diff(a: &Image, b: &Image) -> u8 {
    assert_eq!((a.width, a.height), (b.width, b.height), "image sizes");
    a.pixels
        .iter()
        .zip(&b.pixels)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap_or(0)
}

/// Share of pixels whose largest channel difference exceeds 8.
pub fn changed_fraction(a: &Image, b: &Image) -> f64 {
    assert_eq!((a.width, a.height), (b.width, b.height), "image sizes");
    let changed = a
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.pixels.as_chunks::<4>().0)
        .filter(|(x, y)| x.iter().zip(y.iter()).any(|(p, q)| p.abs_diff(*q) > 8))
        .count();
    changed as f64 / f64::from(a.width * a.height)
}

/// sRGB byte to linear.
pub fn decode(byte: u8) -> f64 {
    let v = f64::from(byte) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// What GSK makes of a direct texture: each stored byte decoded to premultiplied linear, then
/// un-premultiplied, encoded and re-premultiplied (the final pass's arithmetic).
pub fn as_gtk_sees_it(direct: &[u8]) -> Vec<u8> {
    let encode = |v: f64| {
        if v <= 0.003_130_8 {
            v * 12.92
        } else {
            v.powf(1.0 / 2.4) * 1.055 - 0.055
        }
    };
    let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    direct
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|px| {
            let a = f64::from(px[3]) / 255.0;
            if a <= 0.0 {
                return [0; 4];
            }
            let rgb = [0, 1, 2].map(|i| byte(encode((decode(px[i]) / a).min(1.0)) * a));
            [rgb[0], rgb[1], rgb[2], px[3]]
        })
        .collect()
}

/// Compares with `goldens/shader/<name>_<es|gl>.png`: one golden per API.
pub fn assert_shader_golden(name: &str, api: GlApi, img: &Image) {
    let tag = match api {
        GlApi::Gles30 => "es",
        GlApi::Gl33Core => "gl",
    };
    golden_common::assert_golden("shader", &format!("{name}_{tag}"), img, golden_common::GL);
}

/// Compares with `goldens/tililix/<name>_<es|gl>.png`: one golden per API.
pub fn assert_tililix_golden(name: &str, api: GlApi, img: &Image) {
    let tag = match api {
        GlApi::Gles30 => "es",
        GlApi::Gl33Core => "gl",
    };
    golden_common::assert_golden("tililix", &format!("{name}_{tag}"), img, golden_common::GL);
}

/// A Tililix shader whose `background()` is opaque blue.
pub const BLUE_POND: &str = "#pragma tililix
vec4 background(vec2 fragCoord, vec4 picture) {
    return vec4(0.0, 0.0, 1.0, 1.0);
}
";

/// The context's own caps and the lowest dialect of its API forced on the same context.
pub fn dialect_caps(api: GlApi, caps: &GlCaps) -> [GlCaps; 2] {
    match api {
        GlApi::Gl33Core => [caps.clone(), at_version(caps, (3, 3))],
        GlApi::Gles30 => [caps.clone(), at_version(caps, (3, 0))],
    }
}
