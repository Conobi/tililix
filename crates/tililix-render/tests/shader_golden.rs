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

use fixture::{opaque, premul, px, refresh, BACKGROUND};
use shaded::{
    as_gtk_sees_it, assert_shader_golden, at, changed_fraction, corpus, inline, library_with,
    rich_scene, scene, worst_diff, HALVES, PASSTHROUGH, SWAP_RB,
};
use tililix_render::frame::FrameRenderer;
use tililix_render::gl::GlApi;
use tililix_render::testing::apis_under_test;
use tililix_render::types::{FrameParams, PresentMode};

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
            let (stats, shaded) = fx.draw_shaded(&snap, &p, lib.programs(chain).expect("ready"));
            assert_eq!(stats.shader_passes, 1, "{api:?} inset {inset}");
            let worst = worst_diff(&plain, &shaded);
            assert!(
                worst <= 2,
                "{api:?} inset {inset}: worst channel difference {worst}"
            );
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
        assert_eq!(
            px(&img, (1, 35)),
            [0, 0, 255, 255],
            "{api:?}: top of the cell area is blue"
        );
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

#[test]
fn shader_golden_cursor_warp() {
    let api = GlApi::Gl33Core;
    let (mut fx, mut term, mut snap) = scene(api);
    refresh(&mut term, &mut snap, b"\x1b[1;1H");
    let (lib, chain) = library_with(&fx, &[corpus("cursor_warp.glsl")]);
    let passes = lib.programs(chain).expect("ready");
    let mut p = fx.params(&snap);
    p.cursor_visible = true;
    // Pane time drives iTime and iTimeCursorChange: the move is first drawn at 1.000 s, so
    // the last frame shows the warp 40 ms into its animation whatever the wall clock did.
    p.shader = at(chain, 0, 960);
    fx.frame_shaded(&snap, &p, passes);
    refresh(&mut term, &mut snap, b"\x1b[3;15H");
    p.shader = at(chain, 1, 1_000);
    fx.frame_shaded(&snap, &p, passes);
    p.shader = at(chain, 2, 1_040);
    let (_, img) = fx.draw_shaded(&snap, &p, passes);
    let (_, plain) = fx.draw(
        &snap,
        &FrameParams {
            shader: None,
            ..p.clone()
        },
    );
    let m = fx.metrics;
    let inside = |(x, y): (u32, u32), (row, col): (u32, u32)| {
        (col * m.width..(col + 1) * m.width).contains(&x)
            && (row * m.height..(row + 1) * m.height).contains(&y)
    };
    let trail = (0..img.height)
        .flat_map(|y| (0..img.width).map(move |x| (x, y)))
        .filter(|&xy| !inside(xy, (0, 0)) && !inside(xy, (2, 14)))
        .any(|xy| {
            px(&plain, xy)
                .iter()
                .zip(px(&img, xy))
                .any(|(a, b)| a.abs_diff(b) > 8)
        });
    assert!(
        trail,
        "40 ms of pane time after the move, the warp spans the cells between the old and new cursor"
    );
    assert_shader_golden("cursor_warp", api, &img);
}

#[test]
fn shader_golden_bloom_like() {
    let api = GlApi::Gl33Core;
    let (mut fx, _term, snap) = scene(api);
    let (lib, chain) = library_with(&fx, &[corpus("c_style_init.glsl")]);
    let mut p = fx.params(&snap);
    p.shader = at(chain, 0, 1_500);
    let (stats, img) = fx.draw_shaded(&snap, &p, lib.programs(chain).expect("ready"));
    assert_eq!(stats.shader_passes, 1);
    assert_shader_golden("bloom_like", api, &img);
}

#[test]
fn shader_golden_inset_opacity() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = rich_scene(api);
        let (lib, chain) = library_with(&fx, &[inline(PASSTHROUGH), inline(HALVES)]);
        let mut p = fx.params(&snap);
        p.top_inset_px = 34;
        p.size_px.1 += 34;
        p.background.alpha = 0.92;
        p.shader = at(chain, 0, 0);
        let (_, img) = fx.draw_shaded(&snap, &p, lib.programs(chain).expect("ready"));
        let want = premul(BACKGROUND, 0.92);
        for xy in [(1, 1), (img.width - 2, 33)] {
            let got = px(&img, xy);
            assert!(
                got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1),
                "{api:?}: header at {xy:?} is {got:?}"
            );
        }
        assert_shader_golden("inset_opacity", api, &img);
    }
}

#[test]
fn shader_golden_passes_run_in_order() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(HALVES), inline(SWAP_RB)]);
        let mut p = fx.params(&snap);
        p.shader = at(chain, 0, 0);
        let (_, img) = fx.draw_shaded(&snap, &p, lib.programs(chain).expect("ready"));
        assert_eq!(
            px(&img, (1, 1)),
            opaque([255, 0, 0]),
            "{api:?}: top swapped to red"
        );
        assert_eq!(
            px(&img, (1, img.height - 2)),
            [0, 0, 255, 255],
            "{api:?}: bottom swapped to blue"
        );
    }
}

#[test]
fn shader_golden_direct_matches_final_pass_after_decode() {
    for api in apis_under_test() {
        for source in [inline(PASSTHROUGH), corpus("crt.glsl")] {
            let (mut fx, _term, snap) = rich_scene(api);
            let (lib, chain) = library_with(&fx, &[source]);
            let passes = lib.programs(chain).expect("ready");
            let mut p = fx.params(&snap);
            p.top_inset_px = 34;
            p.size_px.1 += 34;
            p.background.alpha = 0.92;
            p.cursor_visible = true;
            p.shader = at(chain, 0, 1_500);
            let (_, encoded) = fx.draw_shaded(&snap, &p, passes);
            fx.renderer.set_present_mode(PresentMode::Direct);
            let (_, direct) = fx.draw_shaded(&snap, &p, passes);
            let seen = as_gtk_sees_it(&direct.pixels);
            let worst = seen
                .iter()
                .zip(&encoded.pixels)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            assert!(worst <= 2, "{api:?}: worst channel difference {worst}");
        }
    }
}
