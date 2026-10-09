//! Per-frame counters of the GL frame: draw-call budget, upload bytes, the presentation pool
//! and texture memory, Kitty textures.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;

use fixture::{refresh, Fixture};
use tililix_render::gl::GlApi;
use tililix_render::testing::apis_under_test;
use tililix_render::types::RenderError;
use tililix_vt::snapshot::Snapshot;
use tililix_vt::Terminal;

fn setup(api: GlApi, rows: usize, cols: usize, bytes: &[u8]) -> (Fixture, Terminal, Snapshot) {
    let fx = Fixture::new(api, "Fira Code", 12.0);
    let mut term = fx.terminal(rows, cols);
    let mut snap = Snapshot::new();
    refresh(&mut term, &mut snap, bytes);
    (fx, term, snap)
}

#[test]
fn zero_size_is_refused() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api, 2, 4, b"x");
        let mut p = fx.params(&snap);
        p.size_px = (0, 10);
        assert!(
            matches!(fx.try_render(&snap, &p), Err(RenderError::ZeroSize)),
            "{api:?}"
        );
    }
}

#[test]
fn pool_holds_at_most_three_textures() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api, 2, 8, b"pool");
        let p = fx.params(&snap);
        let one = u64::from(p.size_px.0) * u64::from(p.size_px.1) * 4;
        let held: Vec<_> = (0..3).map(|_| fx.render(&snap, &p)).collect();
        assert_eq!(
            held[2].stats.texture_bytes_resident,
            4 * one,
            "three pool textures and the scene"
        );
        assert!(
            matches!(fx.try_render(&snap, &p), Err(RenderError::PoolExhausted)),
            "{api:?}"
        );
        let mut held = held.into_iter();
        fx.reclaim(held.next().expect("three frames"));
        let again = fx.render(&snap, &p);
        assert_eq!(
            again.stats.texture_allocations, 0,
            "a released texture is reused"
        );
        fx.reclaim(again);
        held.for_each(|f| fx.reclaim(f));
    }
}

#[test]
fn new_glyphs_upload_only_their_rects() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = setup(api, 2, 10, b"abc");
        let p = fx.params(&snap);
        let first = fx.frame(&snap, &p);
        assert!(
            first.glyphs_rasterized >= 3 && first.upload_atlas_bytes > 0,
            "{first:?}"
        );
        refresh(&mut term, &mut snap, b"xyz");
        let second = fx.frame(&snap, &p);
        assert_eq!(second.glyphs_rasterized, 3, "{api:?}");
        assert!(
            second.upload_atlas_bytes > 0 && second.upload_atlas_bytes < 65_536,
            "{second:?}"
        );
    }
}
