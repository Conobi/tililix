//! Prune, ED 3, RIS, history off and a lowered budget against anchors.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{Anchor, AnchorPolicy, AnchorState, DropReason, HistoryMode, Pos};

fn old_anchor(rig: &mut Rig) -> Anchor {
    rig.lines(40, "o");
    rig.s.settle(&rig.t);
    let first = rig.s.frozen().first_line();
    rig.s
        .track(
            Pos {
                line: first,
                off: 0,
            },
            AnchorPolicy::DropOnChange,
        )
        .unwrap()
}

/// Catches: dropping everything below the old floor, or nothing, instead of exactly the lines the
/// freeze's own prune removed (the line limit is exact: `first_line == frozen_end - limit`).
#[test]
fn a_prune_drops_exactly_the_anchors_below_the_new_first_line() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.s.set_history_budget(budget_lines(10));
    rig.lines(30, "o");
    rig.s.settle(&rig.t);
    let (first, end) = (rig.s.frozen().first_line(), rig.s.frozen().frozen_end());
    let old = rig
        .s
        .track(
            Pos {
                line: first,
                off: 0,
            },
            AnchorPolicy::DropOnChange,
        )
        .unwrap();
    let young_pos = Pos {
        line: id_at(end.get() - 1),
        off: 0,
    };
    let young = rig.s.track(young_pos, AnchorPolicy::DropOnChange).unwrap();
    rig.lines(6, "p");
    rig.s.settle(&rig.t);
    assert!(rig.s.frozen().first_line() > first, "the freeze pruned");
    assert_eq!(
        rig.s.anchor_pos(old),
        AnchorState::Dropped(DropReason::Pruned)
    );
    assert_eq!(rig.s.anchor_pos(young), AnchorState::At(young_pos));
}

#[test]
fn lowering_the_line_budget_drops_the_anchors_below_the_floor_as_cleared() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    let old = old_anchor(&mut rig);
    let end = rig.s.frozen().frozen_end();
    let young_pos = Pos {
        line: id_at(end.get() - 1),
        off: 0,
    };
    let young = rig.s.track(young_pos, AnchorPolicy::DropOnChange).unwrap();
    rig.s.set_history_budget(budget_lines(8));
    assert_eq!(
        rig.s.anchor_pos(old),
        AnchorState::Dropped(DropReason::Cleared)
    );
    assert_eq!(rig.s.anchor_pos(young), AnchorState::At(young_pos));
}

#[test]
fn ed3_drops_every_stored_anchor_as_cleared_and_keeps_live_ones() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    let old = old_anchor(&mut rig);
    let live = rig
        .s
        .track(at(&rig.s, 2, 1), AnchorPolicy::DropOnChange)
        .unwrap();
    rig.s.erase_scrollback();
    assert_eq!(
        rig.s.anchor_pos(old),
        AnchorState::Dropped(DropReason::Cleared)
    );
    assert_eq!(rig.s.anchor_pos(live), AnchorState::At(at(&rig.s, 2, 1)));
}

#[test]
fn ris_drops_every_anchor_as_cleared() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    let old = old_anchor(&mut rig);
    let live = rig
        .s
        .track(at(&rig.s, 2, 1), AnchorPolicy::ClampOnChange)
        .unwrap();
    rig.s.reset();
    assert_eq!(
        rig.s.anchor_pos(old),
        AnchorState::Dropped(DropReason::Cleared)
    );
    assert_eq!(
        rig.s.anchor_pos(live),
        AnchorState::Dropped(DropReason::Cleared)
    );
}

#[test]
fn switching_history_off_drops_the_stored_anchors_as_cleared() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    let old = old_anchor(&mut rig);
    rig.s.set_history_mode(HistoryMode::Off);
    assert_eq!(
        rig.s.anchor_pos(old),
        AnchorState::Dropped(DropReason::Cleared)
    );
}

/// Catches: dropping anchors on the prune's notice (a second, later drain) instead of in the
/// prune: an anchor read between the prune and the drain would resolve below `first_line`.
#[test]
fn an_anchor_never_resolves_below_the_first_kept_line() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.s.set_history_budget(budget_lines(16));
    let mut anchors = Vec::new();
    for _ in 0..6 {
        rig.lines(30, "k");
        let first = rig.s.frozen().first_line();
        if let Ok(a) = rig.s.track(
            Pos {
                line: first,
                off: 0,
            },
            AnchorPolicy::DropOnChange,
        ) {
            anchors.push(a);
        }
        rig.s.settle(&rig.t);
        let first = rig.s.frozen().first_line();
        for a in &anchors {
            if let AnchorState::At(p) = rig.s.anchor_pos(*a) {
                assert!(p.line >= first, "{p:?} below {first:?}");
            }
        }
    }
    assert!(anchors
        .iter()
        .any(|a| matches!(rig.s.anchor_pos(*a), AnchorState::Dropped(_))));
}

/// Catches: anchors left on stored lines the cut removed (they would resolve to nothing).
#[test]
fn truncating_the_tail_drops_anchors_on_the_removed_lines_as_discarded_and_clamps_the_others() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.lines(30, "t");
    rig.s.settle(&rig.t);
    let end = rig.s.frozen().frozen_end();
    let keep = Pos {
        line: id_at(end.get() - 2),
        off: 0,
    };
    let tail = Pos {
        line: id_at(end.get() - 1),
        off: 0,
    };
    let k = rig.s.track(keep, AnchorPolicy::DropOnChange).unwrap();
    let a = rig.s.track(tail, AnchorPolicy::DropOnChange).unwrap();
    let c = rig.s.track(tail, AnchorPolicy::ClampOnChange).unwrap();
    let report = rig.s.truncate_tail(tail.line, false);
    assert_eq!(report.lines_removed, 1);
    assert_eq!(rig.s.anchor_pos(k), AnchorState::At(keep));
    assert_eq!(
        rig.s.anchor_pos(a),
        AnchorState::Dropped(DropReason::Discarded)
    );
    let AnchorState::Clamped(p) = rig.s.anchor_pos(c) else {
        panic!("clamped")
    };
    assert_eq!(
        p,
        Pos {
            line: tail.line,
            off: 0
        },
        "the first line after the cut: the open or first live line"
    );
}
