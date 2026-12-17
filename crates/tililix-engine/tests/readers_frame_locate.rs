//! Kitty images in a frame: where fixed placements sit in a live view and in a scrolled one.

mod view_support;
use tililix_engine::readers::frame::{ViewRequest, KITTY_LOCATE_MAX};
use tililix_engine::storage::{HistoryBudget, ROWS_ABOVE_CAP};
use view_support::*;

/// Lines printed before the image line in the scrolled-view tests.
const BEFORE: u64 = 3;

/// A 6 x 20 rig with image 1 placed (10 x 2 cells) at column 5 of the line "img", `BEFORE`
/// lines after the start, and 60 lines after it, all sealed.
fn scrolled() -> KRig {
    let mut k = KRig::new(6, 20);
    k.lines(3, "pre ");
    k.place(1, 5);
    k.line("img");
    k.lines(60, "post ");
    k.settle();
    k
}

#[test]
fn a_placement_on_a_live_row_is_placed_at_its_row_and_column() {
    let mut k = KRig::new(6, 20);
    k.line("one");
    k.line("two");
    k.place(1, 5);
    k.line("img");
    let report = k.capture(ViewRequest::follow(6));
    assert!(report.changed);
    assert_eq!(k.placed(), [(2, 5)]);
    assert_eq!(k.text(2), "img");
}

/// Catches: the sign of `rows_above_live` (the row of an anchor above the grid is minus its count).
#[test]
fn a_placement_above_the_grid_has_the_row_minus_its_rows_above_live() {
    let mut k = KRig::new(6, 20);
    k.place(1, 0);
    k.line("img");
    let a = k.e.anchor(1, 1).expect("anchor");
    for _ in 0..20 {
        if k.rig().s.rows_above_live(a) == Some(1) {
            break;
        }
        k.line("x");
    }
    assert_eq!(
        k.rig().s.rows_above_live(a),
        Some(1),
        "one row above the first live row"
    );
    k.capture(ViewRequest::follow(6));
    assert_eq!(
        k.placed(),
        [(-1, 0)],
        "an image two rows tall still reaches into row 0"
    );
    k.line("x");
    assert_eq!(k.rig().s.rows_above_live(a), Some(2));
    k.capture(ViewRequest::follow(6));
    assert!(
        k.placed().is_empty(),
        "its last row is now above the window"
    );
}

#[test]
fn a_placement_whose_history_was_pruned_is_not_drawn() {
    let mut k = KRig::new(6, 20);
    k.place(1, 0);
    k.line("img");
    k.capture(ViewRequest::follow(6));
    assert_eq!(k.placed(), [(0, 0)], "drawn while its row is on the grid");
    k.lines(40, "post ");
    k.settle();
    k.rig().s.set_history_budget(history_budget_lines(8));
    k.capture(ViewRequest::follow(6));
    assert!(k.placed().is_empty());
}

#[test]
fn a_scrolled_view_places_an_image_at_the_row_of_its_line() {
    let mut k = scrolled();
    let top = k.anchor_on_line(BEFORE - 2);
    let report = k.capture(ViewRequest::at(top, 8));
    assert_eq!(
        (k.text(0).as_str(), k.text(1).as_str(), k.text(2).as_str()),
        ("pre 1", "pre 2", "img")
    );
    assert_eq!(k.placed(), [(2, 5)]);
    assert!(!report.needs_retry && !report.graphics_deferred);
}

/// Catches: an image that starts above the window being dropped instead of clipped.
#[test]
fn an_image_that_starts_above_the_window_still_reaches_into_it() {
    let mut k = scrolled();
    let top = k.anchor_on_line(BEFORE + 1);
    k.capture(ViewRequest::at(top, 6));
    assert_eq!(k.text(0), "post 0");
    assert_eq!(k.placed(), [(-1, 5)]);
    let top = k.anchor_on_line(BEFORE + 2);
    k.capture(ViewRequest::at(top, 6));
    assert!(k.placed().is_empty());
}

/// Catches: an origin (the frame row of live row 0) that disagrees with the rows `fill` produces.
#[test]
fn the_placement_row_agrees_with_the_filled_rows_for_every_top() {
    let mut k = scrolled();
    let total = k.rig().s.history_state().lines;
    for window in [4_u16, 9] {
        for n in 0..total.saturating_sub(1) {
            let top = k.anchor_on_line(n);
            k.capture(ViewRequest::at(top, window));
            let shown = (0..usize::from(window)).find(|&r| k.text(r) == "img");
            match shown {
                Some(r) => assert_eq!(
                    k.placed(),
                    [(i32::try_from(r).unwrap(), 5)],
                    "top {n} window {window}"
                ),
                None if n == BEFORE + 1 => assert_eq!(k.placed(), [(-1, 5)]),
                None => assert!(
                    k.placed().is_empty(),
                    "top {n} window {window}: {:?}",
                    k.placed()
                ),
            }
            k.rig().s.untrack(top);
        }
    }
}

#[test]
fn a_window_that_reaches_the_live_grid_places_history_and_live_images() {
    let mut k = scrolled();
    k.place(2, 3); // on the cursor row, a live row
    k.line("img b");
    k.settle();
    let top = k.anchor_on_line(BEFORE - 1);
    k.capture(ViewRequest::at(top, 80));
    let a = (0..80)
        .find(|&r| k.text(r) == "img")
        .expect("image a's line");
    let b = (0..80)
        .find(|&r| k.text(r) == "img b")
        .expect("image b's line");
    let mut got = k.placed();
    got.sort_unstable();
    assert_eq!(
        got,
        [
            (i32::try_from(a).unwrap(), 5),
            (i32::try_from(b).unwrap(), 3)
        ]
    );
}

/// Catches: a window whose top is not a live row giving the origin of the live ones.
#[test]
fn a_view_that_starts_inside_the_grid_places_live_images_above_row_zero() {
    let mut k = KRig::new(6, 20);
    k.lines(3, "row ");
    k.place(1, 4);
    k.line("img");
    k.lines(1, "tail ");
    let top = k.e.scr.rig.s.pos_of_cell(1, 0).expect("cell");
    let top = k
        .rig()
        .s
        .track_host(top, tililix_engine::storage::AnchorPolicy::DropOnChange)
        .expect("track");
    k.capture(ViewRequest::at(top, 6));
    let r = (0..6).find(|&r| k.text(r) == "img").expect("shown");
    assert_eq!(k.placed(), [(i32::try_from(r).unwrap(), 4)]);
    assert_eq!(r, 2, "row 1 is the top, `row 2` below it, then the image");
}

/// Catches: an anchor beyond `ROWS_ABOVE_CAP` rows being placed from a clamped count.
#[test]
fn a_view_farther_than_the_row_cap_from_the_grid_draws_no_fixed_image() {
    let mut k = KRig::new(4, 20);
    let unlimited = HistoryBudget::new(None, 1 << 30, 1 << 20).expect("budget");
    k.rig().s.set_history_budget(unlimited);
    k.place(1, 0);
    k.line("img");
    k.capture(ViewRequest::follow(4));
    assert_eq!(k.placed(), [(0, 0)], "drawn while its row is on the grid");
    k.lines(usize::try_from(ROWS_ABOVE_CAP).unwrap() + 100, "far ");
    k.settle();
    k.capture(ViewRequest::follow(4));
    assert!(
        k.placed().is_empty(),
        "an anchor past the cap is not placed"
    );
    let top = k.anchor_on_line(0);
    let report = k.capture(ViewRequest::at(top, 6));
    assert!(
        k.placed().is_empty(),
        "nor is a view whose own top is past it"
    );
    assert!(!report.graphics_deferred);
}

/// Places image 1 as placement `p` at the cursor, `rows` cells tall (a program chooses this).
fn place_tall(k: &mut KRig, p: u32, rows: u32) {
    use tililix_engine::graphics::store::port::ScreenPort;
    let row = k.e.scr.rig.cur;
    k.e.scr.set_cursor(row, 0);
    assert_eq!(k.e.p(&format!("i=1,p={p},C=1,r={rows},c=4,q=2")), "");
}

/// Catches: the capped count placing a tall image from a row that is not its own. The image
/// reaches the grid, so only the cap check keeps a wrong position off the screen.
#[test]
fn a_tall_image_anchored_past_the_row_cap_is_not_drawn_from_a_clamped_row() {
    let mut k = KRig::new(4, 20);
    let unlimited = HistoryBudget::new(None, 1 << 30, 1 << 20).expect("budget");
    k.rig().s.set_history_budget(unlimited);
    place_tall(&mut k, 1, 60_000);
    k.line("img");
    k.capture(ViewRequest::follow(4));
    assert_eq!(k.placed().len(), 1, "drawn while its row is on the grid");
    k.lines(usize::try_from(ROWS_ABOVE_CAP).unwrap() + 100, "far ");
    k.settle();
    k.capture(ViewRequest::follow(4));
    assert!(k.placed().is_empty(), "{:?}", k.placed());
    let stored = k.rig().s.history_state().lines;
    let near = k.anchor_on_line(stored - 1);
    k.capture(ViewRequest::at(near, 6));
    assert!(k.placed().is_empty(), "{:?}", k.placed());
}

/// Catches: a view whose top is past the row cap placing a live image from the capped count.
/// The window is longer than the cap here (a tall grid), so the wrong row would be on screen.
#[test]
fn a_view_past_the_row_cap_places_no_live_image_even_in_a_window_longer_than_the_cap() {
    let mut k = KRig::new(300, 20);
    let unlimited = HistoryBudget::new(None, 1 << 30, 1 << 20).expect("budget");
    k.rig().s.set_history_budget(unlimited);
    k.lines(usize::try_from(ROWS_ABOVE_CAP).unwrap() + 400, "far ");
    k.place(1, 0);
    k.line("img");
    k.settle();
    let follow = k.capture(ViewRequest::follow(300));
    assert!(follow.changed);
    assert_eq!(k.placed().len(), 1, "drawn while the view follows");
    let top = k.anchor_on_line(0);
    k.capture(ViewRequest::at(top, 19_000));
    assert!(k.placed().is_empty(), "{:?}", k.placed());
}

/// Catches: work per capture growing with the placements a program creates.
#[test]
fn locate_work_per_capture_is_capped() {
    let mut k = KRig::new(6, 20);
    for p in 1..=5_000_u32 {
        k.place(p, 0);
    }
    k.line("img");
    let report = k.capture(ViewRequest::follow(6));
    assert_eq!(report.locates, 5_000, "grid placements cost no walk");
    assert_eq!(report.locate_refused, 0);
    assert_eq!(
        k.frame.kitty().placements.len(),
        1_024,
        "the draw list is capped as before"
    );
}

/// Catches: one very long wrapped line carrying thousands of placements, each lookup walking it.
#[test]
fn placements_inside_one_enormous_line_cost_a_bounded_walk() {
    let mut k = KRig::new(6, 20);
    for p in 1..=4_096_u32 {
        k.place(p, 5);
    }
    // the line is the newest one, so the placements on its first rows are in reach of the grid
    k.line(&"w".repeat(1_000_000));
    k.settle();
    let report = k.capture(ViewRequest::follow(6));
    assert_eq!(
        report.locate_walks, 1,
        "the line is walked once for all its images"
    );
    assert!(
        report.locates > 1_000,
        "{} lookups were answered",
        report.locates
    );
}

/// Catches: the one-walk-per-line answer differing from the per-anchor answer.
#[test]
fn the_shared_line_walk_gives_the_same_rows_as_one_walk_per_anchor() {
    use tililix_engine::storage::{AboveScan, AnchorPolicy, Pos};
    for text in [
        "w".repeat(997),
        "a\u{4e16}".repeat(400),
        format!("{}\u{4e16}{}", "x".repeat(19), "y".repeat(300)),
    ] {
        let mut v = VRig::new(4, 20);
        v.h.line(&text);
        v.lines(8, "tail ");
        v.settle();
        let line = v.first_line();
        let mut scan = AboveScan::default();
        for off in (0..1_200_u32)
            .step_by(7)
            .chain([0, 1, 19, 20, 21, u32::MAX >> 8])
        {
            let a =
                v.h.s
                    .track_host(Pos { line, off }, AnchorPolicy::DropOnChange)
                    .expect("track");
            assert_eq!(
                v.h.s.rows_above_live_with(&mut scan, a),
                v.h.s.rows_above_live(a),
                "off {off} of {:?}",
                &text[..8]
            );
            v.h.s.untrack(a);
        }
        assert_eq!(scan.walks(), 1);
    }
}

/// Catches: the walk of a long line covering all of it when the anchors sit at its far end, or
/// once per anchor.
#[test]
fn placements_at_the_far_end_of_one_enormous_line_cost_one_walk() {
    let mut k = KRig::new(6, 20);
    k.line(&"w".repeat(1_000_000));
    k.rig().cur = 4;
    for p in 1..=4_096_u32 {
        k.place(p, 5);
    }
    k.rig().cur = 5;
    // five more lines leave only the last row of the long line in the grid
    k.lines(5, "post ");
    k.settle();
    let report = k.capture(ViewRequest::follow(6));
    assert_eq!(report.locate_walks, 1);
    assert!(report.locates > 1_000, "{} lookups", report.locates);
}

#[test]
fn a_viewport_frame_without_graphics_has_an_empty_draw_list() {
    let mut v = VRig::new(4, 20);
    v.lines(30, "row ");
    v.settle();
    let a = v.anchor_on_line(0);
    v.capture_at(a, 5);
    assert!(v.frame.kitty().placements.is_empty());
    assert!(!v.frame.last_report().graphics_deferred);
}

/// Catches: a placeholder image read from rows that are not the ones the window will show.
#[test]
fn placeholder_images_in_scrolled_rows_appear_on_the_capture_after_the_window_moved() {
    let mut k = KRig::new(6, 20);
    k.e.px(2, 80, 32);
    assert_eq!(k.e.p("i=2,p=1,U=1,c=4,r=1,q=2"), "");
    k.placeholder_line(
        &[
            "\u{10EEEE}\u{305}\u{305}",
            "\u{10EEEE}",
            "\u{10EEEE}",
            "\u{10EEEE}",
        ],
        2,
    );
    k.lines(60, "post ");
    k.settle();
    let top = k.anchor_on_line(0);
    let first = k.capture(ViewRequest::at(top, 6));
    assert!(k.placed().is_empty(), "the rows are not in the frame yet");
    assert!(first.graphics_deferred && first.needs_retry);
    let second = k.capture(ViewRequest::at(top, 6));
    assert_eq!(k.placed(), [(0, 0)], "one run of four cells on row 0");
    assert!(!second.graphics_deferred && !second.needs_retry);
}

/// Catches: a visible placement dropped because thousands of hidden ones with lower image ids
/// used the lookup budget first (the list was walked in id order, not by distance from the view).
#[test]
fn a_visible_placement_is_drawn_after_thousands_of_hidden_ones_with_lower_ids() {
    let mut k = KRig::new(6, 20);
    for p in 1..=4_200_u32 {
        k.place(p, 0);
    }
    k.line("old");
    k.lines(20, "post ");
    k.place(5_000, 3);
    k.line("img");
    let report = k.capture(ViewRequest::follow(6));
    let drawn = k.placed();
    assert_eq!(drawn.len(), 1, "only the visible one is drawn: {drawn:?}");
    assert_eq!(drawn[0].1, 3);
    assert!(
        report.locates < 16,
        "hidden placements cost no lookup: {}",
        report.locates
    );
}

/// Catches: the same loss in a scrolled window, where the visible placement is in history.
#[test]
fn a_placement_in_a_scrolled_window_is_drawn_after_thousands_of_others() {
    let mut k = KRig::new(6, 20);
    for p in 1..=4_200_u32 {
        k.place(p, 0);
    }
    k.line("old");
    k.lines(20, "post ");
    k.place(5_000, 3);
    k.line("img");
    k.lines(40, "tail ");
    k.settle();
    let top = k.anchor_on_line(21);
    k.capture(ViewRequest::at(top, 6));
    let drawn = k.placed();
    assert_eq!(drawn.len(), 1, "{drawn:?}");
    assert_eq!(drawn[0].1, 3);
    assert!((-1..6).contains(&drawn[0].0), "{drawn:?}");
}

/// Catches: the walk budget dropping placements without a trace, or not bounding the walks.
#[test]
fn placements_past_the_walk_budget_are_counted_not_lost_silently() {
    let mut k = KRig::new(6, 20);
    let unlimited = HistoryBudget::new(None, 1 << 30, 1 << 20).expect("budget");
    k.rig().s.set_history_budget(unlimited);
    let placed = KITTY_LOCATE_MAX + 100;
    for p in 1..=u32::try_from(placed).unwrap() {
        k.place(p, 0);
        k.line("x");
    }
    k.settle();
    let top = k.anchor_on_line(0);
    let report = k.capture(ViewRequest::at(top, u16::try_from(placed).unwrap()));
    assert_eq!(
        report.locates,
        u32::try_from(placed).unwrap(),
        "every placement in reach is answered or refused"
    );
    assert_eq!(
        report.locate_refused,
        100 - 5,
        "the rest, less the five grid rows holding one"
    );
}
