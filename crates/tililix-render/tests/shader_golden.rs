//! Shaded frames as images: a passthrough equals the unshaded frame (orientation, sRGB
//! round trip, premultiplied alpha, header strip, Kitty images and selection all reach
//! `iChannel0`), y-up passes, pass order, Direct ≡ FinalPass, and per-API goldens at a fixed
//! pane time and cursor.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use fixture::{opaque, premul, px, BACKGROUND};
use shaded::{
    assert_shader_golden, at, changed_fraction, corpus, inline, library_with, rich_scene, scene,
    worst_diff, HALVES, PASSTHROUGH,
};
use tililix_render::testing::apis_under_test;

#[test]
fn shader_golden_passthrough_matches_the_unshaded_frame() {
    for api in apis_under_test() {
        for inset in [0, 34] {
            let (mut fx, _term, snap) = rich_scene(api);
            let (lib, chain) = library_with(&fx, &[inline(PASSTHROUGH)]);
            let mut p = fx.params(&snap);
            p.top_inset_px = inset;
            p.size_px.1 += inset;
            p.background.alpha = 0.92;
            p.cursor_visible = true;
            let (_, plain) = fx.draw(&snap, &p);
            p.shader = at(chain, 0, 0);
            let (stats, shaded) =
                fx.draw_shaded(&snap, &p, lib.programs(chain).expect("ready"));
            assert_eq!(stats.shader_passes, 1, "{api:?} inset {inset}");
            let worst = worst_diff(&plain, &shaded);
            assert!(worst <= 2, "{api:?} inset {inset}: worst channel difference {worst}");
        }
    }
}

#[test]
fn shader_golden_halves_are_y_up_and_spare_the_header() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = shaded::scene(api);
        let (lib, chain) = library_with(&fx, &[inline(HALVES)]);
        let mut p = fx.params(&snap);
        p.top_inset_px = 34;
        p.size_px.1 += 34;
        p.background.alpha = 0.92;
        p.shader = at(chain, 0, 0);
        let (_, img) = fx.draw_shaded(&snap, &p, lib.programs(chain).expect("ready"));
        let header = px(&img, (1, 1));
        let want = premul(BACKGROUND, 0.92);
        assert!(
            header.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1),
            "{api:?}: header {header:?}, want {want:?}"
        );
        assert_eq!(px(&img, (1, 35)), [0, 0, 255, 255], "{api:?}: top of the cell area is blue");
        assert_eq!(
            px(&img, (1, img.height - 2)),
            opaque([255, 0, 0]),
            "{api:?}: bottom is red"
        );
    }
}

#[test]
fn shader_golden_crt() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[corpus("crt.glsl")]);
        let mut p = fx.params(&snap);
        let (_, plain) = fx.draw(&snap, &p);
        p.shader = at(chain, 0, 1_500);
        let (stats, img) = fx.draw_shaded(&snap, &p, lib.programs(chain).expect("ready"));
        assert_eq!(stats.shader_passes, 1);
        assert!(
            changed_fraction(&plain, &img) > 0.10,
            "{api:?}: the CRT effect changes the frame"
        );
        assert_shader_golden("crt", api, &img);
    }
}

#[test]
fn shader_golden_two_pass() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) =
            library_with(&fx, &[corpus("two_pass_a.glsl"), corpus("two_pass_b.glsl")]);
        let mut p = fx.params(&snap);
        p.shader = at(chain, 0, 1_500);
        let (stats, img) = fx.draw_shaded(&snap, &p, lib.programs(chain).expect("ready"));
        assert_eq!(stats.shader_passes, 2, "{api:?}");
        assert_shader_golden("two_pass", api, &img);
    }
}
