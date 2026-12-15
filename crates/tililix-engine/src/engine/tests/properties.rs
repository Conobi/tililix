//! Sequence properties the Kani harnesses cannot cover (they are listed with the proofs).

// proptest's `prop_oneof!` expands to `std::sync::Arc`, which `crate::sync` forbids elsewhere.
#![allow(clippy::disallowed_types)]

use super::drive::{apply, Step};
use super::model::Model;
use crate::engine::cursor::{self, RowWraps};
use crate::engine::modes::Mode;
use crate::engine::state::{Term, TermConfig};
use crate::parser::*;
use crate::storage::{ScreenSet, Size, TableBudgets};
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum Gen {
    Cursor(CursorOp),
    Tab(TabMove),
    TabStop(TabStopOp),
    Margins(MarginOp),
    Mode(ModeVerb, bool, u16),
    Save,
    Restore,
    Soft,
    Align,
    Print(u16),
}

fn count() -> impl Strategy<Value = u16> {
    prop_oneof![1u16..4, 1u16..40, Just(u16::MAX)]
}

fn any_gen() -> impl Strategy<Value = Gen> {
    let nums = proptest::sample::select(
        crate::engine::modes::Mode::ALL
            .iter()
            .map(|m| (m.ansi(), m.number()))
            .collect::<Vec<_>>(),
    );
    prop_oneof![
        count().prop_map(|n| Gen::Cursor(CursorOp::Up(n))),
        count().prop_map(|n| Gen::Cursor(CursorOp::Down(n))),
        count().prop_map(|n| Gen::Cursor(CursorOp::Forward(n))),
        count().prop_map(|n| Gen::Cursor(CursorOp::Back(n))),
        (0u16..40, 0u16..40).prop_map(|(row, col)| Gen::Cursor(CursorOp::Position { row, col })),
        Just(Gen::Cursor(CursorOp::Index)),
        Just(Gen::Cursor(CursorOp::ReverseIndex)),
        Just(Gen::Cursor(CursorOp::NextLineEsc)),
        Just(Gen::Cursor(CursorOp::BackIndex)),
        Just(Gen::Cursor(CursorOp::ForwardIndex)),
        count().prop_map(|n| Gen::Tab(TabMove::Forward(n))),
        count().prop_map(|n| Gen::Tab(TabMove::Back(n))),
        prop_oneof![
            Just(TabStopOp::SetHere),
            Just(TabStopOp::ClearHere),
            Just(TabStopOp::ClearAll),
            Just(TabStopOp::ResetDefault)
        ]
        .prop_map(Gen::TabStop),
        (
            proptest::option::of(0u16..30),
            proptest::option::of(0u16..30)
        )
            .prop_map(|(top, bottom)| Gen::Margins(MarginOp::TopBottom { top, bottom })),
        (
            proptest::option::of(0u16..50),
            proptest::option::of(0u16..50)
        )
            .prop_map(|(left, right)| Gen::Margins(MarginOp::LeftRight { left, right })),
        Just(Gen::Margins(MarginOp::LeftRightOrSaveCursor)),
        (
            prop_oneof![
                Just(ModeVerb::Set),
                Just(ModeVerb::Reset),
                Just(ModeVerb::Save),
                Just(ModeVerb::Restore)
            ],
            nums
        )
            .prop_map(|(v, (ansi, n))| Gen::Mode(v, ansi, n)),
        Just(Gen::Save),
        Just(Gen::Restore),
        Just(Gen::Soft),
        Just(Gen::Align),
        (1u16..30).prop_map(Gen::Print),
    ]
}

struct Stub;
impl RowWraps for Stub {
    fn wraps(&self, _row: u16) -> bool {
        true
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    /// Mutation caught: any handler that leaves a cursor outside the grid, pending wrap off the
    /// limit, or margins that disagree with mode 69.
    ///
    /// Axes. Varied: the action (all 21 generator arms, every one of the 43 mode numbers on both
    /// sides with every verb), counts (small, medium, `u16::MAX`), positions and margin requests
    /// (0..40 against an 8 x 20 grid, so most are out of range), sequence length 0..60, and the
    /// cursor and margins the earlier steps left. Fixed, with reasons: the 8 x 20 primary screen (small,
    /// so margins, edges and pending wrap are hit every few steps; the integer ranges beyond it are
    /// the Kani coordinate proofs); the driver never switches screens (follow-ups go to `NoHost`; the alternate
    /// screen's state is covered by the save and reset tests); `Print` moves the cursor without writing cells
    /// (cell writes belong to the printer, DECALN is the only grid writer here); the pen and charsets are left
    /// at their defaults except through DECSC/DECRC; no resize (the facade).
    #[test]
    fn invariants_hold_after_any_actions(seq in proptest::collection::vec(any_gen(), 0..60)) {
        let size = Size { rows: 8, cols: 20 };
        let mut term = Term::new(&TermConfig::new(size));
        let mut screens = ScreenSet::new(size, TableBudgets::default(), 7).expect("screens");
        for g in &seq {
            let list = [match g { Gen::Mode(_, _, n) => *n, _ => 0 }];
            let step = match g.clone() {
                Gen::Cursor(c) => Step::Act(Action::Cursor(c)),
                Gen::Tab(t) => Step::Act(Action::Tab(t)),
                Gen::TabStop(t) => Step::Act(Action::TabStop(t)),
                Gen::Margins(m) => Step::Act(Action::Margins(m)),
                Gen::Mode(v, ansi, _) => Step::Act(Action::Mode(ModeOp { op: v, ansi, modes: &list })),
                Gen::Save => Step::Act(Action::SaveCursor),
                Gen::Restore => Step::Act(Action::RestoreCursor),
                Gen::Soft => Step::Act(Action::Reset(ResetKind::Soft)),
                Gen::Align => Step::Act(Action::ScreenAlignment),
                Gen::Print(n) => Step::Print(n),
            };
            apply(&mut term, &mut screens, step);
            prop_assert_eq!(term.invariants(&screens), Ok(()), "after {:?}", g);
        }
    }

    /// Mutation caught: a cursor kernel that disagrees with the independent model.
    ///
    /// Axes. Varied: margins (top, span, left, width), left/right margins on or off, origin mode, the
    /// start position (also outside the region), and 0..30 motions of every kind the model knows with
    /// counts including `u16::MAX`. Fixed, with reasons: a 12 x 24 grid (the model is integer
    /// arithmetic, nothing depends on the size); reverse-wrap modes off (the model has no wrap rule;
    /// the cursor unit tests and the flood tests cover them); pending wrap not modelled (the first
    /// property covers it); the kernels run on the same integers in the model and in the engine,
    /// but the model is written separately from the libghostty rules, so a transcription error in
    /// one shows.
    #[test]
    fn cursor_motion_matches_the_reference_model(
        top in 0i32..6, span in 0i32..6, left in 0i32..10, width in 0i32..10,
        origin in any::<bool>(), lr in any::<bool>(),
        start in (0u16..12, 0u16..24),
        ops in proptest::collection::vec(prop_oneof![
            count().prop_map(CursorOp::Up), count().prop_map(CursorOp::Down),
            count().prop_map(CursorOp::Forward), count().prop_map(CursorOp::Back),
            count().prop_map(CursorOp::NextLine), count().prop_map(CursorOp::PrevLine),
            (0u16..40, 0u16..40).prop_map(|(row, col)| CursorOp::Position { row, col }),
            (0u16..40).prop_map(CursorOp::Column), (0u16..40).prop_map(CursorOp::Row)], 0..30),
    ) {
        let (rows, cols) = (12i32, 24i32);
        let bottom = (top + span).min(rows - 1);
        let right = (left + width).min(cols - 1);
        let mut term = Term::new(&TermConfig::new(Size { rows: 12, cols: 24 }));
        term.region.top = u16::try_from(top).unwrap();
        term.region.bottom = u16::try_from(bottom).unwrap();
        if lr {
            term.modes.set(Mode::LeftRightMargins, true);
            term.region.left = u16::try_from(left).unwrap();
            term.region.right = u16::try_from(right).unwrap();
        }
        term.modes.set(Mode::Origin, origin);
        let (left, right) = if lr { (left, right) } else { (0, cols - 1) };
        cursor::set(&mut term, start.0, start.1);
        let mut m = Model { rows, cols, top, bottom, left, right, origin,
            row: i32::from(start.0.min(11)), col: i32::from(start.1.min(23)) };
        for op in ops {
            cursor::apply_move(&mut term, &Stub, op);
            m.apply(op);
            let c = term.screen_state().cursor;
            prop_assert_eq!((i32::from(c.row), i32::from(c.col)), (m.row, m.col), "{:?}", op);
        }
    }
}
