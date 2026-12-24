//! A placement sized by its source pixels follows the cell size it was placed at: after a font
//! zoom it is drawn scaled by one factor, so it never covers more cells than it reserved.

mod display_support;

use display_support::{DEnv, TestView};
use proptest::prelude::*;
use tililix_engine::graphics::resolve::{KittyFrame, ResolvedPlacement};
use tililix_engine::graphics::scanner::{diacritics::diacritic, PlaceholderCell};
use tililix_engine::graphics::store::port::ScreenPort;
use tililix_engine::graphics::store::rig::FakeScreen;
use tililix_engine::storage::{Color, ScreenKey};
use tililix_engine::sync::Arc;

const CELL: (u32, u32) = (10, 20);

fn env(w: u32, h: u32, cell: (u32, u32)) -> DEnv<FakeScreen> {
    let mut e = DEnv::new(FakeScreen::new(24, 80, cell));
    e.px(1, w, h);
    e
}

fn put(e: &mut DEnv<FakeScreen>, keys: &str, row: u16, col: u16) {
    e.scr.set_cursor(row, col);
    e.p(&format!("{keys},C=1,q=2"));
}

/// Every entry the view shows when the cell size is `cell`, in list order.
fn shown(e: &mut DEnv<FakeScreen>, cell: (u32, u32)) -> Vec<ResolvedPlacement> {
    let mut view = TestView::new(&mut e.scr, 24, 80, cell);
    let mut out = Arc::new(KittyFrame::empty(ScreenKey::Primary));
    e.state.resolve(&mut view, &mut out).expect("ready");
    out.placements.clone()
}

fn dest(p: &ResolvedPlacement) -> (u32, u32) {
    (p.dest_w, p.dest_h)
}

#[test]
fn a_native_placement_is_one_to_one_at_its_own_cell_size() {
    let mut e = env(100, 50, CELL);
    put(&mut e, "i=1,p=1,X=3,Y=7", 2, 4);
    let p = shown(&mut e, CELL)[0];
    assert_eq!((dest(&p), p.offset_x, p.offset_y), ((100, 50), 3, 7));
    assert_eq!((p.cols, p.rows), (11, 3));
}

#[test]
fn a_native_placement_scales_with_the_cell_after_a_zoom_out() {
    let mut e = env(100, 50, CELL);
    put(&mut e, "i=1,p=1", 0, 0);
    let p = shown(&mut e, (5, 10))[0];
    assert_eq!(dest(&p), (50, 25));
    assert_eq!((p.cols, p.rows), (10, 3), "no more cells than at placement");
}

#[test]
fn a_native_placement_grows_with_the_cell_after_a_zoom_in() {
    let mut e = env(100, 50, CELL);
    put(&mut e, "i=1,p=1", 0, 0);
    let p = shown(&mut e, (20, 40))[0];
    assert_eq!(dest(&p), (200, 100));
    assert_eq!((p.cols, p.rows), (10, 3));
}

#[test]
fn the_smaller_ratio_wins_and_the_aspect_ratio_stays() {
    let mut e = env(100, 50, CELL);
    put(&mut e, "i=1,p=1", 0, 0);
    // Width ratio 0.5, height ratio 1.
    assert_eq!(dest(&shown(&mut e, (5, 20))[0]), (50, 25));
    // Width ratio 2, height ratio 0.5.
    assert_eq!(dest(&shown(&mut e, (20, 10))[0]), (50, 25));
}

#[test]
fn the_pixel_offsets_scale_with_the_same_factor() {
    let mut e = env(100, 50, CELL);
    put(&mut e, "i=1,p=1,X=4,Y=8", 0, 0);
    let p = shown(&mut e, (5, 10))[0];
    assert_eq!((p.offset_x, p.offset_y, dest(&p)), (2, 4, (50, 25)));
}

#[test]
fn a_placement_with_columns_or_rows_stays_cell_based() {
    let mut e = env(100, 50, CELL);
    put(&mut e, "i=1,p=1,c=4,r=2", 0, 0);
    put(&mut e, "i=1,p=2,c=4", 5, 0);
    put(&mut e, "i=1,p=3,r=2", 10, 0);
    let list = shown(&mut e, (5, 10));
    let by = |n: u32| {
        list.iter()
            .find(|p| p.key == DEnv::<FakeScreen>::key(1, n))
            .copied()
            .expect("listed")
    };
    assert_eq!(dest(&by(1)), (20, 20));
    assert_eq!(dest(&by(2)), (20, 10));
    assert_eq!(dest(&by(3)), (40, 20));
}

#[test]
fn a_relative_child_scales_with_its_parent_and_keeps_its_corner() {
    let mut e = env(100, 50, CELL);
    put(&mut e, "i=1,p=1", 3, 5);
    put(&mut e, "i=1,p=2,P=1,Q=1,H=2,V=1", 0, 0);
    let list = shown(&mut e, (5, 10));
    let (parent, child) = (list[0], list[1]);
    assert_eq!(dest(&parent), (50, 25));
    assert_eq!(dest(&child), (50, 25));
    assert_eq!((child.view_row, child.view_col), (4, 7), "cells, as before");
    assert_eq!(
        (
            child.view_row - parent.view_row,
            child.view_col - parent.view_col
        ),
        (1, 2)
    );
}

#[test]
fn a_replacement_takes_the_cell_size_of_the_moment() {
    let mut e = env(100, 50, CELL);
    put(&mut e, "i=1,p=1", 0, 0);
    e.scr.set_cell_px((5, 10));
    assert_eq!(dest(&shown(&mut e, (5, 10))[0]), (50, 25));
    put(&mut e, "i=1,p=1", 0, 0);
    assert_eq!(dest(&shown(&mut e, (5, 10))[0]), (100, 50), "1:1 again");
    assert_eq!(dest(&shown(&mut e, (10, 20))[0]), (200, 100));
}

#[test]
fn an_unknown_cell_size_at_placement_leaves_the_placement_native() {
    let mut e = env(100, 50, (0, 0));
    put(&mut e, "i=1,p=1", 0, 0);
    assert_eq!(dest(&shown(&mut e, (5, 10))[0]), (100, 50));
}

#[test]
fn placeholders_stay_cell_based() {
    let mut e = DEnv::new(FakeScreen::new(24, 80, (36, 80)));
    e.px(1, 500, 306);
    e.p("i=1,p=7,U=1,c=4,r=2,q=2");
    let marks: String = [diacritic(0).unwrap(), diacritic(0).unwrap()]
        .iter()
        .collect();
    let cell = |col: u16, marks: &str| {
        PlaceholderCell::new(col, Color::Rgb(0, 0, 1), Color::Rgb(0, 0, 7), marks)
    };
    let mut at = |cell_px: (u32, u32)| {
        let mut view = TestView::new(&mut e.scr, 24, 80, cell_px);
        let mut row = vec![cell(3, &marks)];
        row.extend((4..7).map(|c| cell(c, "")));
        view.cells.insert(2, row);
        let mut out = Arc::new(KittyFrame::empty(ScreenKey::Primary));
        e.state.resolve(&mut view, &mut out).expect("ready");
        out.placements[0]
    };
    let (big, small) = (at((36, 80)), at((18, 40)));
    assert_eq!((big.dest_w, small.dest_w), (144, 72));
    assert_eq!((big.dest_h, small.dest_h), (44, 22));
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 400, ..ProptestConfig::default() })]

    /// Whatever the new cell size, the placement stays inside the cells it reserved, keeps its
    /// aspect ratio, and is exactly its source size again at the cell size it was placed at.
    #[test]
    fn a_native_placement_never_outgrows_its_reserved_cells(
        (w, h) in (1_u32..300, 1_u32..300),
        placed in (4_u32..40, 4_u32..40),
        now in (2_u32..80, 2_u32..80),
        off in (0_u32..40, 0_u32..40),
    ) {
        let mut e = env(w, h, placed);
        put(&mut e, &format!("i=1,p=1,X={},Y={}", off.0, off.1), 0, 0);
        let at_placement = shown(&mut e, placed)[0];
        prop_assert_eq!(dest(&at_placement), (w, h));
        let (res_cols, res_rows) = (at_placement.cols, at_placement.rows);
        let p = shown(&mut e, now)[0];
        prop_assert!(p.cols <= res_cols && p.rows <= res_rows, "{:?} {} {}", p, res_cols, res_rows);
        // One factor: the width and height ratios agree up to a pixel of rounding.
        let skew = if p.dest_w == 1 || p.dest_h == 1 { 0 } else { (u64::from(p.dest_w) * u64::from(h)).abs_diff(u64::from(p.dest_h) * u64::from(w)) };
        prop_assert!(skew <= u64::from(w.max(h)), "skew {skew}");
        // Never past the placement's own span, in the new pixels (a side keeps one pixel).
        prop_assert!(p.dest_w == 1 || u64::from(p.dest_w) * u64::from(placed.0) <= u64::from(w) * u64::from(now.0));
        prop_assert!(p.dest_h == 1 || u64::from(p.dest_h) * u64::from(placed.1) <= u64::from(h) * u64::from(now.1));
        prop_assert_eq!(dest(&shown(&mut e, placed)[0]), (w, h));
    }
}
