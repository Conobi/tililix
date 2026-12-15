//! Random scroll/freeze sequences against a string-level model of the join and trim rules.

use proptest::prelude::*;
use tililix_engine::storage::{
    CellAttrs, Fill, FreezeLimits, Region, RowFlags, Screen, ScreenKey, Size, StyleId,
    TableBudgets, Tables,
};

const D: StyleId = StyleId::DEFAULT;

#[derive(Clone, Debug)]
enum Op {
    Put { row: u16, text: String },
    Flags { row: u16, wrap: bool, cont: bool },
    Scroll(u16),
    FreezePending,
    Settle,
}

// proptest's `prop_oneof!` expands to `std::sync::Arc`, which the engine lint bans.
#[allow(clippy::disallowed_types)]
fn op(rows: u16) -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (0..rows, "[a-d ]{0,8}").prop_map(|(row, text)| Op::Put { row, text }),
        3 => (0..rows, any::<bool>(), any::<bool>())
            .prop_map(|(row, wrap, cont)| Op::Flags { row, wrap, cont }),
        3 => (1..=rows).prop_map(Op::Scroll),
        1 => Just(Op::FreezePending),
        1 => Just(Op::Settle),
    ]
}

/// One departed row as the model sees it: its full text and flags.
#[derive(Clone, Debug)]
struct Gone {
    text: String,
    wrap: bool,
    cont: bool,
}

/// What the model replays: a departed row, or a settle (which closes the open line for good when
/// the live top row does not continue it, whatever flag that row gets afterwards).
#[derive(Clone, Debug)]
enum Ev {
    Row(Gone),
    Settle { top_cont: bool },
}

/// The model: join on `wrap`+`cont`, trim only the last row of a line, count chars as cells.
fn model_lines(events: &[Ev], live_continues: bool) -> Vec<(String, u32)> {
    let mut out = Vec::new();
    let mut open: Option<Vec<String>> = None;
    let close = |parts: Vec<String>, out: &mut Vec<(String, u32)>| {
        let mut parts = parts;
        if let Some(last) = parts.last_mut() {
            let t = last.trim_end_matches(' ').to_owned();
            *last = t;
        }
        let text: String = parts.concat();
        let cells = u32::try_from(text.chars().count()).unwrap();
        out.push((text, cells));
    };
    for ev in events {
        let r = match ev {
            Ev::Row(r) => r,
            Ev::Settle { top_cont } => {
                if !top_cont {
                    if let Some(parts) = open.take() {
                        close(parts, &mut out);
                    }
                }
                continue;
            }
        };
        if open.is_some() && !r.cont {
            close(open.take().unwrap(), &mut out);
        }
        let parts = open.get_or_insert_with(Vec::new);
        parts.push(r.text.clone());
        if !r.wrap {
            close(open.take().unwrap(), &mut out);
        }
    }
    // A line still open at the end is an orphan unless the live top row continues it; the freezer
    // closes an orphan when it settles, and keeps a continued line open (not stored yet).
    if let Some(parts) = open.take() {
        if !live_continues {
            close(parts, &mut out);
        }
    }
    out
}

fn run(rows: u16, cols: u16, ops: &[Op], batch: usize) -> (Vec<(String, u32)>, Vec<Ev>, Screen) {
    let mut s = Screen::new(ScreenKey::Primary, Size { rows, cols }).unwrap();
    let t = Tables::new(TableBudgets::default(), 9);
    s.frozen_mut().set_limits(FreezeLimits {
        batch_rows: batch,
        seal_lines: 4,
        ..FreezeLimits::default()
    });
    let mut gone = Vec::new();
    for o in ops {
        match o {
            Op::Put { row, text } => {
                let bytes: Vec<u8> = text.bytes().collect();
                s.grid_mut().erase_cells(*row, 0..cols, Fill::BLANK);
                s.grid_mut().put_ascii(*row, 0, &bytes, D, CellAttrs::NONE);
            }
            Op::Flags { row, wrap, cont } => {
                let f = RowFlags::EMPTY
                    .with_wrap(*wrap)
                    .with_wrap_continuation(*cont);
                s.grid_mut().set_row_flags(*row, f);
            }
            Op::Scroll(n) => {
                for r in 0..*n {
                    let text: String = s
                        .grid()
                        .row_cells(r)
                        .iter()
                        .map(|c| c.scalar().unwrap_or(' '))
                        .collect();
                    let f = s.grid().row_flags(r);
                    gone.push(Ev::Row(Gone {
                        text,
                        wrap: f.wrap(),
                        cont: f.wrap_continuation(),
                    }));
                }
                let full = Region::full(s.size());
                s.scroll_up(&t, full, *n, Fill::BLANK);
            }
            Op::FreezePending => {
                s.freeze_pending(&t);
            }
            Op::Settle => {
                s.settle(&t);
                gone.push(Ev::Settle {
                    top_cont: s.grid().row_flags(0).wrap_continuation(),
                });
            }
        }
    }
    s.settle(&t);
    let f = s.frozen();
    let mut lines = Vec::new();
    let mut id = f.first_line();
    while id < f.frozen_end() {
        let l = f.line(id).unwrap().unwrap();
        lines.push((l.text, l.cells));
        id = id.saturating_add(1);
    }
    (lines, gone, s)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// Axes varied: grid 2..=6 rows by 3..=8 cols, up to 60 operations, wrap and continuation
    /// flags in any combination (including a continuation after a hard row), batch size 3.
    /// Axes fixed: ASCII default-style text (styles and wide cells have their own tests), one
    /// screen, no resize or erase-into-history (other plans). Catches: any change to the join or
    /// trim rule, a line id that drifts from `first_live_line`, a dropped row.
    #[test]
    fn freeze_equals_the_string_model(
        rows in 2_u16..=6, cols in 3_u16..=8,
        ops in prop::collection::vec(op(6), 0..60),
    ) {
        let ops: Vec<Op> = ops.into_iter().map(|o| match o {
            Op::Put { row, text } => Op::Put { row: row % rows, text: text.chars().take(usize::from(cols)).collect() },
            Op::Flags { row, wrap, cont } => Op::Flags { row: row % rows, wrap, cont },
            Op::Scroll(n) => Op::Scroll(1 + (n - 1) % rows),
            o => o,
        }).collect();
        let (lines, gone, s) = run(rows, cols, &ops, 3);
        let expect = model_lines(&gone, s.grid().row_flags(0).wrap_continuation());
        prop_assert_eq!(&lines, &expect);
        prop_assert_eq!(s.frozen().frozen_end(), s.first_live_line());
        prop_assert_eq!(s.stats().pending_dropped, 0);
    }

    /// Axes varied: batch size in {1, 7, 64} over the same operation list. Axes fixed: the
    /// operations themselves (the property is that batching is invisible). Catches: a batch
    /// boundary that changes a join, a trim or a seal.
    #[test]
    fn batching_is_invisible(
        ops in prop::collection::vec(op(4), 0..50),
    ) {
        let ops: Vec<Op> = ops.into_iter().map(|o| match o {
            Op::Put { row, text } => Op::Put { row: row % 4, text: text.chars().take(6).collect() },
            Op::Flags { row, wrap, cont } => Op::Flags { row: row % 4, wrap, cont },
            Op::Scroll(n) => Op::Scroll(1 + (n - 1) % 4),
            o => o,
        }).collect();
        let (a, _, sa) = run(4, 6, &ops, 1);
        let (b, _, sb) = run(4, 6, &ops, 7);
        let (c, _, sc) = run(4, 6, &ops, 64);
        prop_assert_eq!(&a, &b);
        prop_assert_eq!(&a, &c);
        let sizes = |s: &Screen| s.frozen().blocks().map(|x| x.line_count()).collect::<Vec<_>>();
        prop_assert_eq!(sizes(&sa), sizes(&sb));
        prop_assert_eq!(sizes(&sa), sizes(&sc));
    }
}
