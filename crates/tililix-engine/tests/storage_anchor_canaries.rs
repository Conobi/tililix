//! The fork's selection canaries, as anchor scenarios (see its `selection_canaries.rs`).

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{
    AnchorPolicy::{self, ClampOnChange, DropOnChange},
    AnchorState as S, DropReason as R, Fill, HistoryMode, Pos, Region, Size,
};

/// Lines `A B C 1` stored above live rows `2 3 4 5` and a blank row (5 rows, 20 columns).
fn history_rig() -> Rig {
    let mut rig = Rig::new(5, 20).small_blocks(8);
    for t in ["A", "B", "C", "1", "2", "3", "4", "5"] {
        rig.line(t);
    }
    rig.s.settle(&rig.t);
    rig
}

/// The start of stored line `i` (0 is `A`).
fn stored(rig: &Rig, i: u64) -> Pos {
    Pos {
        line: id_at(rig.s.frozen().first_line().get() + i),
        off: 0,
    }
}

macro_rules! mark {
    ($rig:expr, $pos:expr, $policy:expr) => {{
        let pos: Pos = $pos;
        let policy: AnchorPolicy = $policy;
        $rig.s.track(pos, policy).unwrap()
    }};
}

/// A rig whose line limit is `keep`, with `n` more lines then printed: the oldest are pruned.
fn pruned(keep: u64, n: usize) -> Rig {
    let mut rig = history_rig();
    rig.s.set_history_budget(budget_lines(keep));
    rig.lines(n, "x");
    rig.s.settle(&rig.t);
    rig
}

/// Catches: a prune that clamps a clamp-policy anchor into history instead of reporting its loss.
#[test]
fn anchor_prune_reports_a_clamp_anchor_that_lost_its_line() {
    let mut rig = history_rig();
    let a = mark!(rig, stored(&rig, 0), ClampOnChange);
    let first = rig.s.frozen().first_line();
    rig.s.set_history_budget(budget_lines(10));
    rig.lines(12, "x");
    rig.s.settle(&rig.t);
    assert!(rig.s.frozen().first_line() > first);
    assert_eq!(rig.s.anchor_pos(a), S::Dropped(R::Pruned));
}

/// Catches: a prune that drops the wrong side (the anchors above the floor instead of below).
#[test]
fn anchor_prune_drops_exactly_the_anchors_below_the_floor() {
    let mut rig = history_rig();
    let (a, b, c) = (stored(&rig, 0), stored(&rig, 1), stored(&rig, 3));
    let (ha, hb, hc) = (
        mark!(rig, a, DropOnChange),
        mark!(rig, b, DropOnChange),
        mark!(rig, c, DropOnChange),
    );
    rig.s.set_history_budget(budget_lines(10));
    rig.lines(8, "x"); // 4 stored + 8 more lines: the 2 oldest go
    rig.s.settle(&rig.t);
    let first = rig.s.frozen().first_line();
    for (h, p) in [(ha, a), (hb, b), (hc, c)] {
        let lost = p.line < first;
        let want = if lost {
            S::Dropped(R::Pruned)
        } else {
            S::At(p)
        };
        assert_eq!(rig.s.anchor_pos(h), want, "{p:?} against {first:?}");
    }
    assert!(
        matches!(rig.s.anchor_pos(ha), S::Dropped(_)),
        "the oldest line is gone"
    );
}

/// Catches: a selection pair losing both ends when only its older end left (an "upward" pair).
#[test]
fn anchor_prune_keeps_the_surviving_end_of_a_pair_in_either_order() {
    let mut rig = history_rig();
    let (old, new) = (stored(&rig, 0), stored(&rig, 3));
    let (a, b) = (mark!(rig, old, DropOnChange), mark!(rig, new, DropOnChange));
    rig.s.set_history_budget(budget_lines(12));
    rig.lines(10, "x"); // 4 + 10 stored lines, 12 kept: the two oldest go
    rig.s.settle(&rig.t);
    assert_eq!(rig.s.anchor_pos(a), S::Dropped(R::Pruned));
    assert_eq!(rig.s.anchor_pos(b), S::At(new));
}

#[test]
fn anchor_prune_that_drops_every_anchored_line_drops_all() {
    let mut rig = history_rig();
    let ps = [stored(&rig, 0), stored(&rig, 1), stored(&rig, 2)];
    let hs: Vec<_> = ps.iter().map(|p| mark!(rig, *p, DropOnChange)).collect();
    rig.s.set_history_budget(budget_lines(5));
    rig.lines(20, "x");
    rig.s.settle(&rig.t);
    for h in hs {
        assert_eq!(rig.s.anchor_pos(h), S::Dropped(R::Pruned));
    }
}

#[test]
fn anchor_prune_leaves_an_anchor_outside_the_dropped_lines() {
    let mut rig = pruned(6, 3); // 4 + 3 stored lines, 6 kept
    let end = rig.s.frozen().frozen_end();
    let p = Pos {
        line: id_at(end.get() - 1),
        off: 0,
    };
    let a = mark!(rig, p, DropOnChange);
    rig.lines(1, "y"); // prunes again, below the anchor's line
    rig.s.settle(&rig.t);
    assert_eq!(rig.s.anchor_pos(a), S::At(p));
}

#[test]
fn anchor_ed3_drops_an_anchor_inside_the_scrollback() {
    let mut rig = history_rig();
    let a = mark!(rig, stored(&rig, 1), DropOnChange);
    rig.s.erase_scrollback();
    assert_eq!(rig.s.anchor_pos(a), S::Dropped(R::Cleared));
}

#[test]
fn anchor_ed3_drops_a_pair_inside_the_scrollback_in_either_order() {
    let mut rig = history_rig();
    let (p, q) = (stored(&rig, 0), stored(&rig, 2));
    let (a, b) = (mark!(rig, p, DropOnChange), mark!(rig, q, DropOnChange));
    let (c, d) = (mark!(rig, q, DropOnChange), mark!(rig, p, DropOnChange));
    rig.s.erase_scrollback();
    for h in [a, b, c, d] {
        assert_eq!(rig.s.anchor_pos(h), S::Dropped(R::Cleared));
    }
}

/// Catches: ED 3 clearing a live anchor because its pair end was stored (the fork "clamps a
/// selection that starts in it": here only the stored end is lost).
#[test]
fn anchor_ed3_drops_the_stored_start_and_keeps_the_live_end() {
    let mut rig = history_rig();
    let start = mark!(rig, stored(&rig, 1), DropOnChange);
    let end = mark!(rig, at(&rig.s, 1, 0), DropOnChange);
    rig.s.erase_scrollback();
    assert_eq!(rig.s.anchor_pos(start), S::Dropped(R::Cleared));
    assert_eq!(rig.s.anchor_pos(end), S::At(at(&rig.s, 1, 0)));
}

#[test]
fn anchor_ed3_drops_the_stored_end_and_keeps_the_live_start() {
    let mut rig = history_rig();
    let start = mark!(rig, at(&rig.s, 1, 0), DropOnChange);
    let end = mark!(rig, stored(&rig, 1), DropOnChange);
    rig.s.erase_scrollback();
    assert_eq!(rig.s.anchor_pos(end), S::Dropped(R::Cleared));
    assert_eq!(rig.s.anchor_pos(start), S::At(at(&rig.s, 1, 0)));
}

/// Catches: the engine copying the fork's "the selection keeps its screen cells". A narrowing
/// resize re-wraps the text: the anchor keeps its logical `Pos` and its cell changes.
#[test]
fn anchor_narrowing_resize_keeps_the_position_and_moves_the_cell() {
    let mut rig = Rig::new(8, 40).small_blocks(8);
    rig.line(&"abcdefghij".repeat(3)); // 30 cells, one row at 40 columns
    let p = at(&rig.s, 0, 25);
    let a = mark!(rig, p, DropOnChange);
    assert_eq!(find_cell(&rig.s, p), Some((0, 25)));
    rig.resize(8, 10, true, true);
    assert_eq!(rig.s.anchor_pos(a), S::At(p));
    assert_eq!(
        find_cell(&rig.s, p),
        Some((2, 5)),
        "off 25 is the sixth cell of the third row"
    );
}

/// Catches: a resize that loses head rows without history leaving their anchors on recycled rows.
#[test]
fn anchor_resize_without_scrollback_drops_the_anchors_of_rows_cut_off_the_top() {
    let mut rig = Rig::new(6, 20);
    rig.s.set_history_mode(HistoryMode::Off);
    rig.lines(5, "r");
    let gone = mark!(rig, at(&rig.s, 0, 0), DropOnChange);
    let kept_p = at(&rig.s, 5, 0);
    let kept = mark!(rig, kept_p, DropOnChange);
    rig.resize(3, 20, false, false);
    assert_eq!(rig.s.anchor_pos(gone), S::Dropped(R::Pruned));
    assert!(matches!(rig.s.anchor_pos(kept), S::At(_) | S::Dropped(_)));
}

#[test]
fn anchor_lowering_the_line_limit_clears_the_anchors_below_the_new_floor() {
    let mut rig = history_rig();
    let (low, high) = (stored(&rig, 0), stored(&rig, 3));
    let (a, b) = (
        mark!(rig, low, DropOnChange),
        mark!(rig, high, DropOnChange),
    );
    rig.s.set_history_budget(budget_lines(2));
    assert_eq!(rig.s.anchor_pos(a), S::Dropped(R::Cleared));
    assert_eq!(rig.s.anchor_pos(b), S::At(high));
}

#[test]
fn anchor_turning_the_scrollback_off_clears_the_anchors_in_it() {
    let mut rig = history_rig();
    let a = mark!(rig, stored(&rig, 2), DropOnChange);
    let live = mark!(rig, at(&rig.s, 0, 0), DropOnChange);
    rig.s.set_history_mode(HistoryMode::Off);
    assert_eq!(rig.s.anchor_pos(a), S::Dropped(R::Cleared));
    assert!(matches!(rig.s.anchor_pos(live), S::At(_)));
}

#[test]
fn anchor_a_line_feed_without_scrollback_drops_the_anchor_of_the_row_that_left() {
    let mut rig = Rig::new(5, 20);
    rig.s.set_history_mode(HistoryMode::Off);
    let a = mark!(rig, at(&rig.s, 0, 0), DropOnChange);
    rig.s.scroll_up(
        &rig.t,
        Region::full(Size::checked(5, 20).unwrap()),
        1,
        Fill::BLANK,
    );
    assert_eq!(rig.s.anchor_pos(a), S::Dropped(R::Pruned));
}

#[test]
fn anchor_a_line_feed_without_scrollback_clamps_a_clamp_anchor_to_the_top_row() {
    let mut rig = Rig::new(5, 20);
    rig.s.set_history_mode(HistoryMode::Off);
    let a = mark!(rig, at(&rig.s, 0, 7), ClampOnChange);
    rig.s.scroll_up(
        &rig.t,
        Region::full(Size::checked(5, 20).unwrap()),
        1,
        Fill::BLANK,
    );
    assert_eq!(rig.s.anchor_pos(a), S::Clamped(at(&rig.s, 0, 7)));
}
