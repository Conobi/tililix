//! Anchors across a resize that does not reflow: an anchor stays on its row and its column is
//! clamped to the new width; the logical offset of text after a cut wrapped row moves with the cut.

#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod history_support;
mod reader_support;
use proptest::prelude::*;
use reader_support::*;
use tililix_engine::storage::{Anchor, AnchorPolicy, AnchorState, Pos};

/// The live grid row and column an anchor sits on (a resize mints new row objects, so the grid
/// row, not the row's identity, is what stays).
fn place(rig: &Rig, a: Anchor) -> Option<(u16, u16)> {
    let (AnchorState::At(p) | AnchorState::Clamped(p)) = rig.s.anchor_pos(a) else {
        return None;
    };
    find_cell(&rig.s, p)
}

/// Catches: a non-reflow cut that re-places anchors by offset (moving them to another row) or
/// keeps the column past the new width.
#[test]
fn a_cut_wrapped_row_moves_the_offsets_after_it_and_clamps_the_column() {
    let mut rig = Rig::new(4, 10);
    rig.line(&"abcdefghij".repeat(2)); // rows 0 and 1: one logical line of 20 cells
    let line = at(&rig.s, 0, 0).line;
    let inside = rig
        .s
        .track(at(&rig.s, 1, 3), AnchorPolicy::DropOnChange)
        .unwrap();
    let edge = rig
        .s
        .track(at(&rig.s, 1, 8), AnchorPolicy::DropOnChange)
        .unwrap();
    assert_eq!(pos_of(&rig.s, inside), Pos { line, off: 13 });
    rig.resize(4, 6, false, false);
    // row 0 keeps 6 cells, so row 1 starts at offset 6; its column 8 is cut to column 5
    assert_eq!(
        rig.s.anchor_pos(inside),
        AnchorState::At(Pos { line, off: 9 })
    );
    assert_eq!(
        rig.s.anchor_pos(edge),
        AnchorState::At(Pos { line, off: 11 })
    );
    rig.resize(4, 12, false, false); // widening pads the cells, the column stays, the wrap ends
    let second = at(&rig.s, 1, 3).line;
    assert_ne!(second, line, "the widened first row no longer continues");
    assert_eq!(
        rig.s.anchor_pos(inside),
        AnchorState::At(Pos {
            line: second,
            off: 3
        })
    );
}

/// Catches: a non-reflow resize that keeps fewer rows than the grid still has, dropping anchors
/// on rows that stay.
#[test]
fn a_cols_only_change_without_reflow_keeps_every_anchor_on_its_row() {
    let mut rig = Rig::new(6, 20);
    for i in 0..6 {
        rig.line(&format!("row {i} {}", "x".repeat(10)));
    }
    let mut kept = Vec::new();
    for r in 0..5 {
        let a = rig
            .s
            .track(at(&rig.s, r, 4), AnchorPolicy::DropOnChange)
            .unwrap();
        kept.push((a, place(&rig, a).unwrap().0));
    }
    for cols in [12, 5, 30, 4] {
        rig.resize(6, cols, false, false);
        for (a, row) in &kept {
            let (r, c) = place(&rig, *a).expect("still on a live row");
            assert_eq!(r, *row, "{cols} columns");
            assert_eq!(c, 4.min(cols - 1), "{cols} columns");
        }
    }
}

#[derive(Clone, Debug)]
enum Op {
    Print(String),
    Track(u16, u16),
    Cut(u16, u16),
    Settle,
}

#[allow(clippy::disallowed_types)] // proptest's `prop_oneof!` expands to `std::sync::Arc`
fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => "[a-z]{1,70}".prop_map(Op::Print),
        3 => (0u16..8, 0u16..30).prop_map(|(r, c)| Op::Track(r, c)),
        4 => (2u16..9, 2u16..30).prop_map(|(r, c)| Op::Cut(r, c)),
        1 => Just(Op::Settle),
    ]
}

fn run(ops: &[Op]) {
    let mut rig = Rig::new(6, 20).small_blocks(8);
    let mut anchors: Vec<(Anchor, Option<(u16, u16)>)> = Vec::new();
    for op in ops {
        let before = rig.s.size();
        match op {
            Op::Print(t) => rig.line(t),
            Op::Track(r, c) => {
                let size = rig.s.size();
                let has_text = *r < size.rows
                    && *c < size.cols
                    && rig
                        .s
                        .grid()
                        .row_cells(*r)
                        .get(usize::from(*c))
                        .and_then(|x| x.scalar())
                        .is_some();
                if has_text {
                    if let Ok(a) = rig.s.track(at(&rig.s, *r, *c), AnchorPolicy::DropOnChange) {
                        anchors.push((a, None));
                    }
                }
            }
            Op::Cut(r, c) => {
                rig.resize(*r, *c, false, false);
            }
            Op::Settle => {
                rig.s.settle(&rig.t);
            }
        }
        let after = rig.s.size();
        for (a, was) in &mut anchors {
            let now = place(&rig, *a);
            if let (Op::Cut(..), Some((row, col))) = (op, *was) {
                let shrank = after.rows < before.rows;
                match rig.s.anchor_pos(*a) {
                    AnchorState::Clamped(p) => panic!("a drop-policy anchor was clamped to {p:?}"),
                    AnchorState::At(_) => match now {
                        Some((r, c)) => {
                            if !shrank {
                                assert_eq!(r, row, "the anchor changed grid row after {op:?}");
                            }
                            assert_eq!(c, col.min(after.cols - 1), "after {op:?}");
                        }
                        // stored above the window: only when the window got shorter
                        None => assert!(shrank, "left the grid without a shorter window: {op:?}"),
                    },
                    AnchorState::Dropped(_) => assert!(shrank, "dropped without a shorter window"),
                }
            }
            *was = now;
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, ..ProptestConfig::default() })]
    #[test]
    fn a_resize_without_reflow_keeps_anchors_on_their_rows(ops in proptest::collection::vec(op(), 1..40)) {
        run(&ops);
    }
}
