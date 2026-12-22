//! Letter moves and warps as images: a moved letter lands far away whole, ligatures and wide
//! characters move as one piece with their decorations, cell backgrounds, selection and Kitty
//! images stay, the pane edge clips (the header strip is inside the pane), a warp bends the
//! whole text layer and finds no ink outside the pane, moves and warps land the same below a
//! header strip, and the cursor follows its cell.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/moves.rs"]
mod moves;

use fixture::{luma, near, px, refresh, Fixture, KITTY_LAYERS};
use golden_common::Image;
use moves::{all_down, assert_moves_golden, letters, slide_left, stack};
use tililix_render::compat::testing::Term;
use tililix_render::compat::Snapshot;
use tililix_render::gl::GlApi;
use tililix_render::testing::apis_under_test;
use tililix_render::types::{CursorStyle, FrameParams};

const POINTS: f64 = 14.0;

/// One pane: fixture (Fira Code 14 pt, Kitty graphics on), terminal and snapshot.
struct Scene {
    fx: Fixture,
    _term: Term,
    snap: Snapshot,
}

/// `bytes` on `rows` × `cols` cells.
fn scene(api: GlApi, (rows, cols): (usize, usize), bytes: &[u8]) -> Scene {
    let fx = Fixture::new(api, "Fira Code", POINTS);
    let mut term = fx.kitty_terminal(rows, cols);
    let mut snap = Snapshot::new();
    refresh(&mut term, &mut snap, bytes);
    Scene {
        fx,
        _term: term,
        snap,
    }
}

impl Scene {
    /// Params of the fixture with the cursor hidden.
    fn params(&self) -> FrameParams {
        self.fx.params(&self.snap)
    }

    /// (unshaded frame, frame through `shaders`), both with `p`.
    fn draw(&mut self, shaders: &[String], p: &FrameParams) -> (Image, Image) {
        let (_, plain) = self.fx.draw(&self.snap, p);
        let stack = stack(&self.fx, shaders);
        let mut shaded = p.clone();
        shaded.shader = stack.at(1, 0);
        let (_, img) = self.fx.draw_shaded(&self.snap, &shaded, &stack.steps);
        (plain, img)
    }

    /// Bright ink pixels (luma > 120) of cell (row, col).
    fn ink(&self, p: &FrameParams, img: &Image, row: u32, col: u32) -> usize {
        self.fx.in_cell(p, img, row, col, |c| luma(c) > 120)
    }

    /// Strongly coloured pixels of cell (row, col): colour-emoji ink.
    fn colour(&self, p: &FrameParams, img: &Image, row: u32, col: u32) -> usize {
        let saturated = |c: [u8; 4]| {
            let (hi, lo) = (c[..3].iter().max(), c[..3].iter().min());
            hi.zip(lo).is_some_and(|(hi, lo)| hi - lo > 80)
        };
        self.fx.in_cell(p, img, row, col, saturated)
    }

    /// The pixel at cell (row, col)'s top-left corner (+1, +1).
    fn at(&self, p: &FrameParams, img: &Image, row: u32, col: u32) -> [u8; 4] {
        px(img, self.fx.corner(p, row, col))
    }
}

#[test]
fn tililix_moves_golden_one_letter_far() {
    for api in apis_under_test() {
        let mut sc = scene(api, (4, 10), b"Ab");
        let p = sc.params();
        let shader = letters(&sc.fx.metrics, &[((0, 0), (7, 3))]);
        let (_, img) = sc.draw(&[shader], &p);
        assert_eq!(sc.ink(&p, &img, 0, 0), 0, "{api:?}: A left its cell");
        assert!(
            sc.ink(&p, &img, 3, 7) > 5,
            "{api:?}: A landed 7 cells right, 3 down"
        );
        assert!(sc.ink(&p, &img, 0, 1) > 5, "{api:?}: b stayed");
        assert_moves_golden("one_letter_far", &img);
    }
}

#[test]
fn tililix_moves_golden_ligature_and_wide_move_whole() {
    for api in apis_under_test() {
        // `=>` (Fira Code inks it from its last cell), a blank, a two-cell emoji.
        let mut sc = scene(api, (2, 6), "=> 😀".as_bytes());
        let p = sc.params();
        let shader = letters(&sc.fx.metrics, &[((0, 0), (0, 1)), ((3, 0), (0, 1))]);
        let (_, img) = sc.draw(&[shader], &p);
        let row = |r| sc.ink(&p, &img, r, 0) + sc.ink(&p, &img, r, 1);
        assert_eq!(
            row(0),
            0,
            "{api:?}: the ligature left by its first cell's shift"
        );
        assert!(row(1) > 10, "{api:?}: the ligature landed one row down");
        let emoji = |r| sc.colour(&p, &img, r, 3) + sc.colour(&p, &img, r, 4);
        assert_eq!(emoji(0), 0, "{api:?}: the emoji left");
        assert!(emoji(1) > 20, "{api:?}: the emoji landed one row down");
        assert_moves_golden("ligature_and_wide", &img);
    }
}

#[test]
fn tililix_moves_golden_decorations_follow() {
    for api in apis_under_test() {
        let mut sc = scene(api, (4, 12), b"\x1b[4mAB\x1b[0m\r\nhttp://a.b");
        let mut p = sc.params();
        p.hovered_url = vec![(1, 0, 10)];
        let shader = all_down(&sc.fx.metrics);
        let (_, img) = sc.draw(&[shader], &p);
        let m = sc.fx.metrics;
        let lit = |row: u32, cols: std::ops::Range<u32>| {
            let y = row * m.height + m.underline_position;
            (cols.start * m.width..cols.end * m.width)
                .filter(|&x| luma(px(&img, (x, y))) > 120)
                .count() as u32
        };
        assert_eq!(lit(0, 0..2), 0, "{api:?}: no underline left in row 0");
        assert!(
            lit(1, 0..2) >= m.width,
            "{api:?}: AB's underline moved to row 1"
        );
        assert_eq!(lit(1, 2..10), 0, "{api:?}: the URL underline left row 1");
        assert!(
            lit(2, 0..10) >= 8 * m.width,
            "{api:?}: the URL underline moved to row 2"
        );
        assert_moves_golden("decorations_follow", &img);
    }
}

#[test]
fn tililix_moves_golden_backgrounds_selection_and_images_stay() {
    for api in apis_under_test() {
        let mut bytes = b"\x1b[1;9H\x1b[48;2;200;30;40m  \x1b[0m\x1b[2;1HXY".to_vec();
        KITTY_LAYERS.iter().for_each(|l| bytes.extend_from_slice(l));
        let mut sc = scene(api, (4, 10), &bytes);
        sc.snap.set_selection(Some(((3, 0), (3, 4))));
        let p = sc.params();
        let shader = all_down(&sc.fx.metrics);
        let (plain, img) = sc.draw(&[shader], &p);
        for (row, col, what) in [
            (0, 8, "cell background"),
            (0, 0, "image below the backgrounds"),
            (0, 3, "image below the text"),
            (0, 6, "image above the text"),
            (3, 1, "selection"),
        ] {
            let (want, got) = (sc.at(&p, &plain, row, col), sc.at(&p, &img, row, col));
            assert!(
                near(got, want, 2),
                "{api:?}: {what} moved: {got:?} vs {want:?}"
            );
        }
        assert_eq!(sc.ink(&p, &img, 1, 0), 0, "{api:?}: X left row 1");
        assert!(sc.ink(&p, &img, 2, 0) > 5, "{api:?}: X moved to row 2");
        assert_moves_golden("static_layers", &img);
    }
}

#[test]
fn tililix_moves_golden_clip_at_the_pane_edge() {
    for api in apis_under_test() {
        let mut sc = scene(api, (3, 10), b"AB");
        let mut p = sc.params();
        p.top_inset_px = 34;
        p.size_px.1 += 34;
        let shader = letters(&sc.fx.metrics, &[((0, 0), (0, -2)), ((1, 0), (20, 0))]);
        let (_, img) = sc.draw(&[shader], &p);
        let header = (img.width * 34 * 4) as usize;
        let lit = |pixels: &[u8]| {
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|c| luma(**c) > 120)
                .count()
        };
        assert!(
            lit(&img.pixels[..header]) > 5,
            "{api:?}: a letter moved up lands in the header strip, which shaders cover"
        );
        let lit = img.pixels[header..]
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|c| luma(**c) > 120)
            .count();
        assert_eq!(lit, 0, "{api:?}: letters moved out of the pane are clipped");
        assert_moves_golden("clip_at_the_edge", &img);
    }
}

/// A shader warping the text one row down (the ink of each pixel is one row higher, y up).
fn warp_down(m: &tililix_render::types::CellMetrics) -> String {
    format!(
        "#pragma tililix\nvec2 warp(vec2 fragCoord) {{\n    return fragCoord + vec2(0.0, {:.1});\n}}\n",
        m.height as f32
    )
}

/// Letter moves and warps act on the text where it is drawn, below the header strip: at any
/// strip height (34 px at scale 1, 43 and 51 px at 1.25 and 1.5), the cell area of the shaded
/// frame equals the frame of a pane without a strip.
#[test]
fn moves_and_warps_land_the_same_below_a_header_strip() {
    for api in apis_under_test() {
        let mut sc = scene(api, (3, 6), b"AB\r\nCD");
        let flat = sc.params();
        for (what, shader) in [
            ("letters", all_down(&sc.fx.metrics)),
            ("warp", warp_down(&sc.fx.metrics)),
        ] {
            let (_, want) = sc.draw(std::slice::from_ref(&shader), &flat);
            assert_eq!(
                sc.ink(&flat, &want, 0, 0),
                0,
                "{api:?} {what}: A left row 0"
            );
            assert!(
                sc.ink(&flat, &want, 1, 0) > 5,
                "{api:?} {what}: A reached row 1"
            );
            for inset in [34, 43, 51] {
                let mut p = flat.clone();
                p.top_inset_px = inset;
                p.size_px.1 += inset;
                let (_, img) = sc.draw(std::slice::from_ref(&shader), &p);
                let below = (img.width * inset * 4) as usize;
                let worst = img.pixels[below..]
                    .iter()
                    .zip(&want.pixels)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap_or(0);
                assert!(
                    worst <= 1,
                    "{api:?} {what}, {inset} px strip: the cells differ by {worst}"
                );
            }
        }
    }
}

#[test]
fn tililix_moves_golden_warp_bends_the_text_layer() {
    for api in apis_under_test() {
        let bytes = b"\x1b[1;5H\x1b[48;2;200;30;40m  \x1b[0m\x1b[1;9H\x1b[48;2;30;40;200mAB\x1b[0m";
        let mut sc = scene(api, (2, 10), bytes);
        sc.snap.set_selection(Some(((1, 6), (1, 7))));
        let p = sc.params();
        let shader = slide_left(&sc.fx.metrics, 2);
        let (plain, img) = sc.draw(&[shader], &p);
        for ((row, col), (from_row, from_col), what) in [
            ((0, 2), (0, 4), "red background"),
            ((0, 3), (0, 5), "red background"),
            ((1, 4), (1, 6), "selection"),
            ((0, 6), (0, 8), "blue background"),
            (
                (0, 8),
                (1, 0),
                "ink from outside the pane (empty: the base)",
            ),
            (
                (0, 9),
                (1, 0),
                "ink from outside the pane (empty: the base)",
            ),
        ] {
            let (want, got) = (
                sc.at(&p, &plain, from_row, from_col),
                sc.at(&p, &img, row, col),
            );
            assert!(
                near(got, want, 2),
                "{api:?}: {what} at {row},{col}: {got:?} vs {want:?}"
            );
        }
        assert_moves_golden("warp_slide", &img);
    }
}

#[test]
fn tililix_moves_golden_cursor_on_an_empty_cell_follows() {
    for api in apis_under_test() {
        let mut sc = scene(api, (2, 10), b"ab");
        let mut p = sc.params();
        p.cursor_visible = true;
        p.cursor_style = CursorStyle::Block;
        let shader = letters(&sc.fx.metrics, &[((2, 0), (3, 0))]);
        let (plain, img) = sc.draw(&[shader], &p);
        let (cursor, base) = (sc.at(&p, &plain, 0, 2), sc.at(&p, &plain, 1, 0));
        assert!(
            !near(cursor, base, 8),
            "{api:?}: the plain frame draws the cursor"
        );
        assert!(
            near(sc.at(&p, &img, 0, 5), cursor, 2),
            "{api:?}: cursor moved 3 cells"
        );
        assert!(
            near(sc.at(&p, &img, 0, 2), base, 2),
            "{api:?}: its cell is empty"
        );
        assert_moves_golden("cursor_empty_cell", &img);
    }
}

#[test]
fn tililix_moves_golden_cursor_on_a_wide_second_half_follows_its_first_half() {
    for api in apis_under_test() {
        let mut sc = scene(api, (2, 6), "😀\x1b[1;2H".as_bytes());
        let mut p = sc.params();
        p.cursor_visible = true;
        p.cursor_style = CursorStyle::Block;
        let shader = letters(&sc.fx.metrics, &[((0, 0), (0, 1))]);
        let (plain, img) = sc.draw(&[shader], &p);
        let (cursor, base) = (sc.at(&p, &plain, 0, 1), sc.at(&p, &plain, 1, 3));
        assert!(
            !near(cursor, base, 8),
            "{api:?}: the plain frame draws the cursor"
        );
        assert!(
            near(sc.at(&p, &img, 1, 1), cursor, 2),
            "{api:?}: cursor moved with the emoji"
        );
        assert!(
            near(sc.at(&p, &img, 0, 1), base, 2),
            "{api:?}: nothing left in row 0"
        );
        assert_moves_golden("cursor_wide_second_half", &img);
    }
}

/// A warp taking ink from half the x: the picture stretches to twice its width.
fn halve_x() -> String {
    "#pragma tililix\nvec2 warp(vec2 fragCoord) {\n    return vec2(fragCoord.x * 0.5, fragCoord.y);\n}\n"
        .to_owned()
}

/// Whether cell (row, col)'s centre shows the red background of `RED_AT_COL_4`.
fn red(sc: &Scene, p: &FrameParams, img: &Image, row: u32, col: u32) -> bool {
    near(px(img, sc.fx.center(p, row, col)), [200, 30, 40, 255], 2)
}

const RED_AT_COL_4: &[u8] = b"\x1b[1;5H\x1b[48;2;200;30;40m \x1b[0m";

#[test]
fn tililix_moves_two_letter_shaders_add_their_shifts() {
    for api in apis_under_test() {
        let mut sc = scene(api, (3, 10), b"Ab");
        let p = sc.params();
        let m = sc.fx.metrics;
        let first = letters(&m, &[((0, 0), (3, 0))]);
        let second = letters(&m, &[((0, 0), (2, 1))]);
        let (_, img) = sc.draw(&[first, second], &p);
        assert_eq!(sc.ink(&p, &img, 0, 0), 0, "{api:?}: A left its cell");
        assert_eq!(
            sc.ink(&p, &img, 0, 3),
            0,
            "{api:?}: not the first shift alone"
        );
        assert!(
            sc.ink(&p, &img, 1, 5) > 5,
            "{api:?}: A moved by both shifts"
        );
    }
}

#[test]
fn tililix_moves_warps_apply_in_list_order() {
    for api in apis_under_test() {
        let mut sc = scene(api, (2, 10), RED_AT_COL_4);
        let p = sc.params();
        let (_, plain) = sc.fx.draw(&sc.snap, &p);
        assert!(red(&sc, &p, &plain, 0, 4), "{api:?}: the plain frame");
        let slide = slide_left(&sc.fx.metrics, 2);
        let (_, img) = sc.draw(&[slide.clone(), halve_x()], &p);
        let at = |col| red(&sc, &p, &img, 0, col);
        assert_eq!(
            [4, 5, 6, 7].map(at),
            [true, true, false, false],
            "{api:?}: the second warp reads the first one's picture"
        );
        let (_, img) = sc.draw(&[halve_x(), slide], &p);
        let at = |col| red(&sc, &p, &img, 0, col);
        assert_eq!(
            [4, 5, 6, 7].map(at),
            [false, false, true, true],
            "{api:?}: swapped, the other way round"
        );
    }
}

#[test]
fn tililix_moves_a_warp_bends_moved_letters_and_the_cursor() {
    for api in apis_under_test() {
        let mut sc = scene(api, (3, 10), b"a\x1b[1;3H");
        let mut p = sc.params();
        p.cursor_visible = true;
        p.cursor_style = CursorStyle::Block;
        let m = sc.fx.metrics;
        let moves = letters(&m, &[((0, 0), (4, 1)), ((2, 0), (3, 0))]);
        let (plain, img) = sc.draw(&[moves, slide_left(&m, 2)], &p);
        let (cursor, base) = (sc.at(&p, &plain, 0, 2), sc.at(&p, &plain, 2, 9));
        assert!(
            near(sc.at(&p, &img, 0, 3), cursor, 2),
            "{api:?}: cursor 2 + 3 - 2"
        );
        assert!(
            near(sc.at(&p, &img, 0, 2), base, 2),
            "{api:?}: its cell is empty"
        );
        assert!(
            sc.ink(&p, &img, 1, 2) > 5,
            "{api:?}: a at 0 + 4 - 2, one row down"
        );
        assert_eq!(sc.ink(&p, &img, 0, 0), 0, "{api:?}: a left its cell");
    }
}

/// A Tililix shader that leaves every layer as drawn.
const STILL: &str =
    "#pragma tililix\nvec4 front(vec2 fragCoord, vec4 picture) {\n    return picture;\n}\n";

#[test]
fn tililix_moves_letters_return_once_the_last_mover_leaves_the_stack() {
    for api in apis_under_test() {
        let mut sc = scene(api, (4, 10), b"Ab");
        let p = sc.params();
        let mover = letters(&sc.fx.metrics, &[((0, 0), (7, 3))]);
        let both = stack(&sc.fx, &[mover, STILL.to_owned()]);
        let mut shaded = p.clone();
        shaded.shader = both.at(1, 0);
        let (_, moved) = sc.fx.draw_shaded(&sc.snap, &shaded, &both.steps);
        assert_eq!(sc.ink(&p, &moved, 0, 0), 0, "{api:?}: A left its cell");
        let mut still = p.clone();
        still.shader = both.at(2, 16).map(|mut frame| {
            frame.stack.remove(0);
            frame
        });
        let (_, img) = sc.fx.draw_shaded(&sc.snap, &still, &both.steps[1..]);
        assert!(sc.ink(&p, &img, 0, 0) > 5, "{api:?}: A is back in place");
        assert_eq!(
            sc.ink(&p, &img, 3, 7),
            0,
            "{api:?}: nothing left where A had landed"
        );
    }
}
