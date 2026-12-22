//! Cell ages and the GPU timer through the renderer on surfaceless EGL (llvmpipe): births
//! reported per frame, age state dropped on hide and context loss, one timer query per frame
//! around the Tililix passes; ignored measurements of what ages cost.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod gl_runner;
mod golden_common;
mod scene_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use fixture::{near, opaque, px, refresh, Fixture};
use gl_runner::GlRunner;
use scene_common::{run_scene, SceneId, SceneRenderer};
use shaded::{at, inline, library_with, steps, Chain};
use tililix_render::compat::testing::Term;
use tililix_render::compat::Snapshot;
use tililix_render::gl::GlApi;
use tililix_render::testing::apis_under_test;
use tililix_render::types::{CauseSet, CellCause, StackStep};

/// The text picture as it is: reads nothing of the grid.
const PLAIN: &str = "#pragma tililix
vec4 front(vec2 fragCoord, vec4 picture) { return picture; }
";

#[test]
fn no_timer_query_runs_without_timer_support() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        fx.gl().refuse_timer_queries(true);
        let mut term = fx.terminal(2, 8);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"a");
        let (lib, chain) = library_with(&fx, &[inline(PLAIN)]);
        let steps = steps(&lib, &chain).expect("ready");
        let begun = fx.gl().timer_queries_begun();
        for ms in [16u64, 32, 48] {
            let p = fx.params(&snap);
            assert_eq!(fx.frame(&snap, &p).gpu_time_ns, None, "{api:?}: unshaded");
            let mut p = fx.params(&snap);
            p.shader = at(&chain, ms, ms);
            assert_eq!(
                fx.frame_shaded(&snap, &p, &steps).gpu_time_ns,
                None,
                "{api:?}: shaded"
            );
        }
        assert_eq!(
            fx.gl().timer_queries_begun(),
            begun,
            "{api:?}: no query without timer support"
        );
        fx.gl().check_error().expect("no GL error");
    }
}

#[test]
fn one_timer_query_per_frame_leaves_no_gl_error() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        if !fx.gl().caps().timer_query {
            println!("{api:?}: no timer query, nothing to count");
            continue;
        }
        let mut term = fx.terminal(2, 8);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"a");
        let (lib, chain) = library_with(&fx, &[inline(PLAIN)]);
        let steps = steps(&lib, &chain).expect("ready");
        let begun = fx.gl().timer_queries_begun();
        for ms in [16u64, 32, 48] {
            // New text each frame: the text and cursor pictures are both repainted.
            refresh(&mut term, &mut snap, b"b");
            let mut p = fx.params(&snap);
            p.cursor_visible = true;
            p.shader = at(&chain, ms, ms);
            fx.frame_shaded(&snap, &p, &steps);
            let p = fx.params(&snap);
            fx.frame(&snap, &p);
        }
        assert_eq!(
            fx.gl().timer_queries_begun() - begun,
            6,
            "{api:?}: one query per frame, shaded or not"
        );
        fx.gl().check_error().expect("no GL error");
    }
}

#[test]
fn a_shaded_frame_reports_gpu_time_with_reused_pictures() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        if !fx.gl().caps().timer_query {
            println!("{api:?}: no timer query, GPU time not measured");
            continue;
        }
        let mut term = fx.terminal(2, 8);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"a");
        let (lib, chain) = library_with(&fx, &[inline(PLAIN)]);
        let steps = steps(&lib, &chain).expect("ready");
        // One animation step: frames 2 to 4 reuse the pictures and paint nothing. Each frame
        // is read back, so its query has a result when the next frame asks: llvmpipe finishes
        // queries asynchronously, and back-to-back frames would find none ready.
        let times: Vec<Option<u64>> = (1..=4u64)
            .map(|k| {
                let mut p = fx.params(&snap);
                p.shader = at(&chain, 0, 16 * k);
                fx.draw_shaded(&snap, &p, &steps).0.gpu_time_ns
            })
            .collect();
        assert_eq!(
            times[0], None,
            "{api:?}: nothing to report on the first frame"
        );
        assert!(
            times[1..].iter().all(Option::is_some),
            "{api:?}: every later frame reports the one before: {times:?}"
        );
    }
}

/// White over the whole pane when cell (0, 0)'s character has a known age, black otherwise.
const KNOWN_AGE: &str = "#pragma tililix
vec4 front(vec2 fragCoord, vec4 picture) {
    return tililixCellAge(ivec2(0)) >= 0.0 ? vec4(1.0) : vec4(0.0, 0.0, 0.0, 1.0);
}
";

/// Reads the grid, no age.
const GRID_ONLY: &str = "#pragma tililix
vec4 front(vec2 fragCoord, vec4 picture) {
    return picture + vec4(float(tililixCell(ivec2(0)).codepoint) * 0.0);
}
";

/// One shaded frame of `chain` at `ms`: its births and the pixel at cell (0, 0)'s centre.
fn aged_frame(
    fx: &mut Fixture,
    snap: &Snapshot,
    chain: &Chain,
    steps: &[StackStep],
    ms: u64,
) -> (CauseSet, [u8; 4]) {
    let mut p = fx.params(snap);
    p.shader = at(chain, ms, ms);
    let frame = fx
        .try_render_shaded(snap, &p, steps)
        .expect("shaded frame renders");
    let img = fx.read(&frame);
    let births = frame.births;
    fx.reclaim(frame);
    (births, px(&img, fx.center(&p, 0, 0)))
}

const WHITE: [u8; 3] = [255, 255, 255];
const BLACK: [u8; 3] = [0, 0, 0];

#[test]
fn births_reach_the_rendered_frame_only_from_an_age_shader() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.terminal(2, 8);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"a");
        let (lib, chain) = library_with(&fx, &[inline(KNOWN_AGE)]);
        let ages = steps(&lib, &chain).expect("ready");
        let (births, pixel) = aged_frame(&mut fx, &snap, &chain, &ages, 1_000);
        assert!(births.is_empty(), "{api:?}: the first frame knows no age");
        assert!(near(pixel, opaque(BLACK), 2), "{api:?}: unknown: {pixel:?}");
        refresh(&mut term, &mut snap, b"\x1b[1;1Hb");
        let (births, pixel) = aged_frame(&mut fx, &snap, &chain, &ages, 1_016);
        assert!(births.contains(CellCause::Written), "{api:?}: {births:?}");
        assert!(
            near(pixel, opaque(WHITE), 2),
            "{api:?}: 'b' was born: {pixel:?}"
        );
        let (grid_lib, grid_chain) = library_with(&fx, &[inline(GRID_ONLY)]);
        let grid = steps(&grid_lib, &grid_chain).expect("ready");
        refresh(&mut term, &mut snap, b"\x1b[1;1Hc");
        let (births, _) = aged_frame(&mut fx, &snap, &grid_chain, &grid, 1_032);
        assert!(births.is_empty(), "{api:?}: a grid shader without ages");
        refresh(&mut term, &mut snap, b"\x1b[1;1Hd");
        let p = fx.params(&snap);
        let frame = fx.render(&snap, &p);
        assert!(frame.births.is_empty(), "{api:?}: unshaded");
        fx.reclaim(frame);
    }
}

#[test]
fn hiding_or_losing_the_context_restarts_ages_unknown() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.terminal(2, 8);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"a");
        let (lib, chain) = library_with(&fx, &[inline(KNOWN_AGE)]);
        let ages = steps(&lib, &chain).expect("ready");
        let pixel_at =
            |fx: &mut Fixture, snap: &Snapshot, ms| aged_frame(fx, snap, &chain, &ages, ms).1;
        assert!(
            near(pixel_at(&mut fx, &snap, 1_000), opaque(BLACK), 2),
            "{api:?}"
        );
        refresh(&mut term, &mut snap, b"\x1b[1;1Hb");
        assert!(
            near(pixel_at(&mut fx, &snap, 1_016), opaque(WHITE), 2),
            "{api:?}: born"
        );
        fx.hide(None);
        assert!(
            near(pixel_at(&mut fx, &snap, 1_032), opaque(BLACK), 2),
            "{api:?}: shown again, ages start unknown"
        );
        refresh(&mut term, &mut snap, b"\x1b[1;1Hc");
        assert!(
            near(pixel_at(&mut fx, &snap, 1_048), opaque(WHITE), 2),
            "{api:?}: born"
        );
        fx.context_lost();
        assert!(
            near(pixel_at(&mut fx, &snap, 1_064), opaque(BLACK), 2),
            "{api:?}: after a context loss, ages start unknown"
        );
    }
}

/// Measurement variant: no grid read.
const BASE: &str = "#pragma tililix
vec4 front(vec2 fragCoord, vec4 picture) {
    float age = 2.0;
    uint cause = TILILIX_CAUSE_WRITTEN;
    float fade = (age >= 0.0 && cause == TILILIX_CAUSE_WRITTEN) ? clamp(age, 0.0, 1.0) : 1.0;
    return vec4(picture.rgb * mix(0.3, 1.0, fade), picture.a);
}
";

/// Measurement variant: the same arithmetic over the grid.
const GRID: &str = "#pragma tililix
vec4 front(vec2 fragCoord, vec4 picture) {
    TililixCell c = tililixCell(tililixCellAt(fragCoord));
    float age = c.codepoint == 0u ? -1.0 : 2.0;
    uint cause = c.flags & 1u;
    float fade = (age >= 0.0 && cause == 0u) ? clamp(age, 0.0, 1.0) : 1.0;
    return vec4(picture.rgb * mix(0.3, 1.0, fade), picture.a);
}
";

/// Measurement variant: the same arithmetic over cell ages.
const AGE: &str = "#pragma tililix
vec4 front(vec2 fragCoord, vec4 picture) {
    ivec2 cell = tililixCellAt(fragCoord);
    float age = tililixCellAge(cell);
    uint cause = tililixCellCause(cell);
    float fade = (age >= 0.0 && cause == TILILIX_CAUSE_WRITTEN) ? clamp(age, 0.0, 1.0) : 1.0;
    return vec4(picture.rgb * mix(0.3, 1.0, fade), picture.a);
}
";

const VARIANTS: [(&str, Option<&str>); 5] = [
    ("unshaded", None),
    ("base", Some(BASE)),
    ("grid", Some(GRID)),
    ("age", Some(AGE)),
    ("base-again", Some(BASE)),
];

fn us(ns: u64) -> f64 {
    ns as f64 / 1e3
}

/// Percentile `p` of `sorted`; 0 when empty.
fn pct(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

/// Thread CPU per frame of the render_cpu scenes, per variant, with grid upload bytes.
#[test]
#[ignore = "measurement: --release --ignored --nocapture --test-threads=1"]
fn cell_age_cpu() {
    let mut runner = GlRunner::new(GlApi::Gles30).expect("GL context");
    println!(
        "driver {} (software: {})",
        runner.driver(),
        runner.is_software()
    );
    for id in [
        SceneId::Full200x50,
        SceneId::OneDirtyRow,
        SceneId::SourceCat,
        SceneId::Flood4x,
    ] {
        for (name, shader) in VARIANTS {
            runner.set_shader(shader);
            let replays = if id == SceneId::Flood4x { 2 } else { 1 };
            let reports = run_scene(id, replays, &mut runner);
            let r = reports.last().expect("a report");
            println!(
                "cpu scene={id:?} variant={name} frames={} p50_us={:.1} p95_us={:.1} \
                 grid_upload_bytes={} per_frame={}",
                r.frames,
                us(r.p50_ns),
                us(r.p95_ns),
                r.stats.grid_upload_bytes,
                r.stats.grid_upload_bytes / u64::from(r.frames.max(1)),
            );
        }
    }
}

/// GPU time per frame (the whole-frame timer) of the grid and age variants, GL 3.3 core.
#[test]
#[ignore = "measurement: --release --ignored --nocapture --test-threads=1"]
fn cell_age_gpu() {
    let mut runner = GlRunner::new(GlApi::Gl33Core).expect("GL context");
    if !runner.timer_query() {
        println!("no timer query: nothing measured");
        return;
    }
    runner.read_back = true;
    println!(
        "driver {} (software: {})",
        runner.driver(),
        runner.is_software()
    );
    for id in [SceneId::Full200x50, SceneId::OneDirtyRow, SceneId::Flood4x] {
        for (name, shader) in [("grid", GRID), ("age", AGE), ("grid-again", GRID)] {
            runner.set_shader(Some(shader));
            runner.gpu_ns.clear();
            let _ = run_scene(id, 1, &mut runner);
            let mut ns = std::mem::take(&mut runner.gpu_ns);
            let skip = 20.min(ns.len() / 4);
            let mut measured: Vec<u64> = ns.drain(skip..).collect();
            measured.sort_unstable();
            println!(
                "gpu scene={id:?} variant={name} frames={} p50_us={:.1} p95_us={:.1}",
                measured.len(),
                us(pct(&measured, 0.5)),
                us(pct(&measured, 0.95)),
            );
        }
    }
}

/// Grid upload bytes of one frame after a one-line scroll, one typed character and nothing,
/// per variant: equal bytes mean ages add no upload.
#[test]
#[ignore = "measurement: --release --ignored --nocapture --test-threads=1"]
fn cell_age_upload_bytes() {
    let mut runner = GlRunner::new(GlApi::Gles30).expect("GL context");
    for (name, shader) in VARIANTS {
        runner.set_shader(shader);
        runner.begin_scene(2, 50, 200);
        runner.begin_scene(1, 50, 200);
        let mut term = Term::new(50, 200, (8, 16), [0xcd, 0xd6, 0xf4], [0x1e, 0x1e, 0x2e]);
        let mut snap = Snapshot::new();
        let mut lines = Vec::new();
        for i in 0..60 {
            lines.extend(format!("line {i} lorem ipsum dolor sit amet\r\n").bytes());
        }
        refresh(&mut term, &mut snap, &lines);
        for _ in 0..3 {
            runner.frame(0, &snap);
        }
        refresh(&mut term, &mut snap, b"one more line\r\n");
        let scroll = runner.frame(0, &snap).expect("stats").grid_upload_bytes;
        refresh(&mut term, &mut snap, b"x");
        let typed = runner.frame(0, &snap).expect("stats").grid_upload_bytes;
        let idle = runner.frame(0, &snap).expect("stats").grid_upload_bytes;
        println!("upload variant={name} one_line_scroll={scroll} one_char={typed} idle={idle}");
    }
}
