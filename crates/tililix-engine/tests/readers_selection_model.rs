//! A selection against random terminal activity: accounting and ordering hold at every step, and
//! the selected text follows plain output.

mod selection_support;
use proptest::prelude::*;
use selection_support::*;
use tililix_engine::readers::selection::{Granularity, Synced};
use tililix_engine::storage::ScreenKey;

const ROWS: u16 = 6;
const COLS: u16 = 12;

#[derive(Clone, Debug)]
enum Op {
    Lines(u8),
    Press(u16, u16, u8),
    Extend(u16, u16, u8),
    Sync,
    Ed3,
    Ris,
    Alt,
    Resize(u16, u16, bool),
    History(bool),
    Budget(u8),
    InsertLine(u16),
    Release,
}

fn g(k: u8) -> Granularity {
    match k % 3 {
        0 => Granularity::Char,
        1 => Granularity::Word,
        _ => Granularity::Line,
    }
}

#[allow(clippy::disallowed_types)] // proptest's `prop_oneof!` expands to `std::sync::Arc`
fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => (1_u8..9).prop_map(Op::Lines),
        4 => (0..ROWS, 0..COLS, any::<u8>()).prop_map(|(r, c, k)| Op::Press(r, c, k)),
        4 => (0..ROWS, 0..COLS, any::<u8>()).prop_map(|(r, c, k)| Op::Extend(r, c, k)),
        3 => Just(Op::Sync),
        1 => Just(Op::Ed3),
        1 => Just(Op::Ris),
        1 => Just(Op::Alt),
        2 => (2_u16..9, 2_u16..20, any::<bool>()).prop_map(|(r, c, p)| Op::Resize(r, c, p)),
        1 => any::<bool>().prop_map(Op::History),
        1 => (3_u8..30).prop_map(Op::Budget),
        1 => (0..ROWS).prop_map(Op::InsertLine),
        1 => Just(Op::Release),
    ]
}

/// Runs `ops`; the invariants are checked after every one.
fn run(ops: &[Op]) {
    let mut p = Pane::new(ROWS, COLS);
    p.lines(8, "seed");
    for op in ops {
        let before = p.text();
        let pure_output = matches!(op, Op::Lines(_) | Op::Sync);
        match op {
            Op::Lines(n) => {
                // From the last row, so every line feed scrolls and no output lands on text.
                p.feed(&format!("\x1b[{};1H", p.screen().size().rows));
                p.lines(usize::from(*n), "w");
            }
            Op::Press(r, c, k) => {
                let h = p.hit(*r % p.screen().size().rows, *c % p.screen().size().cols);
                let _ = p.press(h, g(*k));
            }
            Op::Extend(r, c, k) => {
                if p.sel.is_some() {
                    let h = p.hit(*r % p.screen().size().rows, *c % p.screen().size().cols);
                    let _ = p.extend(h, g(*k));
                }
            }
            Op::Sync => {
                if p.sel.is_some() {
                    p.sync();
                }
            }
            Op::Ed3 => p.feed("\x1b[3J"),
            Op::Ris => p.feed("\x1bc"),
            Op::Alt => p.feed(if p.active() == ScreenKey::Primary {
                "\x1b[?1049h"
            } else {
                "\x1b[?1049l"
            }),
            Op::Resize(r, c, pull) => {
                p.rig.set_pull_history(*pull);
                let _ = p.rig.resize(*r, *c);
            }
            Op::History(on) => p.rig.set_history(*on),
            Op::Budget(n) => p.budget_lines(u64::from(*n)),
            Op::InsertLine(r) => p.feed(&format!("\x1b[{};1H\x1b[L", r + 1)),
            Op::Release => p.release(),
        }
        if p.sel.is_some() {
            let result = p.sync();
            check(&mut p, result, before, pure_output);
        } else {
            assert_eq!(p.anchors(), 0, "no selection, no anchors: {op:?}");
        }
    }
    p.release();
    assert_eq!(p.anchors(), 0, "everything given back");
}

fn check(p: &mut Pane, result: Synced, before: Option<String>, pure_output: bool) {
    let sel = p.sel.as_ref().expect("a selection");
    let held = sel.anchors().count();
    if result == Synced::Cleared {
        assert_eq!((held, sel.span()), (0, None));
        assert_eq!(p.anchors(), 0);
        p.sel = None;
        return;
    }
    assert_eq!(p.anchors(), held, "accounting");
    assert!(held == 2 || held == 4, "held {held}");
    if let Some((a, b)) = p.span() {
        assert!(a <= b, "reading order");
        assert!(a.line >= p.first_line(), "inside the kept history");
    }
    if pure_output && matches!(result, Synced::Unchanged | Synced::Moved) {
        if let Some(before) = before {
            // Trailing line ends are not compared: a range that reaches past the text of the
            // open line gains a terminator once output closes that line (a copy-formatter
            // matter, not the selection's).
            let trim = |t: Option<String>| t.map(|t| t.trim_end_matches('\n').to_owned());
            assert_eq!(
                trim(p.text()),
                trim(Some(before)),
                "text follows plain output"
            );
        }
    }
}

proptest! {
    #[test]
    fn a_selection_survives_random_terminal_activity(ops in proptest::collection::vec(op(), 1..40)) {
        run(&ops);
    }
}

/// Every sequence of four from a small alphabet, so the cases the random run may miss are
/// walked once: 8^4 sequences.
#[test]
fn every_short_sequence_keeps_the_invariants() {
    let alphabet = [
        Op::Press(2, 1, 1),
        Op::Extend(4, 3, 0),
        Op::Lines(6),
        Op::Ed3,
        Op::Alt,
        Op::Resize(4, 7, true),
        Op::Budget(4),
        Op::InsertLine(1),
    ];
    let mut runs = 0_u32;
    for a in &alphabet {
        for b in &alphabet {
            for c in &alphabet {
                for d in &alphabet {
                    run(&[a.clone(), b.clone(), c.clone(), d.clone()]);
                    runs += 1;
                }
            }
        }
    }
    assert_eq!(runs, 4096);
}
