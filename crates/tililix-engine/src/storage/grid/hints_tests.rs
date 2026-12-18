//! Checks of the per-row text style, which only the grid reads (the integration tests cannot).

use super::*;
use crate::storage::budget::TableBudgets;
use crate::storage::cell::Wide;
use crate::storage::style::{Color, Style, StyleId};
use crate::storage::tables::Tables;

fn grid(rows: u16, cols: u16) -> Grid {
    Grid::new(Size { rows, cols }).expect("size")
}

fn style(t: &mut Tables, n: u8) -> StyleId {
    t.intern_style(Style {
        fg: Color::Palette(n),
        ..Style::default()
    })
}

#[test]
fn a_new_grid_has_the_default_text_style_everywhere() {
    let g = grid(4, 6);
    assert!((0..4).all(|r| g.hint_text_style(r) == StyleId::DEFAULT));
}

#[test]
fn erasing_whole_rows_resets_the_text_style() {
    let mut t = Tables::new(TableBudgets::default(), 1);
    let s = style(&mut t, 2);
    let mut g = grid(2, 4);
    let _ = g.put_ascii(0, 0, b"ab", s, CellAttrs::NONE);
    assert_eq!(g.hint_text_style(0), s);
    g.erase_rows(0..1, Fill::BLANK);
    assert_eq!(
        (g.row_extent(0), g.hint_text_style(0)),
        (0, StyleId::DEFAULT)
    );
}

#[test]
fn a_styled_wide_row_keeps_plain_text_and_exposes_its_one_style() {
    let mut t = Tables::new(TableBudgets::default(), 1);
    let s = style(&mut t, 1);
    let mut g = grid(1, 6);
    let _ = g.put(0, 0, '世', 2, s, CellAttrs::NONE);
    let _ = g.put(0, 2, 'x', 1, s, CellAttrs::NONE);
    assert_eq!(g.cell(0, 0).wide(), Wide::Wide);
    assert!(g.raw_row_flags(0).plain_text() && !g.raw_row_flags(0).simple());
    assert_eq!(g.hint_text_style(0), s);
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn plain_ascii_adopts_the_style_of_a_blank_row() {
    let mut t = Tables::new(TableBudgets::default(), 1);
    let s = style(&mut t, 2);
    let mut g = grid(2, 8);
    assert_eq!(g.put_ascii(0, 0, b"abc", s, CellAttrs::NONE), 3);
    assert!(g.raw_row_flags(0).simple());
    assert_eq!(g.hint_text_style(0), s);
}

#[test]
fn a_row_view_hides_every_engine_owned_bit() {
    let mut t = Tables::new(TableBudgets::default(), 1);
    let s = style(&mut t, 4);
    let mut g = grid(4, 6);
    let _ = g.put_ascii(0, 0, b"abc", StyleId::DEFAULT, CellAttrs::NONE);
    let _ = g.put_ascii(1, 0, b"red", s, CellAttrs::NONE);
    let _ = g.put(2, 0, '世', 2, StyleId::DEFAULT, CellAttrs::NONE);
    g.set_spacer_head(3);
    for r in 0..4 {
        let row = g.row_at(r).expect("a row");
        assert_ne!(row.flags().bits() & 0x1D0C, 0, "row {r} carries a hint");
        assert_eq!(row.view().flags.bits() & 0x1D0C, 0, "row {r}");
    }
    assert!(
        g.row_at(3).expect("a row").view().flags.wrap(),
        "host bits stay"
    );
}
