mod display_support;

use display_support::{DEnv, TestView};
use tililix_engine::graphics::display::geometry::Layer;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::resolve::{Kind, KittyFrame, NotReady};
use tililix_engine::graphics::store::port::ScreenPort;
use tililix_engine::graphics::store::rig::FakeScreen;
use tililix_engine::storage::ScreenKey;
use tililix_engine::sync::Arc;

const CELL: (u32, u32) = (10, 20);

fn env() -> DEnv<FakeScreen> {
    let mut e = DEnv::new(FakeScreen::new(24, 80, CELL));
    e.px(1, 100, 50); // 10 x 3 cells at native size
    e
}

fn put(e: &mut DEnv<FakeScreen>, keys: &str, row: u16, col: u16) {
    e.scr.set_cursor(row, col);
    e.p(&format!("{keys},C=1,q=2"));
}

fn frame() -> Arc<KittyFrame> {
    Arc::new(KittyFrame::empty(ScreenKey::Primary))
}

/// Resolves `e` into `out` over a 24 x 80 view with `CELL` pixel cells.
fn resolve(e: &mut DEnv<FakeScreen>, out: &mut Arc<KittyFrame>) -> Result<bool, NotReady> {
    let mut view = TestView::new(&mut e.scr, 24, 80, CELL);
    e.state.resolve(&mut view, out)
}

#[test]
fn a_fixed_placement_is_listed_with_its_geometry() {
    let mut e = env();
    put(&mut e, "i=1,p=1", 3, 5);
    let mut out = frame();
    assert_eq!(resolve(&mut e, &mut out), Ok(true));
    assert_eq!(out.placements.len(), 1);
    let p = &out.placements[0];
    assert_eq!((p.kind, p.layer, p.z), (Kind::Fixed, Layer::AboveText, 0));
    assert_eq!((p.view_row, p.view_col, p.cols, p.rows), (3, 5, 10, 3));
    assert_eq!(
        (p.dest_w, p.dest_h, p.offset_x, p.offset_y),
        (100, 50, 0, 0)
    );
    assert_eq!(
        (p.source.x, p.source.y, p.source.w, p.source.h),
        (0, 0, 100, 50)
    );
    assert_eq!(out.images.len(), 1);
    assert_eq!(out.screen, ScreenKey::Primary);
}

#[test]
fn a_placement_above_the_window_is_listed_while_one_row_of_it_shows() {
    let mut e = env();
    put(&mut e, "i=1,p=1", 0, 0);
    e.scr.scroll_up(1);
    let mut out = frame();
    resolve(&mut e, &mut out).unwrap();
    assert_eq!(
        (out.placements.len(), out.placements[0].view_row),
        (1, -1),
        "rows -1..1 cover row 0 and 1"
    );
    e.scr.scroll_up(2);
    resolve(&mut e, &mut out).unwrap();
    assert_eq!(
        out.placements.len(),
        0,
        "rows -3..-1 are all above the window"
    );
}

#[test]
fn a_placement_below_the_window_is_not_listed() {
    let mut e = env();
    put(&mut e, "i=1,p=1", 10, 0);
    put(&mut e, "i=1,p=2", 4, 0);
    let mut view = TestView::new(&mut e.scr, 5, 80, CELL);
    let mut out = frame();
    e.state.resolve(&mut view, &mut out).unwrap();
    let rows: Vec<i32> = out.placements.iter().map(|p| p.view_row).collect();
    assert_eq!(
        rows,
        vec![4],
        "row 4 is the last window row; row 10 is below it"
    );
}

#[test]
fn nothing_is_listed_while_the_cell_size_is_unknown() {
    let mut e = env();
    put(&mut e, "i=1,p=1", 0, 0);
    let mut view = TestView::new(&mut e.scr, 24, 80, (0, 0));
    let mut out = frame();
    e.state.resolve(&mut view, &mut out).unwrap();
    assert!(out.placements.is_empty());
}

#[test]
fn the_generation_moves_only_when_the_list_does() {
    let mut e = env();
    put(&mut e, "i=1,p=1", 0, 0);
    let mut out = frame();
    assert_eq!(resolve(&mut e, &mut out), Ok(true));
    let first = out.generation;
    assert_eq!(resolve(&mut e, &mut out), Ok(false));
    assert_eq!(out.generation, first);
    put(&mut e, "i=1,p=2", 4, 0);
    assert_eq!(resolve(&mut e, &mut out), Ok(true));
    assert!(out.generation > first);
    e.d("d=i,i=1");
    assert_eq!(resolve(&mut e, &mut out), Ok(true));
    assert!(out.placements.is_empty());
}

#[test]
fn a_change_that_leaves_the_list_equal_keeps_the_same_frame() {
    let mut e = env();
    put(&mut e, "i=1,p=1", 0, 0);
    let mut out = frame();
    resolve(&mut e, &mut out).unwrap();
    let kept = Arc::clone(&out);
    let mut view = TestView::new(&mut e.scr, 24, 80, CELL);
    view.extra_epoch = 1; // something outside the store changed; the list did not
    assert_eq!(e.state.resolve(&mut view, &mut out), Ok(false));
    assert!(
        Arc::ptr_eq(&kept, &out),
        "no copy-on-write for an equal list"
    );
}

#[test]
fn layers_then_z_then_image_then_placement_order_the_list() {
    let mut e = env();
    e.px(2, 100, 50);
    put(&mut e, "i=1,p=9,z=5", 0, 0);
    put(&mut e, "i=2,p=1,z=-1", 0, 0);
    put(&mut e, "i=1,p=3,z=-2000000000", 0, 0);
    put(&mut e, "i=2,p=2", 0, 0);
    put(&mut e, "i=1,p=2", 0, 0);
    let mut out = frame();
    resolve(&mut e, &mut out).unwrap();
    let order: Vec<(Layer, i32, u32)> = out
        .placements
        .iter()
        .map(|p| (p.layer, p.z, p.key.image.get()))
        .collect();
    assert_eq!(
        order,
        vec![
            (Layer::BelowBackground, -2_000_000_000, 1),
            (Layer::BelowText, -1, 2),
            (Layer::AboveText, 0, 1),
            (Layer::AboveText, 0, 2),
            (Layer::AboveText, 5, 1),
        ]
    );
}

#[test]
fn the_list_is_cut_at_1024_in_draw_order() {
    let limits = GraphicsLimits::default()
        .with_work_burst(16_000_000)
        .with_work_cap(16_000_000);
    let mut e = DEnv::with_limits(FakeScreen::new(24, 80, CELL), limits);
    e.px(1, 100, 50);
    for p in 1..=1_100 {
        put(&mut e, &format!("i=1,p={p}"), 0, 0);
    }
    let mut out = frame();
    resolve(&mut e, &mut out).unwrap();
    assert_eq!(out.placements.len(), 1_024);
    assert_eq!(
        out.placements.last().map(|p| p.key.slot),
        Some(tililix_engine::graphics::placement::PlacementSlot::External(1_024))
    );
}

#[test]
fn ten_thousand_placements_resolve_to_the_cut() {
    let limits = GraphicsLimits::default()
        .with_work_burst(16_000_000)
        .with_work_cap(16_000_000);
    let mut e = DEnv::with_limits(FakeScreen::new(24, 80, CELL), limits);
    e.px(1, 100, 50);
    for p in 1..=10_000 {
        put(&mut e, &format!("i=1,p={p}"), 0, 0);
    }
    let mut out = frame();
    resolve(&mut e, &mut out).unwrap();
    assert_eq!(out.placements.len(), 1_024);
    e.check();
}

#[test]
fn a_placement_with_a_dropped_anchor_is_never_listed() {
    let mut e = DEnv::new(FakeScreen::new(24, 80, CELL).without_history());
    e.px(1, 100, 50);
    put(&mut e, "i=1,p=1", 0, 0);
    e.scr.scroll_up(1); // no history: the anchor's line is gone
    let mut out = frame();
    resolve(&mut e, &mut out).unwrap();
    assert!(out.placements.is_empty());
}

#[test]
fn cloning_a_kitty_frame_shares_pixels() {
    let mut e = env();
    put(&mut e, "i=1,p=1", 0, 0);
    let mut out = frame();
    resolve(&mut e, &mut out).unwrap();
    let copy = (*out).clone();
    assert!(Arc::ptr_eq(&copy.images[0].rgba, &out.images[0].rgba));
}

#[test]
fn a_view_without_rows_is_not_ready_and_marks_the_frame_pending() {
    let mut e = env();
    let mut view = TestView::new(&mut e.scr, 0, 80, CELL);
    let mut out = frame();
    assert_eq!(e.state.resolve(&mut view, &mut out), Err(NotReady));
    assert!(out.pending);
}

// Catches: the resolve key leaving out the cell size.
#[test]
fn a_cell_size_change_rebuilds_the_frame() {
    let mut e = env();
    put(&mut e, "i=1,p=1", 0, 0);
    let mut out = frame();
    resolve(&mut e, &mut out).unwrap();
    assert_eq!(out.placements[0].cols, 10);
    let mut view = TestView::new(&mut e.scr, 24, 80, (5, 10));
    assert_eq!(e.state.resolve(&mut view, &mut out), Ok(true));
    // Placed at 10 x 20 pixel cells, the native image shrinks with the cells: it still covers
    // the 10 columns it reserved, not 20.
    assert_eq!((out.placements[0].cols, out.placements[0].rows), (10, 3));
}
use tililix_engine::graphics::scanner::{diacritics::diacritic, PlaceholderCell};
use tililix_engine::storage::Color;

fn marks(row: u16, col: u16) -> String {
    [diacritic(row).unwrap(), diacritic(col).unwrap()]
        .iter()
        .collect()
}

/// A placeholder cell of image `low` and placement `place` at window `col`, showing image cell `(row, col)`.
fn ph(col: u16, low: u8, place: u8, irow: u16, icol: u16) -> PlaceholderCell {
    let under = if place == 0 {
        Color::Default
    } else {
        Color::Rgb(0, 0, place)
    };
    PlaceholderCell::new(col, Color::Rgb(0, 0, low), under, &marks(irow, icol))
}

fn bare(col: u16, low: u8, place: u8) -> PlaceholderCell {
    let under = if place == 0 {
        Color::Default
    } else {
        Color::Rgb(0, 0, place)
    };
    PlaceholderCell::new(col, Color::Rgb(0, 0, low), under, "")
}

#[test]
fn a_relative_placement_sits_at_its_parent_plus_the_offsets() {
    let mut e = env();
    put(&mut e, "i=1,p=1", 3, 5);
    put(&mut e, "i=1,p=2,P=1,Q=1,H=2,V=1", 0, 0);
    let mut out = frame();
    resolve(&mut e, &mut out).unwrap();
    let child = out
        .placements
        .iter()
        .find(|p| p.kind == Kind::Relative)
        .expect("listed");
    assert_eq!((child.view_row, child.view_col), (4, 7));
}

#[test]
fn a_chain_of_eight_links_accumulates_every_offset() {
    let mut e = env();
    put(&mut e, "i=1,p=1", 2, 0);
    for p in 2..=9 {
        put(&mut e, &format!("i=1,p={p},P=1,Q={},V=1", p - 1), 0, 0);
    }
    put(&mut e, "i=1,p=10,P=1,Q=9,V=1", 0, 0); // a ninth link is refused when placing
    assert_eq!(e.state.store().placement_count(), 9);
    let mut out = frame();
    resolve(&mut e, &mut out).unwrap();
    let deepest = out
        .placements
        .iter()
        .filter(|p| p.kind == Kind::Relative)
        .map(|p| p.view_row)
        .max();
    assert_eq!(deepest, Some(2 + 8));
}

#[test]
fn a_child_stays_listed_when_its_parent_scrolled_out() {
    let mut e = env();
    put(&mut e, "i=1,p=1", 0, 0);
    put(&mut e, "i=1,p=2,P=1,Q=1,V=10", 0, 0);
    e.scr.scroll_up(5);
    let mut out = frame();
    resolve(&mut e, &mut out).unwrap();
    let rows: Vec<(Kind, i32)> = out
        .placements
        .iter()
        .map(|p| (p.kind, p.view_row))
        .collect();
    assert_eq!(
        rows,
        vec![(Kind::Relative, 5)],
        "the parent at row -5 shows nothing, the child does"
    );
}

#[test]
fn a_relative_placement_whose_parent_lost_its_anchor_is_not_listed() {
    let mut e = DEnv::new(FakeScreen::new(24, 80, CELL).without_history());
    e.px(1, 100, 50);
    put(&mut e, "i=1,p=1", 0, 0);
    put(&mut e, "i=1,p=2,P=1,Q=1,V=1", 0, 0);
    e.scr.scroll_up(1);
    let mut out = frame();
    resolve(&mut e, &mut out).unwrap();
    assert!(out.placements.is_empty());
}

fn dog_env() -> DEnv<FakeScreen> {
    let mut e = DEnv::new(FakeScreen::new(24, 80, (36, 80)));
    e.px(1, 500, 306);
    e
}

fn resolve_dog(
    e: &mut DEnv<FakeScreen>,
    view_cells: &[(u16, Vec<PlaceholderCell>)],
) -> Arc<KittyFrame> {
    let mut view = TestView::new(&mut e.scr, 24, 80, (36, 80));
    for (row, cells) in view_cells {
        view.cells.insert(*row, cells.clone());
    }
    let mut out = frame();
    e.state.resolve(&mut view, &mut out).unwrap();
    out
}

#[test]
fn a_virtual_image_is_one_entry_per_placeholder_row() {
    let mut e = dog_env();
    e.p("i=1,p=7,U=1,c=4,r=2,q=2");
    let row = |r: u16| {
        let mut cells = vec![ph(3, 1, 7, r, 0)];
        cells.extend((4..7).map(|c| bare(c, 1, 7)));
        (2 + r, cells)
    };
    let out = resolve_dog(&mut e, &[row(0), row(1)]);
    assert_eq!(out.placements.len(), 2);
    let (a, b) = (&out.placements[0], &out.placements[1]);
    assert_eq!(
        (a.kind, a.layer, a.z, a.view_row, a.view_col, a.cols, a.rows),
        (Kind::Virtual, Layer::BelowText, -1, 2, 3, 4, 1)
    );
    assert_eq!(
        (a.offset_y, a.source.y, a.source.h, a.dest_w, a.dest_h),
        (36, 0, 153, 144, 44)
    );
    assert_eq!(
        (b.view_row, b.offset_y, b.source.y, b.source.h, b.dest_h),
        (3, 0, 153, 153, 44)
    );
}

#[test]
fn placement_id_zero_picks_the_lowest_virtual_placement_of_the_image() {
    let mut e = dog_env();
    e.p("i=1,p=7,U=1,c=4,r=2,q=2");
    e.p("i=1,p=3,U=1,c=2,r=2,q=2");
    let out = resolve_dog(&mut e, &[(0, vec![ph(0, 1, 0, 0, 0), bare(1, 1, 0)])]);
    assert_eq!(out.placements.len(), 1);
    assert_eq!(
        (
            out.placements[0].offset_y,
            out.placements[0].dest_w,
            out.placements[0].dest_h
        ),
        (58, 72, 22)
    );
    assert_eq!(
        out.placements[0].key.slot,
        tililix_engine::graphics::placement::PlacementSlot::External(3)
    );
}

#[test]
fn a_placeholder_naming_no_virtual_placement_or_a_missing_image_shows_nothing() {
    let mut e = dog_env();
    e.p("i=1,p=7,U=1,c=4,r=2,q=2");
    let unknown = resolve_dog(&mut e, &[(0, vec![ph(0, 1, 9, 0, 0)])]);
    assert!(unknown.placements.is_empty() && !unknown.pending);
    let missing = resolve_dog(&mut e, &[(0, vec![ph(0, 2, 0, 0, 0)])]);
    assert!(missing.placements.is_empty());
    assert!(missing.pending, "image 2 may still be arriving");
}

#[test]
fn a_relative_placement_on_a_virtual_root_sits_at_the_first_visible_run() {
    let mut e = dog_env();
    e.p("i=1,p=7,U=1,c=4,r=2,q=2");
    e.scr.set_cursor(0, 0);
    e.p("i=1,p=8,P=1,Q=7,H=1,V=1,C=1,q=2");
    let cells = vec![
        (2, vec![ph(3, 1, 7, 0, 0), bare(4, 1, 7)]),
        (3, vec![ph(2, 1, 7, 1, 0)]),
    ];
    let out = resolve_dog(&mut e, &cells);
    let child = out
        .placements
        .iter()
        .find(|p| p.kind == Kind::Relative)
        .expect("listed");
    assert_eq!(
        (child.view_row, child.view_col),
        (3, 3),
        "min row 2 and min column 2, plus H=1 V=1"
    );
    let hidden = resolve_dog(&mut e, &[]);
    assert!(
        hidden.placements.iter().all(|p| p.kind != Kind::Relative),
        "no visible run, no child"
    );
}

// Catches: a corner shared between virtual roots (the child of one root taking another's runs).
#[test]
fn each_relative_placement_follows_the_runs_of_its_own_virtual_root() {
    let mut e = dog_env();
    e.p("i=1,p=7,U=1,c=4,r=2,q=2");
    e.p("i=1,p=9,U=1,c=4,r=2,q=2");
    e.scr.set_cursor(0, 0);
    e.p("i=1,p=8,P=1,Q=7,H=1,V=1,C=1,q=2");
    e.p("i=1,p=10,P=1,Q=9,H=1,V=1,C=1,q=2");
    let cells = vec![(2, vec![ph(3, 1, 7, 0, 0)]), (5, vec![ph(10, 1, 9, 0, 0)])];
    let out = resolve_dog(&mut e, &cells);
    let corner = |p: u32| {
        let c = out
            .placements
            .iter()
            .find(|c| c.kind == Kind::Relative && c.key == DEnv::<FakeScreen>::key(1, p))
            .expect("listed");
        (c.view_row, c.view_col)
    };
    assert_eq!(corner(8), (3, 4));
    assert_eq!(corner(10), (6, 11));
}

#[test]
fn a_flood_of_placeholder_cells_resolves_within_the_cut() {
    let mut e = dog_env();
    e.p("i=1,p=7,U=1,c=4,r=2,q=2");
    let mut view = TestView::new(&mut e.scr, 200, 80, (36, 80));
    for row in 0..200_u16 {
        // alternating ids so every cell starts its own run: 16,000 runs, over the scan cap
        view.cells.insert(
            row,
            (0..80_u16)
                .map(|c| ph(c, 1 + (c % 2) as u8, 7, 0, 0))
                .collect(),
        );
    }
    let mut out = frame();
    e.state.resolve(&mut view, &mut out).unwrap();
    assert!(out.placements.len() <= 1_024);
}
