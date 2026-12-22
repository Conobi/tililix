//! The shipped shaders: every `data/shaders` file builds under every dialect, and the
//! cell-age ones declare their pragma and read ages. How they look is judged in the running
//! app.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod gl_runner;
mod golden_common;
mod scene_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use std::path::PathBuf;

use fixture::refresh;
use gl_runner::GlRunner;
use scene_common::SceneRenderer;
use shaded::{dialect_caps, load, settle_shader};
use tililix_render::compat::testing::Term;
use tililix_render::compat::Snapshot;
use tililix_render::gl::GlApi;
use tililix_render::shader::library::{FailureKind, ShaderLibrary, ShaderStatus};
use tililix_render::shader::tililix::TililixFunction;
use tililix_render::testing::{apis_under_test, Driver, EglHarness};
use tililix_render::types::CellCause;

/// The example shader `name` of `data/shaders`.
fn example(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/shaders")
        .join(name)
}

/// `name` declares `cell-age` with `settle_ms` for exactly `causes`, reads ages, and builds
/// under every dialect.
fn check(name: &str, settle_ms: u32, causes: &[CellCause]) {
    let source = load(&example(name));
    let layout = source.tililix().expect("a Tililix shader");
    assert!(layout.uses_age, "{name} reads ages");
    let declared = layout.cell_age.expect("a cell-age pragma");
    assert_eq!(declared.settle_ms, settle_ms, "{name}");
    for cause in [
        CellCause::Written,
        CellCause::Typed,
        CellCause::Scrolled,
        CellCause::Swap,
        CellCause::Pasted,
    ] {
        assert_eq!(
            declared.causes.contains(cause),
            causes.contains(&cause),
            "{name}: {cause:?}"
        );
    }
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        for caps in dialect_caps(api, h.gl().caps()) {
            let mut lib = ShaderLibrary::new(&caps);
            let id = lib.request(h.gl(), &source);
            let status = settle_shader(&mut lib, h.gl(), id);
            assert!(
                matches!(status, ShaderStatus::Ready),
                "{name} {api:?} {:?}: {status:?}",
                caps.version
            );
        }
    }
}

#[test]
fn typewriter_declares_its_causes_and_builds_under_every_dialect() {
    check(
        "typewriter.glsl",
        150,
        &[CellCause::Written, CellCause::Pasted, CellCause::Swap],
    );
}

#[test]
fn glitch_in_declares_its_causes_and_builds_under_every_dialect() {
    check(
        "glitch-in.glsl",
        350,
        &[CellCause::Written, CellCause::Scrolled],
    );
}

#[test]
fn typed_sparks_declares_its_causes_and_builds_under_every_dialect() {
    check("typed-sparks.glsl", 800, &[CellCause::Typed]);
}

/// GPU time per frame of each example shader with the fixed timer, on the machine's own
/// driver (GL 3.3 core), at 200×50. Each frame prints a line or types a character, so
/// births and the typed list stay busy. Printed, never gated. Run it alone: the driver is
/// chosen by the process's first harness.
#[test]
#[ignore = "measurement: --release --ignored --nocapture --test-threads=1 example_shaders_gpu_time"]
fn example_shaders_gpu_time() {
    let mut runner = GlRunner::new(GlApi::Gl33Core).expect("a GL 3.3 core context");
    if !runner.timer_query() {
        println!("no timer query: nothing measured");
        return;
    }
    // llvmpipe answers timer queries only once the frame has run.
    runner.read_back = true;
    println!(
        "driver {} (software: {})",
        runner.driver(),
        runner.is_software()
    );
    runner.begin_scene(1, 50, 200);
    for name in ["typewriter.glsl", "glitch-in.glsl", "typed-sparks.glsl"] {
        let path = example(name);
        let text = std::fs::read_to_string(&path).expect("example shader");
        runner.set_shader(Some(&text));
        runner.gpu_ns.clear();
        let mut term = Term::new(50, 200, (8, 16), [0xcd, 0xd6, 0xf4], [0x1e, 0x1e, 0x2e]);
        let mut snap = Snapshot::new();
        for n in 0..300u64 {
            let typed = n % 2 == 1;
            let bytes = if typed {
                b"x".to_vec()
            } else {
                format!("line {n} lorem ipsum dolor sit amet\r\n").into_bytes()
            };
            refresh(&mut term, &mut snap, &bytes);
            if typed {
                // The frame's clock advances 16.667 ms before it renders: a fresh key.
                runner.key_us = Some(runner.clock_us + 16_667);
            }
            runner.frame(0, &snap);
        }
        let mut gpu = runner.gpu_ns.split_off(60.min(runner.gpu_ns.len()));
        gpu.sort_unstable();
        let pct = |p: f64| {
            let at = ((gpu.len().saturating_sub(1)) as f64 * p).round() as usize;
            gpu.get(at).copied().unwrap_or(0)
        };
        println!(
            "gpu example={name} frames={} p50_ns={} p95_ns={}",
            gpu.len(),
            pct(0.5),
            pct(0.95)
        );
    }
}

#[test]
fn typed_flowers_declares_its_causes_and_builds_under_every_dialect() {
    check("typed-flowers.glsl", 700, &[CellCause::Typed]);
}

/// The blossoms cover the text, cursor and selection while they open.
#[test]
fn typed_flowers_draws_in_front_of_the_text() {
    let source = load(&example("typed-flowers.glsl"));
    let layout = source.tililix().expect("a Tililix shader");
    assert!(layout.functions.has(TililixFunction::Front));
    assert!(!layout.functions.has(TililixFunction::Background));
}

/// A shader with float buffers may only fail for lack of float targets.
#[test]
fn every_shipped_shader_builds_under_every_dialect() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/shaders");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.expect("a folder entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "glsl"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "data/shaders has shaders");
    let sources: Vec<_> = files.iter().map(|path| (path, load(path))).collect();
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        for caps in dialect_caps(api, h.gl().caps()) {
            for (path, source) in &sources {
                let mut lib = ShaderLibrary::new(&caps);
                let id = lib.request(h.gl(), source);
                match settle_shader(&mut lib, h.gl(), id) {
                    ShaderStatus::Ready => {}
                    ShaderStatus::Failed(f)
                        if f.kind == FailureKind::NeedsFloatBuffers && !caps.float_targets => {}
                    other => panic!("{} {api:?} {:?}: {other:?}", path.display(), caps.version),
                }
            }
        }
    }
}
