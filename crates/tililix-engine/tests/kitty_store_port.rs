//! The fake screen behaves like storage's anchors: positions, drops, history, limits.

use tililix_engine::graphics::store::port::{
    Anchor, AnchorError, AnchorPolicy, AnchorSink, AnchorState, DropReason, ScreenPort,
};
use tililix_engine::graphics::store::rig::FakeScreen;

fn screen() -> FakeScreen {
    FakeScreen::new(5, 10, (10, 20))
}

fn track_at(s: &mut FakeScreen, row: u16, col: u16) -> Anchor {
    s.set_cursor(row, col);
    let pos = s.cursor_pos();
    s.track(pos, AnchorPolicy::DropOnChange).expect("room")
}

#[test]
fn track_names_the_cursor_cell_and_untrack_forgets_it() {
    let mut s = screen();
    let a = track_at(&mut s, 2, 3);
    let want = s.pos_of_cell(2, 3);
    assert_eq!(s.anchor_pos(a), AnchorState::At(want));
    assert_eq!(s.tracked(), 1);
    s.untrack(a);
    assert_eq!(s.tracked(), 0);
    assert_eq!(s.anchor_pos(a), AnchorState::Dropped(DropReason::Stale));
}

#[test]
fn anchors_in_rows_lists_live_rows_in_row_order() {
    let mut s = screen();
    let (a, b, c) = (
        track_at(&mut s, 3, 0),
        track_at(&mut s, 1, 0),
        track_at(&mut s, 4, 9),
    );
    let all: Vec<Anchor> = s
        .anchors_in_rows(0..5)
        .into_iter()
        .map(|(a, _)| a)
        .collect();
    assert_eq!(all, vec![b, a, c]);
    let mid: Vec<Anchor> = s
        .anchors_in_rows(2..4)
        .into_iter()
        .map(|(a, _)| a)
        .collect();
    assert_eq!(mid, vec![a]);
}

#[test]
fn scrolling_without_history_drops_the_rows_that_left_and_reports_them() {
    let mut s = FakeScreen::new(5, 10, (10, 20)).without_history();
    let a = track_at(&mut s, 0, 0);
    s.scroll_up(1);
    assert_eq!(s.anchor_pos(a), AnchorState::Dropped(DropReason::Pruned));
    let events = s.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].anchor, a);
    assert!(s.anchors_in_rows(0..5).is_empty());
    assert_eq!(
        s.tracked(),
        1,
        "a dropped anchor stays registered until untracked"
    );
}

#[test]
fn scrolling_with_history_keeps_the_anchor_but_not_in_the_live_rows() {
    let mut s = screen();
    let a = track_at(&mut s, 0, 0);
    s.scroll_up(2);
    assert!(s.take_events().is_empty());
    assert!(s.anchors_in_rows(0..5).is_empty());
    assert!(matches!(s.anchor_pos(a), AnchorState::At(_)));
}

#[test]
fn erasing_the_scrollback_drops_history_anchors_as_cleared() {
    let mut s = screen();
    let a = track_at(&mut s, 0, 0);
    s.scroll_up(1);
    s.erase_scrollback();
    assert_eq!(s.anchor_pos(a), AnchorState::Dropped(DropReason::Cleared));
    assert_eq!(s.take_events().len(), 1);
}

#[test]
fn the_anchor_table_can_be_full_and_a_position_can_be_already_pruned() {
    let mut s = FakeScreen::new(5, 10, (10, 20)).with_max_anchors(1);
    track_at(&mut s, 0, 0);
    let pos = s.cursor_pos();
    assert_eq!(
        s.track(pos, AnchorPolicy::DropOnChange),
        Err(AnchorError::Full)
    );
    let mut s = screen();
    s.fail_next_track(AnchorError::AlreadyPruned);
    let pos = s.cursor_pos();
    assert_eq!(
        s.track(pos, AnchorPolicy::DropOnChange),
        Err(AnchorError::AlreadyPruned)
    );
    assert!(s.track(pos, AnchorPolicy::DropOnChange).is_ok(), "one-shot");
}

#[test]
fn index_moves_the_cursor_and_scrolls_at_the_bottom() {
    let mut s = screen();
    s.set_cursor(4, 0);
    let before = s.pos_of_cell(0, 0);
    s.index();
    assert_eq!(s.cursor(), (4, 0));
    assert_ne!(
        s.pos_of_cell(0, 0),
        before,
        "the top row is a new line after a scroll"
    );
    assert_eq!(s.index_calls, 1);
}
