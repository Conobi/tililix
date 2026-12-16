//! Anchors on rows that scroll, are inserted, deleted, or pushed off the screen.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{AnchorPolicy, AnchorState, DropReason, Fill, Region, Size};

#[test]
fn an_anchor_follows_its_row_up_the_screen() {
    let mut rig = Rig::new(5, 20);
    rig.lines(4, "m");
    let p = at(&rig.s, 3, 2);
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    rig.s.scroll_up(
        &rig.t,
        Region::full(Size::checked(5, 20).unwrap()),
        2,
        Fill::BLANK,
    );
    assert_eq!(pos_of(&rig.s, a), p, "same text, same Pos");
    assert_eq!(at(&rig.s, 1, 2), p);
}

#[test]
fn rows_scrolled_off_a_screen_without_history_drop_their_anchors_as_pruned() {
    let mut rig = Rig::new(5, 20);
    rig.s
        .set_history_mode(tililix_engine::storage::HistoryMode::Off);
    let a = rig
        .s
        .track(at(&rig.s, 0, 0), AnchorPolicy::DropOnChange)
        .unwrap();
    rig.s.scroll_up(
        &rig.t,
        Region::full(Size::checked(5, 20).unwrap()),
        1,
        Fill::BLANK,
    );
    assert_eq!(
        rig.s.anchor_pos(a),
        AnchorState::Dropped(DropReason::Pruned)
    );
}

#[test]
fn delete_lines_drops_the_deleted_rows_anchors_as_discarded_and_reports_it_once() {
    let mut rig = Rig::new(5, 20);
    let a = rig
        .s
        .track(at(&rig.s, 2, 0), AnchorPolicy::DropOnChange)
        .unwrap();
    rig.s.delete_lines(
        2,
        1,
        Region::full(Size::checked(5, 20).unwrap()),
        Fill::BLANK,
    );
    assert_eq!(
        rig.s.anchor_pos(a),
        AnchorState::Dropped(DropReason::Discarded)
    );
    let (mut notices, mut events) = (Vec::new(), Vec::new());
    rig.s.take_history_events(&mut notices, &mut events);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].anchor, a);
    events.clear();
    rig.s.take_history_events(&mut notices, &mut events);
    assert!(events.is_empty(), "an event is delivered once");
}

#[test]
fn a_clamping_anchor_moves_to_the_row_that_took_the_place_and_reports_clamped() {
    let mut rig = Rig::new(5, 20);
    let a = rig
        .s
        .track(at(&rig.s, 2, 4), AnchorPolicy::ClampOnChange)
        .unwrap();
    rig.s.delete_lines(
        2,
        1,
        Region::full(Size::checked(5, 20).unwrap()),
        Fill::BLANK,
    );
    let AnchorState::Clamped(p) = rig.s.anchor_pos(a) else {
        panic!("clamped")
    };
    assert_eq!(
        p,
        at(&rig.s, 2, 4),
        "the row now at the top of the deleted span, same column"
    );
    let to = at(&rig.s, 0, 0);
    rig.s.retarget(a, to).unwrap();
    assert_eq!(
        rig.s.anchor_pos(a),
        AnchorState::At(to),
        "retarget clears the clamped mark"
    );
}

/// Catches: the hook running only when history is on, or only on the `scroll_up` entry point,
/// which leaves anchors pointing at recycled rows after IL, DL and SD.
#[test]
fn every_row_removing_edit_drops_or_clamps_its_anchors() {
    for op in 0..3 {
        let mut rig = Rig::new(5, 20);
        let a = rig
            .s
            .track(at(&rig.s, 4, 0), AnchorPolicy::DropOnChange)
            .unwrap();
        let r = Region::full(Size::checked(5, 20).unwrap());
        match op {
            0 => drop(rig.s.insert_lines(0, 1, r, Fill::BLANK)),
            1 => drop(rig.s.scroll_down(r, 1, Fill::BLANK)),
            _ => drop(rig.s.insert_lines(2, 3, r, Fill::BLANK)),
        }
        assert_eq!(
            rig.s.anchor_pos(a),
            AnchorState::Dropped(DropReason::Discarded),
            "op {op}"
        );
    }
}

/// Catches: scanning every anchor per scrolled row (quadratic) instead of the anchors of the
/// rows that left: 16 k placements on live rows, one IL, `anchors_touched` equals those on the
/// rows that really moved, and the call returns.
#[test]
fn il_flood_with_16k_placements_touches_only_the_leaving_rows() {
    let mut rig = Rig::new(24, 80);
    for i in 0..16_000u32 {
        // under MAX_ANCHORS (65 536)
        let row = u16::try_from(i % 24).unwrap();
        rig.s
            .track(
                at(&rig.s, row, u16::try_from(i % 80).unwrap()),
                AnchorPolicy::DropOnChange,
            )
            .unwrap();
    }
    let before = rig.s.stats().anchors_touched;
    rig.s.insert_lines(
        0,
        1,
        Region::full(Size::checked(24, 80).unwrap()),
        Fill::BLANK,
    );
    let touched = rig.s.stats().anchors_touched - before;
    assert!(
        touched > 0 && touched < 1_500,
        "only the bottom row's anchors: {touched}"
    );
}
