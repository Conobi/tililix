//! The ASCII run writer against a loop of single scalars, over the whole screen. Key mutations: `previous_char`
//! not set by a run; the cursor or pending wrap one cell off at a row end; IRM or a charset ignored by a run.

// proptest's `prop_oneof!` expands to `std::sync::Arc`, which `crate::sync` forbids elsewhere.
#![allow(
    clippy::disallowed_types,
    reason = "proptest's prop_oneof! builds a TupleUnion"
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "test code: indices and counts come from the generated input and are bounded by it"
)]

use super::Fx;
use crate::engine::modes::Mode;
use crate::engine::print::{print_one, print_text};
use crate::parser::{CharsetId, CharsetOp, GSlot};
use crate::storage::{Color, ScreenKey};
use proptest::prelude::*;

/// Everything observable about a screen after printing.
fn snapshot(fx: &Fx, rows: u16, cols: u16) -> Vec<String> {
    let grid = fx.screens.get(ScreenKey::Primary).grid();
    let mut out = vec![format!(
        "cursor {:?} previous {:?}",
        fx.cursor(),
        fx.term.previous_char
    )];
    for r in 0..rows {
        out.push(format!(
            "{:?} wrap {} cont {}",
            fx.text(r),
            fx.wrapped(r),
            fx.continuation(r)
        ));
        for c in 0..cols {
            let cell = grid.cell(r, c);
            out.push(format!(
                "{r},{c} {:?} {:?} {:?}",
                cell.wide(),
                fx.bg(r, c),
                cell.content()
            ));
        }
    }
    out
}

#[derive(Clone, Debug)]
struct Setup {
    rows: u16,
    cols: u16,
    wrap: bool,
    irm: bool,
    charset: u8,
    bg: u8,
    margins: Option<(u16, u16, u16, u16)>,
    at: (u16, u16),
    pending: bool,
    before: String,
    runs: Vec<String>,
}

fn ascii(max: usize) -> impl Strategy<Value = String> {
    proptest::collection::vec(0x20u8..0x7F, 0..max)
        .prop_map(|b| b.into_iter().map(char::from).collect())
}

fn setup() -> impl Strategy<Value = Setup> {
    (
        (
            2u16..7,
            2u16..12,
            any::<bool>(),
            any::<bool>(),
            0u8..3,
            0u8..4,
        ),
        proptest::option::of((0u16..7, 0u16..7, 0u16..12, 0u16..12)),
        (0u16..7, 0u16..12, any::<bool>()),
        ascii(30),
        proptest::collection::vec(ascii(60), 1..4),
    )
        .prop_map(
            |((rows, cols, wrap, irm, charset, bg), margins, (r, c, pending), before, runs)| {
                Setup {
                    rows,
                    cols,
                    wrap,
                    irm,
                    charset,
                    bg,
                    margins,
                    at: (r, c),
                    pending,
                    before,
                    runs,
                }
            },
        )
}

fn build(s: &Setup) -> Fx {
    let mut fx = Fx::new(s.rows, s.cols);
    fx.term.modes.set(Mode::Wraparound, s.wrap);
    fx.term.modes.set(Mode::LeftRightMargins, true);
    if let Some((a, b, c, d)) = s.margins {
        let (top, bottom) = (a.min(b).min(s.rows - 1), a.max(b).min(s.rows - 1));
        let (left, right) = (c.min(d).min(s.cols - 1), c.max(d).min(s.cols - 1));
        if top < bottom && left < right {
            fx.margins(top, bottom, left, right);
        }
    }
    if s.charset > 0 {
        let slot = if s.charset == 1 { GSlot::G0 } else { GSlot::G1 };
        let st = fx.term.screen_state_mut();
        st.charsets.apply(CharsetOp::Designate {
            slot,
            set: CharsetId::DecSpecial,
        });
        if s.charset == 2 {
            st.charsets.apply(CharsetOp::Lock { gl: true, slot });
        }
    }
    if s.bg != 0 {
        let bg = Color::Palette(s.bg);
        fx.term.screen_state_mut().pen.style.set(|st| st.bg = bg);
    }
    fx.term.modes.set(Mode::Insert, s.irm);
    // A pending wrap only exists at the last usable column.
    let col = if s.pending {
        fx.term.region.right
    } else {
        s.at.1.min(s.cols - 1)
    };
    fx.at(s.at.0.min(s.rows - 1), col);
    fx.term.screen_state_mut().cursor.pending_wrap = s.pending;
    fx
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_run_prints_exactly_what_a_scalar_loop_prints(s in setup()) {
        let mut fast = build(&s);
        let mut slow = build(&s);
        for c in s.before.chars() {
            fast.run(|cx| print_one(cx, c));
            slow.run(|cx| print_one(cx, c));
        }
        for run in &s.runs {
            fast.run(|cx| print_text(cx, run));
            for c in run.chars() {
                slow.run(|cx| print_one(cx, c));
            }
            prop_assert_eq!(
                snapshot(&fast, s.rows, s.cols),
                snapshot(&slow, s.rows, s.cols),
                "after {:?} in {:?}", run, s
            );
        }
        fast.ok();
    }
}
