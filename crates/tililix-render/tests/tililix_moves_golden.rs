//! Letter moves and warps as images: a moved letter lands far away whole, ligatures and wide
//! characters move as one piece with their decorations, cell backgrounds, selection and Kitty
//! images stay, the pane edge clips, a warp bends the whole text layer and finds no ink
//! outside the pane, and the cursor follows its cell.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/moves.rs"]
mod moves;

use fixture::{luma, near, px, refresh, Fixture, KITTY_LAYERS};
use golden_common::Image;
use moves::{all_down, assert_moves_golden, letters, slide_left, stack};
use tililix_render::gl::GlApi;
use tililix_render::testing::apis_under_test;
use tililix_render::types::{CursorStyle, FrameParams};
use tililix_vt::snapshot::Snapshot;
use tililix_vt::Terminal;

const POINTS: f64 = 14.0;

/// One pane: fixture (Fira Code 14 pt, Kitty graphics on), terminal and snapshot.
struct Scene {
    fx: Fixture,
    _term: Terminal,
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
