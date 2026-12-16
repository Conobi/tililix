//! Tracking, resolving, retargeting and untracking anchors on a screen.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{
    AnchorError, AnchorPolicy, AnchorState, DropReason, Pos, HOST_ANCHORS,
};

#[test]
fn an_anchor_on_a_live_cell_resolves_to_that_cell() {
    let mut rig = Rig::new(4, 20);
    rig.lines(2, "t");
    let p = at(&rig.s, 1, 3);
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    assert_eq!(rig.s.anchor_pos(a), AnchorState::At(p));
    rig.line("more");
    assert_eq!(
        rig.s.anchor_pos(a),
        AnchorState::At(p),
        "printing below does not move it"
    );
}

#[test]
fn a_position_below_the_oldest_kept_line_is_refused() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.s.set_history_budget(budget_lines(10));
    rig.lines(400, "x");
    rig.s.settle(&rig.t);
    let first = rig.s.frozen().first_line();
    assert!(first > id_at(first.get() - 1), "lines were pruned");
    let gone = Pos {
        line: id_at(first.get() - 1),
        off: 0,
    };
    assert_eq!(
        rig.s.track(gone, AnchorPolicy::DropOnChange),
        Err(AnchorError::AlreadyPruned)
    );
    let kept = Pos {
        line: first,
        off: 0,
    };
    assert!(rig.s.track(kept, AnchorPolicy::DropOnChange).is_ok());
}

#[test]
fn a_position_on_a_line_that_does_not_exist_yet_is_refused() {
    let mut rig = Rig::new(4, 20);
    let p = at(&rig.s, 3, 0);
    let future = Pos {
        line: p.line.saturating_add(50),
        off: 0,
    };
    assert_eq!(
        rig.s.track(future, AnchorPolicy::DropOnChange),
        Err(AnchorError::AlreadyPruned)
    );
}

#[test]
fn a_stale_handle_resolves_to_dropped_stale_and_never_to_another_anchor() {
    let mut rig = Rig::new(4, 20);
    let p = at(&rig.s, 0, 0);
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    assert!(rig.s.untrack(a));
    let b = rig
        .s
        .track(at(&rig.s, 2, 0), AnchorPolicy::DropOnChange)
        .unwrap();
    assert_eq!(a.slot(), b.slot());
    assert_eq!(rig.s.anchor_pos(a), AnchorState::Dropped(DropReason::Stale));
    assert_eq!(rig.s.anchor_pos(b), AnchorState::At(at(&rig.s, 2, 0)));
    assert!(!rig.s.untrack(a));
}

#[test]
fn retarget_moves_an_anchor() {
    let mut rig = Rig::new(4, 20);
    let a = rig
        .s
        .track(at(&rig.s, 0, 0), AnchorPolicy::ClampOnChange)
        .unwrap();
    let to = at(&rig.s, 3, 5);
    rig.s.retarget(a, to).unwrap();
    assert_eq!(rig.s.anchor_pos(a), AnchorState::At(to));
    let gone = Pos {
        line: to.line.saturating_add(50),
        off: 0,
    };
    assert_eq!(rig.s.retarget(a, gone), Err(AnchorError::AlreadyPruned));
    assert_eq!(
        rig.s.anchor_pos(a),
        AnchorState::At(to),
        "a refused retarget moves nothing"
    );
}

#[test]
fn the_host_quota_is_separate_from_the_placement_quota() {
    let mut rig = Rig::new(4, 20);
    let p = at(&rig.s, 0, 0);
    for _ in 0..HOST_ANCHORS {
        rig.s.track_host(p, AnchorPolicy::DropOnChange).unwrap();
    }
    assert_eq!(
        rig.s.track_host(p, AnchorPolicy::DropOnChange),
        Err(AnchorError::Full)
    );
    assert!(rig.s.track(p, AnchorPolicy::DropOnChange).is_ok());
    assert_eq!(rig.s.anchor_count(), HOST_ANCHORS + 1);
}

/// Catches: `anchor_pos` clamping a column to the row length instead of the grid width, which
/// moves an anchor tracked on a blank cell right of the text.
#[test]
fn an_anchor_on_a_blank_cell_keeps_its_column() {
    let mut rig = Rig::new(4, 20);
    rig.line("ab");
    let p = Pos {
        line: at(&rig.s, 0, 0).line,
        off: 15,
    };
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    assert_eq!(rig.s.anchor_pos(a), AnchorState::At(p));
    rig.lines(2, "z");
    assert_eq!(rig.s.anchor_pos(a), AnchorState::At(p));
}

/// Catches: the row listing clamping a column to the row's text length, which moves an anchor
/// tracked on a blank cell right of the text onto the text, away from where `anchor_pos` puts it.
#[test]
fn the_row_listings_keep_the_column_of_an_anchor_on_a_blank_cell() {
    let mut rig = Rig::new(4, 20);
    rig.line("ab");
    let p = Pos {
        line: at(&rig.s, 0, 0).line,
        off: 15,
    };
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    let mut out = Vec::new();
    rig.s.anchors_in_rows(0..1, &mut out);
    assert_eq!(out, vec![(a, p)]);
    out.clear();
    rig.s.anchors_in_lines(
        Pos {
            line: p.line,
            off: 0,
        }..Pos {
            line: p.line,
            off: 20,
        },
        &mut out,
    );
    assert_eq!(out, vec![(a, p)]);
}
