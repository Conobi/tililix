//! Placing a logical line's cells into rows of a width, and installing rows into a grid.

use proptest::prelude::*;
use tililix_engine::storage::{place_cells, Cell, CellFlags, Content, Semantic, StyleId, Wide};

fn narrow(c: char) -> Cell {
    Cell::new(
        Content::scalar(c),
        StyleId::DEFAULT,
        CellFlags::new(Wide::Narrow, Semantic::None, false),
    )
}
fn wide(c: char) -> [Cell; 2] {
    [
        Cell::new(
            Content::scalar(c),
            StyleId::DEFAULT,
            CellFlags::new(Wide::Wide, Semantic::None, false),
        ),
        Cell::spacer_tail(StyleId::DEFAULT),
    ]
}
fn text(cells: &[Cell]) -> String {
    cells
        .iter()
        .filter(|c| c.wide() != Wide::SpacerTail && c.wide() != Wide::SpacerHead)
        .map(|c| c.scalar().unwrap_or(' '))
        .collect()
}

#[test]
fn a_line_that_fits_is_one_row_padded_with_empty_cells() {
    let rows = place_cells(&"abc".chars().map(narrow).collect::<Vec<_>>(), 6);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].cells.len(), 6);
    assert!(!rows[0].wrap && !rows[0].continuation);
    assert_eq!(rows[0].cells[5], Cell::EMPTY);
}

#[test]
fn a_long_line_wraps_and_marks_continuations() {
    let rows = place_cells(&"abcdefg".chars().map(narrow).collect::<Vec<_>>(), 3);
    let t: Vec<_> = rows
        .iter()
        .map(|r| text(&r.cells).trim_end().to_owned())
        .collect();
    assert_eq!(t, ["abc", "def", "g"]);
    assert_eq!(
        rows.iter()
            .map(|r| (r.wrap, r.continuation))
            .collect::<Vec<_>>(),
        [(true, false), (true, true), (false, true)]
    );
}

/// Catches: a wide cell split across rows without a spacer head, or the head left unmarked.
#[test]
fn a_wide_cell_that_does_not_fit_leaves_a_spacer_head() {
    let mut line: Vec<Cell> = "ab".chars().map(narrow).collect();
    line.extend(wide('\u{4e2d}'));
    let rows = place_cells(&line, 3);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].cells[2].wide(), Wide::SpacerHead);
    assert!(rows[0].wrap);
    assert_eq!(rows[1].cells[0].wide(), Wide::Wide);
    assert_eq!(rows[1].cells[1].wide(), Wide::SpacerTail);
}

/// Catches: a wide cell at width 1 being dropped or looping.
#[test]
fn a_wide_cell_at_width_one_is_narrowed() {
    let line: Vec<Cell> = wide('\u{4e2d}').into_iter().collect();
    let rows = place_cells(&line, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].cells[0].wide(), Wide::Narrow);
    assert_eq!(rows[0].cells[0].scalar(), Some('\u{4e2d}'));
}

#[test]
fn an_empty_line_is_one_blank_row() {
    let rows = place_cells(&[], 5);
    assert_eq!(
        (rows.len(), rows[0].cells.len(), rows[0].wrap),
        (1, 5, false)
    );
}

proptest! {
    #[test]
    fn placing_loses_no_cell_and_obeys_the_width(
        spec in proptest::collection::vec((any::<bool>(), 0u8..26), 0..200),
        width in 1u16..12,
    ) {
        let mut line = Vec::new();
        for (w, c) in &spec {
            let ch = char::from(b'a' + c);
            if *w { line.extend(wide(ch)) } else { line.push(narrow(ch)) }
        }
        let rows = place_cells(&line, width);
        for r in &rows {
            prop_assert_eq!(r.cells.len(), usize::from(width));
        }
        let joined: String = rows.iter().map(|r| text(&r.cells)).collect::<String>().replace(' ', "");
        let want: String = spec.iter().map(|(_, c)| char::from(b'a' + c)).collect();
        prop_assert_eq!(joined, want);
        let (wrap_rows, last) = (rows.iter().filter(|r| r.wrap).count(), rows.last().unwrap());
        prop_assert_eq!(wrap_rows, rows.len() - 1);
        prop_assert!(!last.wrap);
        prop_assert!(rows.iter().skip(1).all(|r| r.continuation) && !rows[0].continuation);
    }
}
