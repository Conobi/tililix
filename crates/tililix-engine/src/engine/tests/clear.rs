//! ED 22. Key mutations: pushing trailing blank rows; leaving the cursor on the old row;
//! treating a styled blank row as empty.

#[path = "../../../tests/support/clear_cases.rs"]
mod cases;

use crate::engine::clear::{scroll_clear, ScrollClear};
use crate::engine::state::{Term, TermConfig};
use crate::storage::{
    Cell, CellAttrs, Color, Fill, ScreenKey, ScreenSet, Size, Style, StyleId, TableBudgets,
};
use cases::{CASES, COLS, ROWS};

/// `scroll_clear` on the active (primary) screen, the way the facade calls it.
fn clear(term: &mut Term, screens: &mut ScreenSet) -> ScrollClear {
    let (screen, tables) = screens.split_active();
    scroll_clear(term, screen, &*tables)
}

fn build(case: &cases::ClearCase) -> (Term, ScreenSet) {
    let size = Size {
        rows: ROWS,
        cols: COLS,
    };
    let mut screens = ScreenSet::new(size, TableBudgets::default(), 1).expect("screens");
    let mut term = Term::new(&TermConfig::new(size));
    for (row, text) in case.lines {
        screens.get_mut(ScreenKey::Primary).grid_mut().put_ascii(
            *row,
            0,
            text.as_bytes(),
            StyleId::DEFAULT,
            CellAttrs::default(),
        );
    }
    if let Some(row) = case.styled_blank_row {
        let bg = Style {
            bg: Color::Palette(4),
            ..Style::default()
        };
        let id = screens.tables_mut().intern_style(bg);
        screens.get_mut(ScreenKey::Primary).grid_mut().erase_cells(
            row,
            0..COLS,
            Fill::background(id),
        );
    }
    term.primary.cursor.row = case.cursor.0;
    term.primary.cursor.col = case.cursor.1;
    (term, screens)
}

#[test]
fn every_case_pushes_the_expected_rows_and_moves_the_cursor_with_the_content() {
    for case in CASES {
        let (mut term, mut screens) = build(case);
        let report = clear(&mut term, &mut screens);
        assert_eq!(
            usize::from(report.pushed),
            case.history.len(),
            "{}",
            case.name
        );
        assert_eq!(
            report.into_history, report.pushed,
            "{}: every pushed row reached the history (the primary keeps history)",
            case.name
        );
        let grid = screens.get(ScreenKey::Primary).grid();
        assert!(
            (0..ROWS).all(|row| grid.row_cells(row).iter().all(|c| *c == Cell::EMPTY)),
            "{}: the screen is blank afterwards",
            case.name
        );
        let c = term.primary.cursor;
        assert_eq!((c.row, c.col), case.cursor_after, "{}", case.name);
        assert!(!c.pending_wrap, "{}", case.name);
        assert_eq!(term.invariants(&screens), Ok(()), "{}", case.name);
    }
}

#[test]
fn clearing_twice_pushes_nothing_the_second_time() {
    let (mut term, mut screens) = build(&CASES[0]);
    clear(&mut term, &mut screens);
    let again = clear(&mut term, &mut screens);
    assert_eq!(again.pushed, 0);
}

#[test]
fn pending_wrap_is_cleared_even_when_nothing_is_pushed() {
    let (mut term, mut screens) = build(&CASES[2]);
    term.primary.cursor.col = 9;
    term.primary.cursor.pending_wrap = true;
    clear(&mut term, &mut screens);
    assert!(!term.primary.cursor.pending_wrap);
}

#[test]
fn the_alternate_screen_discards_instead_of_pushing() {
    let (mut term, mut screens) = build(&CASES[0]);
    screens.get_mut(ScreenKey::Alternate).grid_mut().put_ascii(
        0,
        0,
        b"a",
        StyleId::DEFAULT,
        CellAttrs::default(),
    );
    term.active = ScreenKey::Alternate;
    screens.switch_to(ScreenKey::Alternate);
    let report = clear(&mut term, &mut screens);
    assert_eq!(
        report.into_history, 0,
        "mutation: the alternate screen keeps history"
    );
    assert!(screens
        .get(ScreenKey::Alternate)
        .grid()
        .row_cells(0)
        .iter()
        .all(|c| *c == Cell::EMPTY));
}

#[test]
fn a_blank_that_only_carries_pen_attributes_is_not_content() {
    // A wide scalar on a one-column screen leaves such a blank; a background is what makes one count.
    let mut rig = crate::engine::rig::Rig::new(2, 1);
    rig.feed("\x1b]133;A\x07\x1b[7m\u{1F600}\u{1F1EB}\x1b[2J".as_bytes());
    assert_eq!(rig.cursor().0, 1);
}
