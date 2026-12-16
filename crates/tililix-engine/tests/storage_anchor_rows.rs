//! Resolving anchors by row range or line range, and draining their events.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{AnchorPolicy, EventFlags, Pos};

#[test]
fn anchors_in_rows_lists_the_anchors_of_those_rows_in_row_then_column_order() {
    let mut rig = Rig::new(6, 20);
    rig.lines(3, "r");
    let (p1, p2, p3) = (at(&rig.s, 4, 7), at(&rig.s, 4, 2), at(&rig.s, 1, 0));
    let a1 = rig.s.track(p1, AnchorPolicy::DropOnChange).unwrap();
    let a2 = rig.s.track(p2, AnchorPolicy::DropOnChange).unwrap();
    let _a3 = rig.s.track(p3, AnchorPolicy::DropOnChange).unwrap();
    let mut out = Vec::new();
    rig.s.anchors_in_rows(3..6, &mut out);
    assert_eq!(out, vec![(a2, p2), (a1, p1)]);
    out.clear();
    rig.s.anchors_in_rows(0..0, &mut out);
    assert!(out.is_empty());
}

#[test]
fn anchors_in_lines_covers_frozen_and_live_anchors_in_position_order() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.lines(60, "q");
    rig.s.settle(&rig.t);
    let first = rig.s.frozen().first_line();
    let (lo, hi) = (
        Pos {
            line: first,
            off: 0,
        },
        at(&rig.s, 3, 0),
    );
    let a = rig.s.track(lo, AnchorPolicy::DropOnChange).unwrap();
    let b = rig.s.track(hi, AnchorPolicy::DropOnChange).unwrap();
    let mut out = Vec::new();
    rig.s.anchors_in_lines(
        lo..Pos {
            line: hi.line,
            off: u32::MAX,
        },
        &mut out,
    );
    assert_eq!(out, vec![(a, lo), (b, hi)]);
}

#[test]
fn take_history_events_on_a_quiet_screen_returns_nothing() {
    let mut rig = Rig::new(4, 20);
    let _a = rig
        .s
        .track(at(&rig.s, 0, 0), AnchorPolicy::DropOnChange)
        .unwrap();
    let mut notices = Vec::new();
    let mut events = Vec::new();
    assert_eq!(
        rig.s.take_history_events(&mut notices, &mut events),
        EventFlags::default()
    );
    assert!(events.is_empty() && notices.is_empty());
}

use tililix_engine::storage::{ClearEpoch, Fill, Region, Size};

#[test]
fn row_uid_names_a_row_and_find_row_uid_finds_it_after_a_scroll() {
    let mut rig = Rig::new(5, 20);
    let uid = rig.s.row_uid(3).expect("a live row");
    assert_eq!(rig.s.find_row_uid(uid), Some(3));
    rig.s.scroll_up(
        &rig.t,
        Region::full(Size::checked(5, 20).unwrap()),
        1,
        Fill::BLANK,
    );
    assert_eq!(rig.s.find_row_uid(uid), Some(2), "the row object moved up");
    assert_eq!(rig.s.row_uid(9), None);
}

#[test]
fn a_row_uid_that_left_the_grid_is_not_found() {
    let mut rig = Rig::new(3, 20);
    let uid = rig.s.row_uid(0).unwrap();
    rig.lines(10, "g");
    rig.s.settle(&rig.t);
    assert_eq!(rig.s.find_row_uid(uid), None);
}

/// Catches: the epoch bumping on a prune (only ED 3, RIS and history off clear the scrollback).
#[test]
fn the_clear_epoch_counts_clears_not_prunes() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    let epoch: ClearEpoch = rig.s.clear_epoch_handle();
    let e0 = epoch.current();
    rig.s.set_history_budget(budget_lines(20));
    rig.lines(200, "e");
    rig.s.settle(&rig.t);
    assert_eq!(epoch.current(), e0);
    rig.s.erase_scrollback();
    assert!(epoch.current() > e0);
    let e1 = epoch.current();
    rig.s.reset();
    assert!(epoch.current() > e1);
    let h = rig.s.clear_epoch_handle();
    assert_eq!(h.current(), epoch.current(), "handles share one counter");
}

#[test]
fn history_state_reports_the_sealed_end() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.lines(50, "s");
    rig.s.settle(&rig.t);
    let st = rig.s.history_state();
    assert_eq!(st.sealed_end, rig.s.history().sealed_end());
}
