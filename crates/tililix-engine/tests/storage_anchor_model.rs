//! Anchors against a model: a position never changes while its text is kept.

mod history_support;
mod reader_support;
use proptest::prelude::*;
use reader_support::*;
use tililix_engine::storage::{Anchor, AnchorPolicy, AnchorState, Pos};

#[derive(Clone, Debug)]
enum Op {
    Print(String),
    Track(u16, u16),
    Resize(u16, u16, bool, bool),
    Settle,
    Budget(u64),
}

#[allow(clippy::disallowed_types)] // proptest's `prop_oneof!` expands to `std::sync::Arc`
fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => "[a-z]{1,120}".prop_map(Op::Print),
        3 => (0u16..9, 0u16..40).prop_map(|(r, c)| Op::Track(r, c)),
        // Only reflowing resizes keep positions: a cut pads or clamps the cells of wrapped rows.
        3 => (3u16..9, 3u16..40, any::<bool>()).prop_map(|(r, c, p)| Op::Resize(r, c, true, p)),
        1 => Just(Op::Settle),
        1 => (6u64..60).prop_map(Op::Budget),
    ]
}

fn run(ops: &[Op]) {
    let mut rig = Rig::new(6, 20).small_blocks(8);
    let mut model: Vec<(Anchor, Pos)> = Vec::new();
    for op in ops {
        match op {
            Op::Print(t) => rig.line(t),
            Op::Track(r, c) => {
                let size = rig.s.size();
                let text = rig
                    .s
                    .grid()
                    .row_cells(*r)
                    .get(usize::from(*c))
                    .and_then(|x| x.scalar());
                if *r < size.rows && *c < size.cols && text.is_some() {
                    let p = at(&rig.s, *r, *c);
                    if let Ok(a) = rig.s.track(p, AnchorPolicy::DropOnChange) {
                        model.push((a, p));
                    }
                }
            }
            Op::Resize(r, c, f, p) => {
                rig.resize(*r, *c, *f, *p);
            }
            Op::Settle => {
                rig.s.settle(&rig.t);
            }
            Op::Budget(n) => rig.s.set_history_budget(budget_lines(*n)),
        }
        let (mut notices, mut events) = (Vec::new(), Vec::new());
        rig.s.take_history_events(&mut notices, &mut events);
        for (a, p) in &model {
            match rig.s.anchor_pos(*a) {
                AnchorState::At(q) => assert_eq!(q, *p, "after {op:?}"),
                AnchorState::Dropped(_) => {} // pruned, cleared or fell below a short grid
                AnchorState::Clamped(q) => panic!("a drop-policy anchor was clamped to {q:?}"),
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]
    #[test]
    fn anchors_keep_their_position_through_any_sequence(ops in proptest::collection::vec(op(), 1..40)) {
        run(&ops);
    }
}

/// The nastiest shrink kept as a fixed case: wrap, narrow, freeze, widen with pull.
#[test]
fn wrap_narrow_freeze_widen_with_pull_keeps_every_position() {
    run(&[
        Op::Print("a".repeat(100)),
        Op::Track(1, 4),
        Op::Track(3, 9),
        Op::Resize(6, 7, true, false),
        Op::Print("b".repeat(60)),
        Op::Print("c".repeat(60)),
        Op::Settle,
        Op::Resize(6, 40, true, true),
    ]);
}
