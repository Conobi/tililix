//! Shaded frames as images: a passthrough equals the unshaded frame (orientation, sRGB
//! round trip, premultiplied alpha, header strip, Kitty images and selection all reach
//! `iChannel0`), y-up passes over the whole pane, pass order, Direct ≡ FinalPass, and
//! per-API goldens at a fixed pane time and cursor.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use fixture::{opaque, px, refresh};
use shaded::{
    as_gtk_sees_it, assert_shader_golden, at, changed_fraction, corpus, inline, library_with,
    rich_scene, scene, worst_diff, HALVES, PASSTHROUGH, SWAP_RB,
};
use tililix_render::compat::{CursorShape, Snapshot};
use tililix_render::frame::FrameRenderer;
use tililix_render::gl::GlApi;
use tililix_render::testing::apis_under_test;
use tililix_render::types::{CursorStyle, FrameParams, PresentMode};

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
            p.shader = at(&chain, 0, 0);
            let (stats, shaded) =
                fx.draw_shaded(&snap, &p, &shaded::steps(&lib, &chain).expect("ready"));
            assert_eq!(stats.shader_passes, 1, "{api:?} inset {inset}");
            let worst = worst_diff(&plain, &shaded);
            assert!(
                worst <= 2,
                "{api:?} inset {inset}: worst channel difference {worst}"
            );
        }
    }
}

/// `iResolution` and `fragCoord` cover the whole pane, header strip included: the halves
/// split the pane, not the cell area below the strip.
#[test]
fn shader_golden_halves_are_y_up_and_cover_the_header_strip() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = shaded::scene(api);
        let (lib, chain) = library_with(&fx, &[inline(HALVES)]);
        let mut p = fx.params(&snap);
        p.top_inset_px = 34;
        p.size_px.1 += 34;
        p.background.alpha = 0.92;
        p.shader = at(&chain, 0, 0);
        let (_, img) = fx.draw_shaded(&snap, &p, &shaded::steps(&lib, &chain).expect("ready"));
        let middle = img.height / 2;
        for (xy, want, what) in [
            (
                (1, 1),
                [0, 0, 255, 255],
                "the header strip is the top half: blue",
            ),
            (
                (1, middle - 2),
                [0, 0, 255, 255],
                "just above the pane's middle",
            ),
            (
                (1, middle + 2),
                opaque([255, 0, 0]),
                "just below the pane's middle",
            ),
            ((1, img.height - 2), opaque([255, 0, 0]), "bottom"),
        ] {
            assert_eq!(px(&img, xy), want, "{api:?}: {what}");
        }
    }
}

#[test]
fn shader_golden_crt() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[corpus("crt.glsl")]);
        let mut p = fx.params(&snap);
        let (_, plain) = fx.draw(&snap, &p);
        p.shader = at(&chain, 0, 1_500);
        let (stats, img) = fx.draw_shaded(&snap, &p, &shaded::steps(&lib, &chain).expect("ready"));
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
        p.shader = at(&chain, 0, 1_500);
        let (stats, img) = fx.draw_shaded(&snap, &p, &shaded::steps(&lib, &chain).expect("ready"));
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
    let passes = &shaded::steps(&lib, &chain).expect("ready");
    let mut p = fx.params(&snap);
    p.cursor_visible = true;
    // Pane time drives iTime and iTimeCursorChange: the move is first drawn at 1.000 s, so
    // the last frame shows the warp 40 ms into its animation whatever the wall clock did.
    p.shader = at(&chain, 0, 960);
    fx.frame_shaded(&snap, &p, passes);
    refresh(&mut term, &mut snap, b"\x1b[3;15H");
    p.shader = at(&chain, 1, 1_000);
    fx.frame_shaded(&snap, &p, passes);
    p.shader = at(&chain, 2, 1_040);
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
    p.shader = at(&chain, 0, 1_500);
    let (stats, img) = fx.draw_shaded(&snap, &p, &shaded::steps(&lib, &chain).expect("ready"));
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
        p.shader = at(&chain, 0, 0);
        let (_, img) = fx.draw_shaded(&snap, &p, &shaded::steps(&lib, &chain).expect("ready"));
        for xy in [(1, 1), (img.width - 2, 33)] {
            assert_eq!(
                px(&img, xy),
                [0, 0, 255, 255],
                "{api:?}: the last pass covers the header strip at {xy:?}"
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
        p.shader = at(&chain, 0, 0);
        let (_, img) = fx.draw_shaded(&snap, &p, &shaded::steps(&lib, &chain).expect("ready"));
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
            let passes = &shaded::steps(&lib, &chain).expect("ready");
            let mut p = fx.params(&snap);
            p.top_inset_px = 34;
            p.size_px.1 += 34;
            p.background.alpha = 0.92;
            p.cursor_visible = true;
            p.shader = at(&chain, 0, 1_500);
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

/// Green over the whole pane while the ripple shaders' trigger holds: the cursor width moved
/// by at least half the wider of the two rects, less than 150 ms of pane time ago.
const WIDTH_CHANGE_PROBE: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    float widthChange = abs(iCurrentCursor.z - iPreviousCursor.z);
    float threshold = 0.5 * max(iCurrentCursor.z, iPreviousCursor.z);
    bool animating = (iTime - iTimeCursorChange) / 0.15 < 1.0;
    fragColor = widthChange >= threshold && animating
        ? vec4(0.0, 1.0, 0.0, 1.0)
        : texture(iChannel0, fragCoord / iResolution.xy);
}";

/// `p` with the cursor style the pane draws for the snapshot's DECSCUSR shape (focused).
fn styled(mut p: FrameParams, snap: &Snapshot) -> FrameParams {
    p.cursor_style = match snap.cursor().expect("cursor").shape {
        CursorShape::Block => CursorStyle::Block,
        CursorShape::BlockHollow => CursorStyle::Hollow,
        CursorShape::Bar => CursorStyle::Bar,
        CursorShape::Underline => CursorStyle::Underline,
    };
    p
}

#[test]
fn shader_cursor_shape_change_in_place_fires_the_width_change_trigger() {
    let api = GlApi::Gl33Core;
    let (mut fx, mut term, mut snap) = scene(api);
    let (lib, chain) = library_with(&fx, &[inline(WIDTH_CHANGE_PROBE)]);
    let passes = &shaded::steps(&lib, &chain).expect("ready");
    let corner = (0, 0);
    let fired = |fx: &mut fixture::Fixture, snap: &Snapshot, seq, ms| {
        let mut p = styled(fx.params(snap), snap);
        p.cursor_visible = true;
        p.shader = at(&chain, seq, ms);
        let (_, img) = fx.draw_shaded(snap, &p, passes);
        px(&img, corner) == [0, 255, 0, 255]
    };
    // Block from the start; the first frame's change from the zero rect has died out by 500 ms.
    refresh(&mut term, &mut snap, b"\x1b[2;5H\x1b[2 q");
    fired(&mut fx, &snap, 0, 0);
    assert!(!fired(&mut fx, &snap, 1, 500), "no change, no trigger");
    // Insert mode as vim's t_SI and Neovim send it: same cell, block to bar.
    refresh(&mut term, &mut snap, b"\x1b[?25l\x1b[6 q\x1b[?25h");
    assert!(
        fired(&mut fx, &snap, 2, 1_000),
        "block to bar fires at once"
    );
    assert!(fired(&mut fx, &snap, 3, 1_100), "and still 100 ms later");
    assert!(!fired(&mut fx, &snap, 4, 1_200), "and is over after 150 ms");
    // Back to normal mode: bar to block.
    refresh(&mut term, &mut snap, b"\x1b[2 q");
    assert!(fired(&mut fx, &snap, 5, 2_000), "bar to block fires");
    assert!(!fired(&mut fx, &snap, 6, 2_200), "once");
}

#[test]
fn shader_ripple_cursor_rings_on_a_block_to_bar_change() {
    let api = GlApi::Gl33Core;
    let (mut fx, mut term, mut snap) = scene(api);
    let (lib, chain) = library_with(&fx, &[corpus("ripple_cursor.glsl")]);
    let passes = &shaded::steps(&lib, &chain).expect("ready");
    let draw = |fx: &mut fixture::Fixture, snap: &Snapshot, seq, ms| {
        let mut p = styled(fx.params(snap), snap);
        p.cursor_visible = true;
        p.shader = at(&chain, seq, ms);
        fx.draw_shaded(snap, &p, passes).1
    };
    refresh(&mut term, &mut snap, b"\x1b[2;5H\x1b[2 q");
    draw(&mut fx, &snap, 0, 0);
    draw(&mut fx, &snap, 1, 500);
    refresh(&mut term, &mut snap, b"\x1b[6 q");
    draw(&mut fx, &snap, 2, 1_000);
    let ringing = draw(&mut fx, &snap, 3, 1_040);
    let settled = draw(&mut fx, &snap, 4, 1_500);
    assert!(
        worst_diff(&ringing, &settled) > 8,
        "40 ms after the bar replaced the block, the ripple shows around the cursor"
    );
}

#[test]
fn shader_cursor_width_change_is_judged_frame_to_frame() {
    let api = GlApi::Gl33Core;
    let (mut fx, mut term, mut snap) = scene(api);
    let (lib, chain) = library_with(&fx, &[inline(WIDTH_CHANGE_PROBE)]);
    let passes = &shaded::steps(&lib, &chain).expect("ready");
    let fired = |fx: &mut fixture::Fixture, snap: &Snapshot, seq, ms| {
        let mut p = styled(fx.params(snap), snap);
        p.cursor_visible = true;
        p.shader = at(&chain, seq, ms);
        let (_, img) = fx.draw_shaded(snap, &p, passes);
        px(&img, (0, 0)) == [0, 255, 0, 255]
    };
    refresh(&mut term, &mut snap, b"\x1b[2;5H\x1b[2 q");
    fired(&mut fx, &snap, 0, 0);
    // Block to bar, then a move a frame later (a shell redrawing its prompt): the move is
    // the newest change, bar to bar, so the width trigger ends early, as in Ghostty.
    refresh(&mut term, &mut snap, b"\x1b[6 q");
    assert!(fired(&mut fx, &snap, 1, 1_000), "the shape change fires");
    refresh(&mut term, &mut snap, b"\x1b[3;8H");
    assert!(
        !fired(&mut fx, &snap, 2, 1_005),
        "the next frame's move replaces it"
    );
    // Both in one frame: the drawn rect goes from block to a bar elsewhere, which fires.
    refresh(&mut term, &mut snap, b"\x1b[2 q");
    fired(&mut fx, &snap, 3, 2_000);
    refresh(&mut term, &mut snap, b"\x1b[6 q\x1b[1;2H");
    assert!(
        fired(&mut fx, &snap, 4, 3_000),
        "shape change and move in one frame fire"
    );
}
