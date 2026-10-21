//! Cell ages and the GPU timer through the renderer on surfaceless EGL (llvmpipe): births
//! reported per frame, age state dropped on hide and context loss, one timer query per frame
//! around the Tililix passes; ignored measurements of what ages cost.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use fixture::{near, opaque, px, refresh, Fixture};
use shaded::{at, inline, library_with, steps, Chain};
use tililix_render::testing::apis_under_test;
use tililix_render::types::{CauseSet, CellCause, StackStep};
use tililix_vt::snapshot::Snapshot;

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
