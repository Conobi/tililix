//! Hostile inputs. Each test names the bound it pins.

use crate::engine::cursor;
use crate::engine::modes::{apply_op, Mode, NoHost};
use crate::engine::state::{Term, TermConfig, TitleStack};
use crate::engine::tabs::{cbt, ht};
use crate::parser::{CursorOp, MarginOp, ModeOp, ModeVerb};
use crate::storage::{ScreenSet, Size, TableBudgets};

fn big() -> Term {
    Term::new(&TermConfig::new(Size {
        rows: 300,
        cols: 400,
    }))
}

struct Never;
impl cursor::RowWraps for Never {
    fn wraps(&self, _row: u16) -> bool {
        true
    }
}

#[test]
fn bound_motion_counts_of_u16_max_land_on_the_edges() {
    let mut t = big();
    for op in [
        CursorOp::Up(u16::MAX),
        CursorOp::Down(u16::MAX),
        CursorOp::Forward(u16::MAX),
        CursorOp::Back(u16::MAX),
        CursorOp::Position {
            row: u16::MAX,
            col: u16::MAX,
        },
        CursorOp::Column(u16::MAX),
        CursorOp::Row(u16::MAX),
        CursorOp::ColumnRel(u16::MAX),
        CursorOp::RowRel(u16::MAX),
        CursorOp::NextLine(u16::MAX),
        CursorOp::PrevLine(u16::MAX),
    ] {
        cursor::apply_move(&mut t, &Never, op);
        let c = t.screen_state().cursor;
        assert!(c.row < 300 && c.col < 400, "{op:?}");
    }
}

#[test]
fn bound_reverse_wrap_flood_is_reduced_by_the_band_not_looped() {
    let mut t = big();
    t.modes.set(Mode::ReverseWrapExtended, true);
    cursor::set(&mut t, 100, 100);
    // 300 x 400 = 120,000 cells; the loop would be 65,535 steps, the reduction makes it one.
    cursor::apply_move(&mut t, &Never, CursorOp::Back(u16::MAX));
    let c = t.screen_state().cursor;
    // Linear index 100 * 400 + 100 = 40,100; 65,535 < 120,000 cells, so the result is
    // 40,100 + 120,000 - 65,535 = 94,565: row 236, column 165.
    assert_eq!((c.row, c.col), (236, 165));
}

#[test]
fn bound_tab_count_floods_cost_one_pass() {
    let mut t = Term::new(&TermConfig::new(Size {
        rows: 2,
        cols: u16::MAX,
    }));
    ht(&mut t, u16::MAX);
    assert_eq!(t.screen_state().cursor.col, u16::MAX - 1);
    cbt(&mut t, u16::MAX);
    assert_eq!(t.screen_state().cursor.col, 0);
}

#[test]
fn bound_title_stack_never_exceeds_its_depth() {
    let mut s = TitleStack::new(u8::MAX);
    for _ in 0..1000 {
        s.push("t");
    }
    assert!(s.depth() <= 10, "the configured depth is clamped to ten");
}

#[test]
fn bound_mode_lists_and_xtsave_spam_are_linear_and_stateless() {
    let mut t = big();
    let numbers: Vec<u16> = (0..=u16::MAX).step_by(7).collect();
    for verb in [
        ModeVerb::Set,
        ModeVerb::Save,
        ModeVerb::Restore,
        ModeVerb::Reset,
    ] {
        apply_op(
            &mut t,
            ModeOp {
                op: verb,
                ansi: false,
                modes: &numbers,
            },
            &mut NoHost,
        );
        apply_op(
            &mut t,
            ModeOp {
                op: verb,
                ansi: true,
                modes: &numbers,
            },
            &mut NoHost,
        );
    }
    let s = ScreenSet::new(
        Size {
            rows: 300,
            cols: 400,
        },
        TableBudgets::default(),
        1,
    )
    .expect("screens");
    assert!(t.invariants(&s).is_ok());
}

#[test]
fn bound_margin_nonsense_is_ignored_or_clamped() {
    let mut t = big();
    for (a, b) in [
        (Some(0), Some(0)),
        (Some(u16::MAX), Some(1)),
        (Some(300), Some(300)),
        (None, Some(u16::MAX)),
    ] {
        crate::engine::region::apply_margins(&mut t, MarginOp::TopBottom { top: a, bottom: b });
        assert!(t.region.top <= t.region.bottom && t.region.bottom < 300);
    }
}

#[test]
fn a_saved_cursor_outside_a_shrunken_grid_is_clamped_on_restore() {
    let mut t = big();
    cursor::set(&mut t, 250, 390);
    cursor::save(&mut t);
    t.size = Size { rows: 10, cols: 10 };
    t.region = crate::storage::Region::full(t.size);
    cursor::restore(&mut t);
    let c = t.screen_state().cursor;
    assert_eq!((c.row, c.col), (9, 9));
}
