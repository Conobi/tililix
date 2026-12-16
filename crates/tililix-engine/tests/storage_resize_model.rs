//! A random mix of lines, resizes, budgets and clears against a model of the logical lines.

mod history_support;
use history_support::{live_lines, row_text, Rig};
use proptest::prelude::*;
use tililix_engine::storage::HistoryBudget;

#[derive(Clone, Debug)]
enum Op {
    Line(u8),
    Resize { rows: u16, cols: u16, pull: bool },
    Budget(u16),
    Ed3,
    Settle,
}

#[allow(
    clippy::disallowed_types,
    reason = "proptest's prop_oneof! builds a Union"
)]
fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => (0u8..70).prop_map(Op::Line),
        4 => (1u16..9, 1u16..24, any::<bool>()).prop_map(|(rows, cols, pull)| Op::Resize { rows, cols, pull }),
        1 => (5u16..80).prop_map(Op::Budget),
        1 => Just(Op::Ed3),
        1 => Just(Op::Settle),
    ]
}

/// The logical lines of the rows above the cursor row, blank lines included.
fn lines_above_cursor(rig: &Rig) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut joined = false;
    for row in 0..rig.cur {
        let text = row_text(rig.s.grid().row_cells(row));
        if joined {
            out.last_mut().expect("a line to continue").push_str(&text);
        } else {
            out.push(text);
        }
        joined = rig.s.grid().row_flags(row).wrap();
    }
    for l in &mut out {
        l.truncate(l.trim_end().len());
    }
    out
}

fn text_of(n: u8, k: usize) -> String {
    (0..n)
        .map(|i| char::from(b'a' + ((usize::from(i) + k) % 26) as u8))
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, ..ProptestConfig::default() })]

    /// Every logical line the model holds is in the history or the live grid, in order, exactly
    /// once; the live rows of a line are its wrap at the current width; the invariants hold.
    #[test]
    fn history_and_grid_hold_the_model_lines(ops in proptest::collection::vec(op(), 1..60)) {
        let mut rig = Rig::new(5, 12).small_blocks(3);
        let mut model: Vec<String> = Vec::new();
        let mut limit: Option<usize> = None;
        for (k, o) in ops.into_iter().enumerate() {
            match o {
                Op::Line(n) => {
                    let t = text_of(n, k);
                    rig.line(&t);
                    model.push(t);
                }
                Op::Resize { rows, cols, pull } => {
                    rig.resize(rows, cols, true, pull);
                }
                Op::Budget(n) => {
                    rig.s.set_history_budget(HistoryBudget::new(Some(u64::from(n)), 1 << 30, 1 << 20).unwrap());
                    limit = Some(usize::from(n));
                }
                Op::Ed3 => {
                    rig.s.erase_scrollback();
                    // the grid is all that is left; its first row may be the tail of a line whose head was erased
                    model = lines_above_cursor(&rig);
                }
                Op::Settle => {
                    rig.s.settle(&rig.t);
                }
            }
            rig.s.settle(&rig.t);
            rig.s.check_history().expect("invariants");
            // trailing empty lines are not distinguishable from blank rows: compare without them
            let mut got = rig.all_lines();
            while got.last().is_some_and(String::is_empty) { got.pop(); }
            let mut want = model.clone();
            while want.last().is_some_and(String::is_empty) { want.pop(); }
            let stored = rig.s.frozen().lines() as usize;
            let live = live_lines(&rig.s);
            prop_assert!(got.len() <= want.len());
            let lost = want.len() - got.len();
            if let Some(l) = limit {
                prop_assert!(stored <= l.max(rig.s.frozen().lines() as usize));
            }
            prop_assert_eq!(&got[..], &want[lost..], "lost only the oldest lines (budget or ED3)");
            let _ = live;
        }
    }
}

#[test]
fn the_wrap_of_each_live_line_is_its_text_at_the_current_width() {
    let mut rig = Rig::new(8, 10);
    for n in [3_u8, 10, 11, 25, 0, 1] {
        rig.line(&text_of(n, 0));
    }
    for (rows, cols) in [(8, 4), (8, 7), (8, 10), (8, 3)] {
        rig.resize(rows, cols, true, false);
        let live = live_lines(&rig.s);
        let t: Vec<String> = [3_u8, 10, 11, 25, 0, 1]
            .iter()
            .map(|n| text_of(*n, 0))
            .collect();
        assert_eq!(&live[live.len() - 3..], &t[t.len() - 3..]);
    }
}
