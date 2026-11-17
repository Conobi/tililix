//! GL frame CPU: every scene through `Renderer::render` on surfaceless EGL with the
//! machine's driver, thread CPU per frame plus counters. `gl_render_cpu_*` print on any
//! driver and assert the counters; `render_cpu_gate` refuses a software driver, then asserts
//! the absolute CPU thresholds.

mod font_common;
mod gl_runner;
#[path = "../../tililix-term/tests/perf_common/mod.rs"]
mod perf_common;
mod scene_common;
#[path = "scene_common/tests.rs"]
mod scene_common_tests;

use gl_runner::GlRunner;
use perf_common::Usage;
use scene_common::{run_scene, SceneId, SceneReport};
use tililix_render::gl::GlApi;

const ALL: [SceneId; 8] = [
    SceneId::Full200x50,
    SceneId::Sgr200x50,
    SceneId::Unicode200x50,
    SceneId::OneDirtyRow,
    SceneId::SourceCat,
    SceneId::LsR,
    SceneId::Flood4x,
    SceneId::Kitty200x50,
];
const FULL_P95_MS: f64 = 2.0;
const FLOOD_P95_MS: f64 = 8.0;
const ONE_ROW_P95_MS: f64 = 0.3;

fn ms(ns: u64) -> f64 {
    ns as f64 / 1e6
}

/// Runs `id` (flood: twice, the second replay is the steady state), printing each report,
/// the GL counters and the thread's CPU and fault totals for the whole run.
fn run_printed(id: SceneId, runner: &mut GlRunner) -> Vec<SceneReport> {
    let replays = if id == SceneId::Flood4x { 2 } else { 1 };
    let before = Usage::this_thread();
    let reports = run_scene(id, replays, runner);
    let used = Usage::this_thread().since(before);
    for r in &reports {
        r.print();
        println!(
            "glstats scene={id:?} growths={} resets={} raster={} image_bytes={} upload_image={} gpu_ns={:?}",
            r.stats.atlas_growths,
            r.stats.atlas_resets,
            r.stats.glyphs_rasterized,
            r.stats.image_texture_bytes,
            r.stats.upload_image_bytes,
            r.stats.gpu_time_ns
        );
    }
    println!(
        "totals scene={id:?} user_s={:.2} sys_s={:.2} minor_faults={}",
        used.user, used.sys, used.minor_faults
    );
    reports
}

/// Exact counter rules; `reports` has two entries for the flood (second = steady state).
fn assert_counters(id: SceneId, reports: &[SceneReport]) {
    let placements = if id == SceneId::Kitty200x50 { 3 } else { 0 };
    for r in reports {
        assert!(
            r.stats.draw_calls <= (6 + placements) * r.stats.frames_built,
            "{id:?}: draw budget, {:?}",
            r.stats
        );
    }
    match id {
        SceneId::OneDirtyRow => {
            let r = &reports[0];
            // Frame f rewrites row f % 50; libghostty also marks the cursor row (49)
            // whenever the cursor moves during a frame, so two rows per frame, one when
            // the rewritten row is the cursor row.
            let expected: u32 = (r.warmup..r.warmup + r.frames)
                .map(|f| if f % 50 == 49 { 1 } else { 2 })
                .sum();
            assert_eq!(
                r.stats.rows_rebuilt, expected,
                "the rewritten row and the cursor row, per frame"
            );
            assert_eq!(
                (r.stats.shape_misses, r.stats.upload_atlas_bytes),
                (0, 0),
                "{:?}",
                r.stats
            );
        }
        SceneId::Flood4x => {
            let s = &reports[1].stats;
            assert_eq!(
                (
                    s.atlas_growths,
                    s.atlas_resets,
                    s.glyphs_rasterized,
                    s.texture_allocations
                ),
                (0, 0, 0, 0),
                "second flood replay must be steady: {s:?}"
            );
        }
        _ => {}
    }
}

/// Absolute p95 thresholds; meaningful on a hardware driver only.
fn assert_cpu(id: SceneId, r: &SceneReport) {
    let limit = match id {
        SceneId::Full200x50 => FULL_P95_MS,
        SceneId::Flood4x => FLOOD_P95_MS,
        SceneId::OneDirtyRow => ONE_ROW_P95_MS,
        _ => return,
    };
    assert!(
        ms(r.p95_ns) < limit,
        "{id:?}: p95 {:.3} ms ≥ {limit} ms",
        ms(r.p95_ns)
    );
}

fn measure(api: GlApi) {
    let mut runner = GlRunner::new(api).expect("GL context on the render node");
    println!(
        "driver {} (software: {})",
        runner.driver(),
        runner.is_software()
    );
    for id in ALL {
        let reports = run_printed(id, &mut runner);
        assert_counters(id, &reports);
    }
}

#[test]
#[ignore = "measurement: --release --ignored --nocapture --test-threads=1"]
fn gl_render_cpu_gles30() {
    measure(GlApi::Gles30);
}

#[test]
#[ignore = "measurement: --release --ignored --nocapture --test-threads=1"]
fn gl_render_cpu_gl33() {
    measure(GlApi::Gl33Core);
}

/// The CPU gate: fails on a software driver, then asserts the absolute thresholds.
#[test]
#[ignore = "gate: --release --ignored --nocapture --test-threads=1 render_cpu_gate"]
fn render_cpu_gate() {
    let mut runner = GlRunner::new(GlApi::Gles30).expect("GL context on the render node");
    assert!(
        !runner.is_software(),
        "render_cpu_gate needs a hardware GL driver; found {}",
        runner.driver()
    );
    for id in [SceneId::Full200x50, SceneId::OneDirtyRow, SceneId::Flood4x] {
        let reports = run_printed(id, &mut runner);
        assert_cpu(id, &reports[0]);
    }
}

/// Shaping-cache hit rate with runs broken at blanks vs not, a fresh runner (cold cache) per
/// setting, per scene and combined over the three scenes. The combined gain decides the
/// constant (at least 10 points: break at blanks).
#[test]
#[ignore = "measurement: --release --ignored --nocapture --test-threads=1"]
fn gl_hit_rate_break_at_blanks() {
    let mut combined = [(0u64, 0u64); 2];
    for id in [SceneId::SourceCat, SceneId::LsR, SceneId::Flood4x] {
        let mut rates = [0.0f64; 2];
        for (i, on) in [false, true].into_iter().enumerate() {
            let mut runner = GlRunner::new(GlApi::Gles30).expect("GL context on the render node");
            runner.set_break_at_blanks(on);
            let report = run_scene(id, 1, &mut runner).remove(0);
            rates[i] = 100.0 * report.hit_rate().unwrap_or(0.0);
            combined[i].0 += u64::from(report.stats.shape_hits);
            combined[i].1 += u64::from(report.stats.shape_misses);
        }
        println!(
            "blank_breaks scene={id:?} hit_rate off={:.1}% on={:.1}% delta={:+.1} points",
            rates[0],
            rates[1],
            rates[1] - rates[0]
        );
    }
    let rate = |(hits, misses): (u64, u64)| 100.0 * hits as f64 / (hits + misses).max(1) as f64;
    let gain = rate(combined[1]) - rate(combined[0]);
    println!(
        "blank_breaks combined off={:.1}% on={:.1}% delta={gain:+.1} points -> {}",
        rate(combined[0]),
        rate(combined[1]),
        if gain >= 10.0 {
            "break at blanks"
        } else {
            "keep runs across blanks"
        }
    );
}
