//! Cell ages and the GPU timer through the renderer on surfaceless EGL (llvmpipe): births
//! reported per frame, age state dropped on hide and context loss, one timer query per frame
//! around the Tililix passes; ignored measurements of what ages cost.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use fixture::{refresh, Fixture};
use shaded::{at, inline, library_with, steps};
use tililix_render::testing::apis_under_test;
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
