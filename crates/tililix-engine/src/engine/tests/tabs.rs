//! Tab stops and targets. Key mutations: default stops every 7 columns; `next` including `from`;
//! `ht_target` not stopping at the right margin; CBT crossing the left limit.

use crate::engine::cursor;
use crate::engine::modes::Mode;
use crate::engine::state::{Term, TermConfig};
use crate::engine::tabs::{apply_tab_stop_op, cbt, cbt_target, ht, ht_target, TabStops};
use crate::parser::TabStopOp;
use crate::storage::Size;

fn stops(cols: u16) -> TabStops {
    TabStops::new(cols)
}

#[test]
fn default_stops_sit_every_eight_columns_below_the_last_column() {
    let t = stops(80);
    let set: Vec<u16> = (0..80).filter(|c| t.get(*c)).collect();
    assert_eq!(set, vec![8, 16, 24, 32, 40, 48, 56, 64, 72]);
    assert!(!stops(9).get(8), "a stop needs col < cols - 1");
    assert!(stops(17).get(8) && !stops(17).get(16));
    assert!((0..1).all(|c| !stops(1).get(c)));
}

#[test]
fn storage_is_sized_to_the_columns() {
    assert_eq!(stops(1).word_count(), 1);
    assert_eq!(stops(64).word_count(), 1);
    assert_eq!(stops(65).word_count(), 2);
    assert_eq!(stops(u16::MAX).word_count(), 1024);
}

#[test]
fn set_clear_and_clear_all() {
    let mut t = stops(80);
    t.set(3);
    assert!(t.get(3));
    t.clear(3);
    assert!(!t.get(3));
    t.set(500); // outside: ignored
    assert!(!t.get(500));
    t.clear_all();
    assert!((0..80).all(|c| !t.get(c)));
    t.reset_default();
    assert!(t.get(8));
}

#[test]
fn next_is_strictly_after_from_and_bounded_by_limit() {
    let t = stops(80);
    assert_eq!(t.next(0, 79), Some(8));
    assert_eq!(t.next(8, 79), Some(16), "mutation: includes from");
    assert_eq!(t.next(72, 79), None);
    assert_eq!(t.next(0, 7), None);
    assert_eq!(t.next(0, 8), Some(8));
    assert_eq!(
        t.next(0, u16::MAX),
        Some(8),
        "limit above the grid is clamped"
    );
}

#[test]
fn prev_is_strictly_before_from_and_bounded_by_floor() {
    let t = stops(80);
    assert_eq!(t.prev(9, 0), Some(8));
    assert_eq!(t.prev(8, 0), None);
    assert_eq!(t.prev(20, 17), None);
    assert_eq!(t.prev(20, 16), Some(16));
}

#[test]
fn ht_stops_on_stops_then_at_the_right_margin_and_never_past_it() {
    let t = stops(80);
    assert_eq!(ht_target(&t, 0, 79, 1), 8);
    assert_eq!(ht_target(&t, 0, 79, 3), 24);
    assert_eq!(ht_target(&t, 70, 79, 1), 72);
    assert_eq!(ht_target(&t, 72, 79, 1), 79);
    assert_eq!(ht_target(&t, 0, 20, 9), 20, "mutation: past the margin");
    assert_eq!(ht_target(&t, 30, 20, 1), 30, "right of the margin: no move");
    assert_eq!(ht_target(&t, 0, 79, u16::MAX), 79);
}

#[test]
fn cbt_stops_on_stops_then_at_the_left_limit_and_never_past_it() {
    let t = stops(80);
    assert_eq!(cbt_target(&t, 20, 0, 1), 16);
    assert_eq!(cbt_target(&t, 20, 0, 3), 0);
    assert_eq!(cbt_target(&t, 20, 18, 1), 18, "mutation: crosses the limit");
    assert_eq!(cbt_target(&t, 5, 10, 1), 5, "left of the limit: no move");
    assert_eq!(cbt_target(&t, 79, 0, u16::MAX), 0);
}

fn term(cols: u16) -> Term {
    Term::new(&TermConfig::new(Size { rows: 5, cols }))
}

#[test]
fn ht_moves_to_the_next_stop_and_clears_pending_only_when_it_moved() {
    let mut t = term(80);
    ht(&mut t, 2);
    assert_eq!(t.screen_state().cursor.col, 16);
    cursor::set(&mut t, 0, 79);
    t.screen_state_mut().cursor.pending_wrap = true;
    ht(&mut t, 1);
    assert_eq!(t.screen_state().cursor.col, 79);
    assert!(
        t.screen_state().cursor.pending_wrap,
        "no move, no change (libghostty)"
    );
    cursor::set(&mut t, 0, 3);
    t.screen_state_mut().cursor.pending_wrap = false;
    ht(&mut t, u16::MAX);
    assert_eq!(t.screen_state().cursor.col, 79);
}

#[test]
fn ht_right_of_the_right_margin_does_not_move() {
    let mut t = term(80);
    t.modes.set(Mode::LeftRightMargins, true);
    t.region.left = 0;
    t.region.right = 20;
    cursor::set(&mut t, 0, 30);
    ht(&mut t, 1);
    assert_eq!(t.screen_state().cursor.col, 30);
}

#[test]
fn cbt_stops_at_zero_or_at_the_left_margin_in_origin_mode() {
    let mut t = term(80);
    cursor::set(&mut t, 0, 20);
    cbt(&mut t, 1);
    assert_eq!(t.screen_state().cursor.col, 16);
    cbt(&mut t, 99);
    assert_eq!(t.screen_state().cursor.col, 0);
    t.modes.set(Mode::LeftRightMargins, true);
    t.modes.set(Mode::Origin, true);
    t.region.left = 10;
    cursor::set(&mut t, 0, 30);
    cbt(&mut t, 99);
    assert_eq!(t.screen_state().cursor.col, 10);
}

#[test]
fn tab_stop_ops_edit_the_set() {
    let mut t = term(80);
    cursor::set(&mut t, 0, 5);
    apply_tab_stop_op(&mut t, TabStopOp::SetHere);
    assert!(t.tabs.get(5));
    apply_tab_stop_op(&mut t, TabStopOp::ClearHere);
    assert!(!t.tabs.get(5));
    apply_tab_stop_op(&mut t, TabStopOp::ClearAll);
    assert!(t.tabs.next(0, 79).is_none());
    apply_tab_stop_op(&mut t, TabStopOp::ResetDefault);
    assert_eq!(t.tabs.next(0, 79), Some(8));
}

#[test]
fn a_tab_count_flood_returns_after_one_pass() {
    let mut t = term(u16::MAX);
    ht(&mut t, u16::MAX);
    let right = t.screen_state().cursor.col;
    assert_eq!(right, u16::MAX - 1, "stops at the last column");
    cbt(&mut t, u16::MAX);
    // No wall-clock assert: the count loops break as soon as the cursor stops, which the final
    // position shows; the O(cols + count) bound itself is by construction (each scan resumes at
    // the previous stop) and the scans' correctness is Kani's `behaviour_state_tab_scans_*`.
    assert_eq!(t.screen_state().cursor.col, 0);
}

#[test]
fn a_tab_back_that_does_not_move_keeps_a_pending_wrap() {
    // One column: the cursor sits on the limit with a wrap pending and CBT has nowhere to go.
    let mut t = Term::new(&TermConfig::new(Size { rows: 3, cols: 1 }));
    t.screen_state_mut().cursor.pending_wrap = true;
    cbt(&mut t, 1);
    assert!(
        t.screen_state().cursor.pending_wrap,
        "mutation: CBT clears the flag without moving"
    );
    let mut t = term(80);
    cursor::set(&mut t, 0, 79);
    t.screen_state_mut().cursor.pending_wrap = true;
    cbt(&mut t, 1);
    assert_eq!(t.screen_state().cursor.col, 72);
    assert!(
        !t.screen_state().cursor.pending_wrap,
        "a real move clears it"
    );
}
