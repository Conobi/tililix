//! Cairo frame CPU per scene (`TerminalRenderer::render`, calling-thread CPU time): the
//! baseline the GL renderer is compared with back to back. Deleted with the Cairo renderer.

mod cairo_runner;
#[path = "../../tililix-render/tests/font_common/mod.rs"]
mod font_common;
#[path = "../../tililix-term/tests/perf_common/mod.rs"]
mod perf_common;
#[path = "../../tililix-render/tests/scene_common/mod.rs"]
mod scene_common;

use cairo_runner::CairoRunner;
use scene_common::{run_scene, SceneId, SceneRenderer};
use std::time::{Duration, Instant};

/// Every scene, in report order.
const SCENES: [SceneId; 8] = [
    SceneId::Full200x50,
    SceneId::Sgr200x50,
    SceneId::Unicode200x50,
    SceneId::OneDirtyRow,
    SceneId::SourceCat,
    SceneId::LsR,
    SceneId::Flood4x,
    SceneId::Kitty200x50,
];

#[test]
fn the_cairo_runner_draws_a_snapshot_into_its_pane() {
    let mut runner = CairoRunner::new();
    assert_eq!(runner.name(), "cairo");
    let mut term = tililix_vt::Terminal::new(5, 20, 0).expect("terminal");
    term.feed(b"\x1b[31mhello\x1b[0m -> world");
    let snap = term.snapshot();
    runner.begin_scene(2, 5, 20);
    assert!(!runner.has_ink(1), "a new surface is transparent");
    assert_eq!(runner.frame(1, &snap), None, "Cairo has no counters");
    assert!(runner.has_ink(1));
    assert!(!runner.has_ink(0), "only the named pane is drawn");
}

#[test]
#[ignore = "measurement: cargo test --release -p tililix-gtk --test render_cpu -- --ignored --nocapture --test-threads=1"]
fn cairo_frame_cpu_per_scene() {
    // Wall time only enforces the 2-minute cap; every figure is thread CPU time.
    let started = Instant::now();
    let before = perf_common::Usage::this_thread();
    let mut runner = CairoRunner::new();
    for id in SCENES {
        for report in run_scene(id, 1, &mut runner) {
            report.print();
            assert!(
                report.frames > 0 && report.p95_ns > 0,
                "{id:?} measured nothing"
            );
        }
    }
    let usage = perf_common::Usage::this_thread().since(before);
    // /proc counts 10 ms ticks: totals under a second say nothing.
    if usage.user + usage.sys >= 1.0 {
        println!("render_cpu renderer=cairo thread totals incl. feeding: {usage}");
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(120),
        "all scenes took {elapsed:?}, past the 2-minute cap"
    );
}
