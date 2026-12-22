//! Tililix layers on a real context: what `background()`, the text lay, the cursor lay and
//! `front()` paint, the opacity limit, the pond through scheme-coloured cells, Kitty images
//! under cell colours, Ghostty passes among the front steps, and a pane with a header strip:
//! every step covers the whole pane while the cell helpers keep finding the characters.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use fixture::{near, px, refresh, Fixture, BACKGROUND, KITTY_LAYERS};
use shaded::{
    assert_tililix_golden, at, inline, library_with, scene, steps, BLUE_POND, PASSTHROUGH,
};
use tililix_render::compat::Snapshot;
use tililix_render::frame::FrameRenderer;
use tililix_render::testing::apis_under_test;

/// Opaque red behind the text.
const RED_POND: &str = "#pragma tililix
vec4 background(vec2 fragCoord, vec4 picture) {
    return vec4(1.0, 0.0, 0.0, 1.0);
}
";
/// White where the text layer has ink (cell colours included), black elsewhere: `front()`
/// sees the text picture.
const INK_FRONT: &str = "#pragma tililix
vec4 front(vec2 fragCoord, vec4 picture) {
    float ink = texture(tililixText, fragCoord / tililixPassSize).a;
    return vec4(vec3(ink), 1.0);
}
";
/// Opaque green in front of everything.
const GREEN_FRONT: &str = "#pragma tililix
vec4 front(vec2 fragCoord, vec4 picture) {
    return vec4(0.0, 1.0, 0.0, 1.0);
}
";
/// The picture unchanged: the base shows wherever the text layer is clear.
const SAME_BACKGROUND: &str = "#pragma tililix
vec4 background(vec2 fragCoord, vec4 picture) {
    return picture;
}
";
/// A Ghostty pass clearing the top half (y up) and keeping the bottom one.
const CLEAR_TOP: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = fragCoord.y > iResolution.y * 0.5 ? vec4(0.0) : texture(iChannel0, fragCoord / iResolution.xy);
}
";

const BLUE: [u8; 4] = [0, 0, 255, 255];

/// One shaded frame of `sources` over `snap`, read back.
fn shaded_frame(
    fx: &mut Fixture,
    snap: &Snapshot,
    p: &mut tililix_render::types::FrameParams,
    sources: &[&str],
) -> golden_common::Image {
    let sources: Vec<_> = sources.iter().map(|text| inline(text)).collect();
    let (lib, chain) = library_with(fx, &sources);
    p.shader = at(&chain, 0, 0);
    let (stats, img) = fx.draw_shaded(snap, p, &steps(&lib, &chain).expect("ready"));
    assert!(stats.shader_passes >= 1, "{:?}: {stats:?}", fx.api);
    img
}

#[test]
fn tililix_golden_background_paints_behind_the_text() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut p = fx.params(&snap);
        p.cursor_visible = true;
        let img = shaded_frame(&mut fx, &snap, &mut p, &[BLUE_POND]);
        assert_eq!(
            px(&img, fx.center(&p, 1, 15)),
            BLUE,
            "{api:?}: an empty cell shows it"
        );
        let run = px(&img, fx.center(&p, 0, 11));
        assert!(
            run != BLUE && run[3] == 255,
            "{api:?}: a coloured cell covers it: {run:?}"
        );
        let cursor = px(&img, fx.center(&p, 2, 5));
        assert!(
            cursor != BLUE && cursor[3] == 255,
            "{api:?}: the cursor is laid over: {cursor:?}"
        );
        assert_tililix_golden("background_only", api, &img);
    }
}

#[test]
fn the_opacity_limit_keeps_a_see_through_profile_see_through_where_there_is_no_text() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut p = fx.params(&snap);
        p.background.alpha = 0.8;
        let img = shaded_frame(&mut fx, &snap, &mut p, &[RED_POND]);
        let empty = px(&img, fx.center(&p, 1, 15));
        assert!(near(empty, [204, 0, 0, 204], 1), "{api:?}: {empty:?}");
        assert_eq!(
            px(&img, fx.center(&p, 0, 11))[3],
            255,
            "{api:?}: a coloured cell stays solid"
        );
    }
}

#[test]
fn tililix_golden_front_reads_the_text_picture() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut p = fx.params(&snap);
        let img = shaded_frame(&mut fx, &snap, &mut p, &[INK_FRONT]);
        assert_eq!(
            px(&img, fx.center(&p, 1, 15)),
            [0, 0, 0, 255],
            "{api:?}: no ink"
        );
        assert_eq!(
            px(&img, fx.center(&p, 0, 11)),
            [255, 255, 255, 255],
            "{api:?}: a cell colour is ink"
        );
        assert_tililix_golden("front_over_text", api, &img);
    }
}

#[test]
fn tililix_golden_the_pond_shows_through_cells_in_the_scheme_colour_only() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.terminal(2, 10);
        let mut snap = Snapshot::new();
        let [r, g, b] = BACKGROUND;
        let bytes = format!(
            "\x1b[48;2;{r};{g};{b}m    \x1b[48;2;{r};{g};{}m    \x1b[0m",
            b + 1
        );
        refresh(&mut term, &mut snap, bytes.as_bytes());
        let mut p = fx.params(&snap);
        let img = shaded_frame(&mut fx, &snap, &mut p, &[BLUE_POND]);
        assert_eq!(
            px(&img, fx.center(&p, 0, 1)),
            BLUE,
            "{api:?}: the scheme colour is clear"
        );
        let off = px(&img, fx.center(&p, 0, 5));
        assert_eq!(
            off,
            [r, g, b + 1, 255],
            "{api:?}: one shade off covers the pond"
        );
        assert_tililix_golden("pond", api, &img);
    }
}

#[test]
fn kitty_images_under_the_cells_show_through_scheme_coloured_cells() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.kitty_terminal(3, 20);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, KITTY_LAYERS[0]);
        let [r, g, b] = BACKGROUND;
        refresh(
            &mut term,
            &mut snap,
            format!("\x1b[1;1H\x1b[48;2;{r};{g};{b}m  \x1b[0m").as_bytes(),
        );
        let mut p = fx.params(&snap);
        let plain = shaded_frame(&mut fx, &snap, &mut p, &[PASSTHROUGH]);
        assert_eq!(
            px(&plain, fx.center(&p, 0, 0)),
            [r, g, b, 255],
            "{api:?}: Ghostty only: the cell hides it"
        );
        let pond = shaded_frame(&mut fx, &snap, &mut p, &[SAME_BACKGROUND]);
        assert_eq!(
            px(&pond, fx.center(&p, 0, 0)),
            [255, 0, 0, 255],
            "{api:?}: Tililix: the image shows"
        );
    }
}

#[test]
fn ghostty_passes_run_in_list_order_among_front_steps() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut p = fx.params(&snap);
        let img = shaded_frame(&mut fx, &snap, &mut p, &[RED_POND, CLEAR_TOP]);
        let (w, h) = p.size_px;
        assert_eq!(
            px(&img, (w / 2, 2)),
            [0, 0, 0, 0],
            "{api:?}: the Ghostty pass ran after the background"
        );
        assert_eq!(
            px(&img, (w - 2, h - 2)),
            [255, 0, 0, 255],
            "{api:?}: the bottom half kept"
        );
    }
}

/// Warps nothing (ink comes from where it is); a frame with it still repaints its pictures.
const STILL_WARP: &str = "#pragma tililix
vec2 warp(vec2 fragCoord) {
    return fragCoord;
}
";

#[test]
fn pictures_are_repainted_every_frame_while_letters_may_move() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let first_params = fx.params(&snap);
        let draws = |fx: &mut Fixture, sources: &[&str]| -> (u32, u32) {
            let sources: Vec<_> = sources.iter().map(|text| inline(text)).collect();
            let (lib, chain) = library_with(fx, &sources);
            let stack = steps(&lib, &chain).expect("ready");
            let mut p = first_params.clone();
            p.shader = at(&chain, 0, 0);
            let first = fx.frame_shaded(&snap, &p, &stack).draw_calls;
            p.shader = at(&chain, 1, 16);
            (first, fx.frame_shaded(&snap, &p, &stack).draw_calls)
        };
        let (first, still) = draws(&mut fx, &[BLUE_POND]);
        assert!(
            still < first,
            "{api:?}: still pictures are reused ({first} then {still})"
        );
        let (first, warping) = draws(&mut fx, &[BLUE_POND, STILL_WARP]);
        assert_eq!(
            warping, first,
            "{api:?}: with a warp they are painted every frame"
        );
    }
}

/// Translucent green everywhere Tililix's cursor picture is empty.
const GREEN_GLOW: &str = "#pragma tililix
vec4 cursor(vec2 fragCoord, vec4 picture) {
    return picture.a > 0.0 ? picture : vec4(0.0, 0.25, 0.0, 0.25);
}
";
/// Doubles a translucent cursor layer: reads the previous `cursor()` step's result.
const MORE_GLOW: &str = "#pragma tililix
vec4 cursor(vec2 fragCoord, vec4 picture) {
    return picture.a > 0.0 && picture.a < 1.0 ? picture * 2.0 : picture;
}
";

#[test]
fn tililix_golden_cursor_steps_chain_and_lay_over_the_text() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut p = fx.params(&snap);
        p.cursor_visible = true;
        let plain = shaded_frame(&mut fx, &snap, &mut p, &[SAME_BACKGROUND]);
        let glow = shaded_frame(&mut fx, &snap, &mut p, &[GREEN_GLOW]);
        let doubled = shaded_frame(&mut fx, &snap, &mut p, &[GREEN_GLOW, MORE_GLOW]);
        let empty = fx.center(&p, 1, 15);
        let (base, one, two) = (px(&plain, empty), px(&glow, empty), px(&doubled, empty));
        assert!(
            one[1] > base[1] && two[1] > one[1],
            "{api:?}: {base:?} {one:?} {two:?}"
        );
        let cursor = fx.center(&p, 2, 5);
        assert_eq!(
            px(&glow, cursor),
            px(&plain, cursor),
            "{api:?}: the cursor itself is kept"
        );
        assert_tililix_golden("cursor_glow", api, &glow);
    }
}

#[test]
fn tililix_golden_a_ghostty_pass_limits_the_front_steps_after_it() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut p = fx.params(&snap);
        let (w, h) = p.size_px;
        let (top, bottom) = ((w / 2, 2), (w - 2, h - 2));
        let alone = shaded_frame(&mut fx, &snap, &mut p, &[RED_POND, GREEN_FRONT]);
        assert_eq!(
            px(&alone, top),
            [0, 255, 0, 255],
            "{api:?}: an opaque front on an opaque profile"
        );
        let img = shaded_frame(&mut fx, &snap, &mut p, &[RED_POND, CLEAR_TOP, GREEN_FRONT]);
        assert_eq!(
            px(&img, top),
            [0, 0, 0, 0],
            "{api:?}: the Ghostty pass cleared it, so the limit is 0"
        );
        assert_eq!(px(&img, bottom), [0, 255, 0, 255], "{api:?}");
        assert_tililix_golden("ghostty_then_front", api, &img);
    }
}

/// White when the grid and the renderer's facts read as the scene says: first cell `r`, 20×3
/// cells, cursor after `three`, no history.
const FACTS_PROBE: &str = "#pragma tililix
vec4 background(vec2 fragCoord, vec4 picture) {
    TililixCell first = tililixCell(ivec2(0, 0));
    bool grid = first.codepoint == 114u && tililixGridSize == ivec2(20, 3);
    bool cell = tililixCellSize.x > 0.0 && tililixCursorCell == ivec2(5, 2);
    bool scroll = tililixScrollbackRows == 0 && tililixScrollOffset == 0;
    return vec4(grid ? 1.0 : 0.0, cell ? 1.0 : 0.0, scroll ? 1.0 : 0.0, 1.0);
}
";

#[test]
fn the_grid_and_the_frame_facts_reach_a_shader_that_reads_the_grid() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let p0 = fx.params(&snap);
        let (lib, chain) = library_with(&fx, &[inline(FACTS_PROBE)]);
        let stack = steps(&lib, &chain).expect("ready");
        let mut p = p0.clone();
        p.shader = at(&chain, 0, 0);
        let (stats, img) = fx.draw_shaded(&snap, &p, &stack);
        assert_eq!(
            px(&img, fx.center(&p, 1, 15)),
            [255, 255, 255, 255],
            "{api:?}"
        );
        assert_eq!(
            stats.grid_upload_bytes,
            20 * 3 * 16,
            "{api:?}: every row once"
        );
        p.shader = at(&chain, 1, 16);
        let (still, _) = fx.draw_shaded(&snap, &p, &stack);
        assert_eq!(
            still.grid_upload_bytes, 0,
            "{api:?}: a still frame sends nothing"
        );
        let mut pond = p0.clone();
        let (pond_lib, pond_chain) = library_with(&fx, &[inline(BLUE_POND)]);
        pond.shader = at(&pond_chain, 0, 0);
        let (none, _) =
            fx.draw_shaded(&snap, &pond, &steps(&pond_lib, &pond_chain).expect("ready"));
        assert_eq!(none.grid_upload_bytes, 0, "{api:?}: no step reads the grid");
    }
}

#[test]
fn the_cell_grid_is_freed_once_no_step_reads_it() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let p0 = fx.params(&snap);
        let (lib, chain) = library_with(&fx, &[inline(FACTS_PROBE)]);
        let (pond_lib, pond_chain) = library_with(&fx, &[inline(BLUE_POND)]);
        let (grid, pond) = (
            steps(&lib, &chain).expect("ready"),
            steps(&pond_lib, &pond_chain).expect("ready"),
        );
        let (mut reading, mut blind) = (p0.clone(), p0.clone());
        reading.shader = at(&chain, 0, 0);
        blind.shader = at(&pond_chain, 0, 0);
        fx.frame_shaded(&snap, &blind, &pond);
        let without = fx.renderer.memory();
        fx.frame_shaded(&snap, &reading, &grid);
        let with = fx.renderer.memory();
        assert_eq!(
            (with.textures, with.texture_bytes),
            (without.textures + 1, without.texture_bytes + 20 * 3 * 16),
            "{api:?}: the grid's texture"
        );
        fx.frame_shaded(&snap, &blind, &pond);
        assert_eq!(
            fx.renderer.memory(),
            without,
            "{api:?}: freed when no step reads it"
        );
        fx.frame_shaded(&snap, &reading, &grid);
        fx.frame(&snap, &p0);
        let unshaded = fx.renderer.memory().textures;
        fx.frame_shaded(&snap, &reading, &grid);
        fx.hide(None);
        fx.frame(&snap, &p0);
        assert_eq!(
            fx.renderer.memory().textures,
            unshaded,
            "{api:?}: an unshaded frame frees it"
        );
    }
}

/// Per pixel: red = the low byte of the character `tililixCellAt` finds, green = its column,
/// blue = its row when `tililixCellRect` of that cell holds the pixel (0 when it does not).
const CELL_PROBE: &str = "#pragma tililix
vec4 front(vec2 fragCoord, vec4 picture) {
    ivec2 cell = tililixCellAt(fragCoord);
    vec4 r = tililixCellRect(cell);
    bool inside = all(greaterThanEqual(fragCoord, r.xy)) && all(lessThan(fragCoord, r.xy + r.zw));
    TililixCell c = tililixCell(cell);
    float row = inside ? 0.5 + float(cell.y & 3) / 8.0 : 0.0;
    return vec4(float(c.codepoint & 255u) / 255.0, float(cell.x & 15) / 15.0, row, 1.0);
}
";

/// The cell helpers map every pixel of the cell area to the same character with or without
/// a header strip (34 px at scale 1, 43 and 51 px at 1.25 and 1.5), and the strip, which the
/// shader covers too, holds no character.
#[test]
fn the_cell_helpers_find_the_same_characters_below_a_header_strip() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut flat = fx.params(&snap);
        let want = shaded_frame(&mut fx, &snap, &mut flat, &[CELL_PROBE]);
        assert!(
            px(&want, fx.center(&flat, 0, 0))[0] > 0,
            "{api:?}: the first cell holds a character"
        );
        for inset in [34, 43, 51] {
            let mut p = fx.params(&snap);
            p.top_inset_px = inset;
            p.size_px.1 += inset;
            let img = shaded_frame(&mut fx, &snap, &mut p, &[CELL_PROBE]);
            let below = (img.width * inset * 4) as usize;
            assert_eq!(
                &img.pixels[below..],
                &want.pixels[..],
                "{api:?}: {inset} px strip"
            );
            let strip = px(&img, (1, 1));
            assert_eq!(strip[0], 0, "{api:?}: no character above the grid");
            assert!(strip[2] > 0, "{api:?}: the strip is shaded: {strip:?}");
        }
    }
}

/// A Ghostty step after a Tililix one reads and writes the whole pane: its top half takes in
/// the header strip.
#[test]
fn a_ghostty_step_in_a_tililix_stack_covers_the_whole_pane() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut p = fx.params(&snap);
        p.top_inset_px = 34;
        p.size_px.1 += 34;
        let (w, h) = p.size_px;
        let img = shaded_frame(&mut fx, &snap, &mut p, &[RED_POND, CLEAR_TOP]);
        for (xy, want, what) in [
            (
                (w - 2, 2),
                [0, 0, 0, 0],
                "the strip is in the cleared top half",
            ),
            (
                (w - 2, h / 2 - 2),
                [0, 0, 0, 0],
                "just above the pane's middle",
            ),
            (
                (w - 2, h / 2 + 2),
                [255, 0, 0, 255],
                "just below it: the pond",
            ),
        ] {
            assert_eq!(px(&img, xy), want, "{api:?}: {what}");
        }
    }
}

/// The pond fills the strip of a see-through profile, which the opacity limit keeps as
/// see-through as the cells without text.
#[test]
fn the_pond_and_the_opacity_limit_cover_the_header_strip() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut p = fx.params(&snap);
        p.top_inset_px = 34;
        p.size_px.1 += 34;
        p.background.alpha = 0.8;
        let img = shaded_frame(&mut fx, &snap, &mut p, &[RED_POND]);
        for xy in [(1, 1), (p.size_px.0 - 2, 33), fx.center(&p, 1, 15)] {
            let got = px(&img, xy);
            assert!(near(got, [204, 0, 0, 204], 1), "{api:?} at {xy:?}: {got:?}");
        }
    }
}

/// Pass size, `iResolution`, pane-sized buffers and `tililixCellArea` as a pane with a 34 px
/// strip has them: white when all hold.
fn pane_probe(w: u32, h: u32, cells_h: u32) -> String {
    format!(
        "#pragma tililix
#pragma tililix buffer A precision 16
vec4 bufferA(vec2 fragCoord) {{ return vec4(1.0); }}
vec4 front(vec2 fragCoord, vec4 picture) {{
    bool sized = textureSize(BufferA, 0) == ivec2({w}, {h});
    bool drawn = tililixPassSize == vec2({w}.0, {h}.0) && iResolution.xy == tililixPassSize;
    bool area = tililixCellArea == vec4(0.0, 0.0, {w}.0, {cells_h}.0);
    return vec4(sized ? 1.0 : 0.0, drawn ? 1.0 : 0.0, area ? 1.0 : 0.0, 1.0);
}}
"
    )
}

#[test]
fn passes_and_pane_sized_buffers_cover_the_pane_and_the_cell_area_is_below_the_strip() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut p = fx.params(&snap);
        p.top_inset_px = 34;
        p.size_px.1 += 34;
        let (w, h) = p.size_px;
        let probe = pane_probe(w, h, h - 34);
        let img = shaded_frame(&mut fx, &snap, &mut p, &[&probe]);
        assert_eq!(px(&img, (1, 1)), [255; 4], "{api:?}");
    }
}
