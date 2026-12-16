mod display_support;

use display_support::DEnv;
use tililix_engine::graphics::display::rig::MarginScreen;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::store::port::ScreenPort;
use tililix_engine::storage::Region;

const REGION: Region = Region {
    top: 5,
    bottom: 15,
    left: 0,
    right: 79,
};

/// A 24 x 80 screen with 10 x 20 px cells and the margins `region`, and a 20 x 80 px image
/// (2 x 4 cells at native size) under id 1.
fn env(region: Region) -> DEnv<MarginScreen> {
    let mut e = DEnv::new(MarginScreen::new(24, 80, (10, 20)));
    e.scr.set_region(region);
    e.px(1, 20, 80);
    e
}

/// Places `p` of image 1 at `(row, col)` without moving the cursor.
fn put(e: &mut DEnv<MarginScreen>, p: u32, row: u16, col: u16) {
    e.scr.set_cursor(row, col);
    e.p(&format!("i=1,p={p},C=1,q=2"));
}

fn at(e: &DEnv<MarginScreen>, p: u32) -> Option<(i32, u16)> {
    e.anchor(1, p).and_then(|a| e.scr.row_col(a))
}

/// One scroll of the region as the facade does it; returns the placements the hook visited.
fn scroll(e: &mut DEnv<MarginScreen>, delta: i32) -> u32 {
    let region = e.scr.region();
    let plan = e
        .state
        .before_region_scroll(&mut e.scr, region, delta, &mut e.meter);
    let visited = plan.visited();
    e.scr.scroll_region(delta);
    e.state.after_region_scroll(&mut e.scr, plan);
    visited
}

#[test]
fn a_placement_inside_the_region_moves_with_the_scroll() {
    let mut e = env(REGION);
    put(&mut e, 1, 8, 0);
    scroll(&mut e, -1);
    assert_eq!(at(&e, 1), Some((7, 0)));
    scroll(&mut e, 1);
    assert_eq!(at(&e, 1), Some((8, 0)));
    e.check();
}

// Catches: visiting every placement of the screen on a scroll that moves rows in place.
#[test]
fn a_scroll_in_place_visits_only_the_placements_on_the_region_rows() {
    let mut e = env(REGION);
    for p in 1..=300 {
        put(&mut e, p, 0, 0); // above the top margin
    }
    put(&mut e, 301, 8, 0);
    assert_eq!(scroll(&mut e, -1), 1, "only the one inside the margins");
    assert_eq!(at(&e, 301), Some((7, 0)));
    assert_eq!(at(&e, 1), Some((0, 0)));
    e.check();
}

#[test]
fn a_scroll_that_shifts_the_window_visits_every_placement() {
    let mut e = env(Region {
        top: 0,
        bottom: 15,
        left: 0,
        right: 79,
    });
    put(&mut e, 1, 20, 0);
    put(&mut e, 2, 8, 0);
    assert_eq!(scroll(&mut e, -1), 2);
}

#[test]
fn a_placement_straddling_the_bottom_edge_stays_where_it_was() {
    let mut e = env(REGION);
    put(&mut e, 1, 15, 0); // rows 15..18 in a region ending at 15
    scroll(&mut e, -1);
    assert_eq!(
        at(&e, 1),
        Some((15, 0)),
        "storage dragged the anchor to 14; the hook restores it"
    );
}

#[test]
fn a_placement_straddling_the_top_edge_and_one_outside_stay() {
    let mut e = env(REGION);
    put(&mut e, 1, 3, 0); // rows 3..6, above the top margin
    put(&mut e, 2, 20, 0);
    scroll(&mut e, -2);
    assert_eq!((at(&e, 1), at(&e, 2)), (Some((3, 0)), Some((20, 0))));
}

// Catches: deleting a placement without its relative subtree.
#[test]
fn a_placement_pushed_fully_over_the_top_margin_is_deleted_with_its_children() {
    let mut e = env(REGION);
    put(&mut e, 1, 5, 0);
    e.p("i=1,p=2,P=1,Q=1,q=2"); // relative child
    assert_eq!(e.state.store().placement_count(), 2);
    scroll(&mut e, -4); // new_y 1: top_clip 4 >= 4 rows
    assert_eq!(
        e.state.store().placement_count(),
        0,
        "parent and child are gone"
    );
    e.check();
}

// Catches: a top clip leaving the placement at its scrolled row.
#[test]
fn clipping_the_top_keeps_the_source_offset_and_pins_the_placement_to_the_margin() {
    let mut e = env(REGION);
    put(&mut e, 1, 6, 0); // 4 rows: 6..9
    scroll(&mut e, -2); // new_y 4: one row over the top margin
    let g = e
        .state
        .store()
        .placement(DEnv::<MarginScreen>::key(1, 1))
        .expect("kept")
        .geometry;
    assert_eq!(
        (g.y, g.height),
        (20, 60),
        "one 20 px row cut off the top of 80 px"
    );
    assert_eq!(
        at(&e, 1),
        Some((5, 0)),
        "the placement now starts at the margin"
    );
}

#[test]
fn clipping_the_bottom_shrinks_the_source_height() {
    let mut e = env(REGION);
    put(&mut e, 1, 12, 0); // rows 12..15: touches the bottom margin exactly
    scroll(&mut e, 2); // new_y 14: two rows over the bottom margin
    let g = e
        .state
        .store()
        .placement(DEnv::<MarginScreen>::key(1, 1))
        .expect("kept")
        .geometry;
    assert_eq!((g.y, g.height), (0, 40), "two of four rows remain");
    assert_eq!(at(&e, 1), Some((14, 0)));
}

#[test]
fn left_and_right_margins_decide_which_placements_move() {
    let region = Region {
        top: 5,
        bottom: 15,
        left: 10,
        right: 29,
    };
    let mut e = env(region);
    put(&mut e, 1, 8, 0); // columns 0..1: outside the margins
    put(&mut e, 2, 8, 10); // columns 10..11: inside
    put(&mut e, 3, 8, 29); // columns 29..30: straddles the right margin
    scroll(&mut e, -1);
    assert_eq!(
        (at(&e, 1), at(&e, 2), at(&e, 3)),
        (Some((8, 0)), Some((7, 10)), Some((8, 29)))
    );
}

#[test]
fn a_placement_in_the_history_is_never_touched() {
    let mut e = env(REGION);
    put(&mut e, 1, 0, 0);
    e.scr.scroll_all(-1);
    assert_eq!(at(&e, 1), Some((-1, 0)));
    let visited = scroll(&mut e, -1);
    assert_eq!((visited, at(&e, 1)), (0, Some((-1, 0))));
}

#[test]
fn a_full_screen_region_and_an_empty_store_cost_nothing() {
    let mut e = env(Region::full(tililix_engine::storage::Size {
        rows: 24,
        cols: 80,
    }));
    put(&mut e, 1, 8, 0);
    let (credit, mutations) = (e.meter.credit(), e.state.store().mutations());
    assert_eq!(scroll(&mut e, -1), 0);
    assert_eq!(
        (e.meter.credit(), e.state.store().mutations()),
        (credit, mutations)
    );
    let mut empty = env(REGION);
    assert_eq!(scroll(&mut empty, -1), 0);
}

#[test]
fn virtual_and_relative_placements_are_never_adjusted() {
    let mut e = env(REGION);
    put(&mut e, 1, 8, 0);
    e.p("i=1,p=2,P=1,Q=1,H=3,V=3,q=2");
    e.p("i=1,p=3,U=1,c=2,r=2,q=2");
    scroll(&mut e, -1);
    assert_eq!(e.state.store().placement_count(), 3);
    assert_eq!(at(&e, 1), Some((7, 0)));
    assert_eq!(
        (at(&e, 2), at(&e, 3)),
        (None, None),
        "no anchors of their own"
    );
}

// Catches: restoring anchors to a position taken before the scroll.
#[test]
fn the_hook_survives_a_renumbering_of_the_lines_during_the_scroll() {
    let mut e = env(REGION);
    put(&mut e, 1, 15, 0); // straddles: must come back to row 15
    put(&mut e, 2, 8, 0);
    let region = e.scr.region();
    let plan = e
        .state
        .before_region_scroll(&mut e.scr, region, -1, &mut e.meter);
    e.scr.scroll_region(-1);
    e.scr.renumber(40);
    e.state.after_region_scroll(&mut e.scr, plan);
    assert_eq!((at(&e, 1), at(&e, 2)), (Some((15, 0)), Some((7, 0))));
}

#[test]
fn a_flood_of_placements_costs_node_each_and_drains_the_credit() {
    let limits = GraphicsLimits::default().with_work_burst(16_000_000);
    let mut e = DEnv::with_limits(MarginScreen::new(24, 80, (10, 20)), limits);
    e.scr.set_region(REGION);
    e.px(1, 20, 80);
    for p in 1..=1_000 {
        put(&mut e, p, 8, 0);
    }
    let credit = e.meter.credit();
    assert_eq!(scroll(&mut e, -1), 1_000);
    assert_eq!(credit - e.meter.credit(), 64 * 1_000);
    e.check();
}

#[test]
fn a_margin_region_with_many_placements_makes_the_cursor_loop_busy() {
    let limits = GraphicsLimits::default()
        .with_work_burst(400_000)
        .with_work_cap(400_000);
    let mut e = DEnv::with_limits(MarginScreen::new(24, 80, (10, 20)), limits);
    e.scr.set_region(REGION);
    e.px(1, 20, 80);
    for p in 1..=500 {
        put(&mut e, p, 8, 0);
    }
    e.scr.set_cursor(10, 0);
    let before = e.state.store().placement_count();
    let reply = e.p("i=1,p=900,c=1,r=100");
    assert!(reply.contains("EBUSY"), "{reply}");
    assert_eq!(e.state.store().placement_count(), before);
}

#[test]
fn a_clipped_parent_takes_its_children_and_never_the_reverse() {
    let mut e = env(REGION);
    put(&mut e, 1, 5, 0);
    put(&mut e, 4, 8, 0);
    e.p("i=1,p=2,P=1,Q=4,q=2"); // child of the survivor
    e.p("i=1,p=3,P=1,Q=1,q=2"); // child of the doomed one
    scroll(&mut e, -4);
    let keys: Vec<(u32, u32)> = e
        .state
        .store()
        .placement_keys()
        .into_iter()
        .map(|k| {
            (
                k.image.get(),
                match k.slot {
                    tililix_engine::graphics::placement::PlacementSlot::External(n) => n,
                    _ => 0,
                },
            )
        })
        .collect();
    assert_eq!(
        keys,
        vec![(1, 2), (1, 4)],
        "only the doomed parent and its own child went"
    );
    e.check();
}
use tililix_engine::graphics::store::rig::FakeScreen;

fn plain() -> DEnv<FakeScreen> {
    DEnv::new(FakeScreen::new(24, 80, (10, 20)))
}

// Catches: erase display skipping the free of unplaced images.
#[test]
fn erase_display_frees_already_unplaced_images() {
    let mut e = plain();
    for id in 1..=3 {
        e.px(id, 20, 80);
    }
    e.p("i=1,p=1,C=1,q=2");
    e.p("i=3,p=1,C=1,q=2");
    e.d("d=i,i=3"); // image 3 is unplaced now, its pixels kept
    assert!(e
        .state
        .store()
        .contains(tililix_engine::graphics::placement::ImageId::new(3).unwrap()));
    e.state.erase_display(&mut e.scr);
    assert_eq!(
        e.state.store().len(),
        0,
        "placed, never placed and unplaced earlier all go"
    );
    e.check();
}

#[test]
fn delete_capital_a_keeps_images_that_were_already_unplaced() {
    let mut e = plain();
    for id in 1..=2 {
        e.px(id, 20, 80);
    }
    e.p("i=1,p=1,C=1,q=2");
    e.d("d=A");
    let id = |n| tililix_engine::graphics::placement::ImageId::new(n).unwrap();
    assert!(!e.state.store().contains(id(1)), "it lost its placement");
    assert!(e.state.store().contains(id(2)), "it never had one");
}

#[test]
fn erase_display_keeps_placements_that_are_wholly_in_the_history() {
    let mut e = plain();
    e.px(1, 20, 80);
    e.p("i=1,p=1,C=1,q=2");
    e.scr.scroll_up(30);
    e.state.erase_display(&mut e.scr);
    assert_eq!(e.state.store().placement_count(), 1);
    assert_eq!(e.state.store().len(), 1);
}

// Catches: erase display leaving a placement that starts in the history but reaches the live rows.
#[test]
fn erase_display_removes_a_history_placement_that_reaches_the_live_rows() {
    let mut e = plain();
    e.px(1, 20, 80); // 2 x 4 cells
    e.px(2, 20, 80);
    e.scr.set_cursor(2, 0);
    e.p("i=1,p=1,C=1,q=2");
    e.scr.set_cursor(0, 0);
    e.p("i=2,p=1,C=1,q=2");
    e.scr.scroll_up(4); // image 1 covers rows -2..1, image 2 rows -4..-1
    e.state.erase_display(&mut e.scr);
    assert!(
        e.state
            .store()
            .placement(DEnv::<MarginScreen>::key(1, 1))
            .is_none(),
        "it reaches row 1"
    );
    assert!(
        e.state
            .store()
            .placement(DEnv::<MarginScreen>::key(2, 1))
            .is_some(),
        "it ends above the live rows"
    );
}

#[test]
fn erase_display_reaps_relative_children_with_their_parent() {
    let mut e = plain();
    e.px(1, 20, 80);
    e.p("i=1,p=1,C=1,q=2");
    e.p("i=1,p=2,P=1,Q=1,q=2");
    e.state.erase_display(&mut e.scr);
    assert_eq!(
        (e.state.store().placement_count(), e.state.store().len()),
        (0, 0)
    );
    e.check();
}
