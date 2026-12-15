//! Erase, insert and delete of cells and rows.

use tililix_engine::storage::{
    Cell, CellAttrs, Color, Fill, FillKind, Grid, RowFlags, Semantic, Size, Style, StyleId,
    TableBudgets, Tables, Wide,
};

fn grid(rows: u16, cols: u16) -> Grid {
    Grid::new(Size { rows, cols }).expect("small grid")
}

fn tables() -> Tables {
    Tables::new(TableBudgets::default(), 7)
}

fn style(tables: &mut Tables, n: u8) -> StyleId {
    tables.intern_style(Style {
        bg: Color::Palette(n),
        ..Style::default()
    })
}

fn text(g: &Grid, row: u16) -> String {
    g.row_cells(row)
        .iter()
        .filter(|c| !matches!(c.wide(), Wide::SpacerTail | Wide::SpacerHead))
        .map(|c| c.scalar().unwrap_or(' '))
        .collect()
}

const D: StyleId = StyleId::DEFAULT;
const NONE: CellAttrs = CellAttrs::NONE;
const WIDE: char = '日';

fn filled(g: &mut Grid, row: u16, s: &str) {
    assert_eq!(
        usize::from(g.put_ascii(row, 0, s.as_bytes(), D, NONE)),
        s.len()
    );
}

#[test]
fn erase_cells_blanks_the_range_with_the_fill_style() {
    let mut g = grid(1, 8);
    let mut t = tables();
    filled(&mut g, 0, "abcdefgh");
    let s = style(&mut t, 5);
    g.erase_cells(0, 2..4, Fill::background(s));
    assert_eq!(text(&g, 0), "ab  efgh");
    let c = g.cell(0, 2);
    assert_eq!(
        (c.scalar(), c.style(), c.wide(), c.protected()),
        (None, s, Wide::Narrow, false)
    );
    assert!(g.row_flags(0).styled());
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn erase_cells_grows_the_range_to_whole_wide_pairs() {
    for range in [3..4_u16, 2..3, 1..3, 3..5] {
        let mut g = grid(1, 8);
        let t = tables();
        let _ = g.put(0, 2, WIDE, 2, D, NONE);
        g.erase_cells(0, range.clone(), Fill::BLANK);
        assert_eq!(g.cell(0, 2), Cell::EMPTY, "{range:?}");
        assert_eq!(g.cell(0, 3), Cell::EMPTY, "{range:?}");
        assert_eq!(g.validate(&t), Ok(()), "{range:?}");
    }
}

#[test]
fn selective_erase_keeps_protected_cells_and_pairs() {
    let mut g = grid(1, 8);
    let t = tables();
    let prot = CellAttrs {
        protected: true,
        semantic: Semantic::None,
    };
    let _ = g.put_ascii(0, 0, b"a", D, NONE);
    let _ = g.put_ascii(0, 1, b"bc", D, prot);
    let _ = g.put(0, 3, WIDE, 2, D, prot);
    let _ = g.put_ascii(0, 5, b"f", D, NONE);
    g.erase_cells(
        0,
        0..8,
        Fill {
            style: D,
            kind: FillKind::UnprotectedOnly,
        },
    );
    assert_eq!(text(&g, 0), " bc日  ".to_string() + " ");
    assert_eq!(
        (g.cell(0, 3).wide(), g.cell(0, 4).wide()),
        (Wide::Wide, Wide::SpacerTail)
    );
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn erase_through_the_last_column_clears_wrap_and_from_column_zero_clears_continuation() {
    let mut g = grid(1, 8);
    filled(&mut g, 0, "abcdefgh");
    g.set_row_flags(
        0,
        RowFlags::EMPTY.with_wrap(true).with_wrap_continuation(true),
    );
    let epoch = g.live_epoch();
    g.erase_cells(0, 2..5, Fill::BLANK);
    assert!(
        g.row_flags(0).wrap() && g.row_flags(0).wrap_continuation(),
        "a middle erase keeps both"
    );
    g.erase_cells(0, 0..2, Fill::BLANK);
    assert!(g.row_flags(0).wrap() && !g.row_flags(0).wrap_continuation());
    g.erase_cells(0, 5..99, Fill::BLANK);
    assert!(!g.row_flags(0).wrap());
    assert_eq!(
        g.live_epoch(),
        epoch + 2,
        "each flag change is a line-numbering event"
    );
}

#[test]
fn erase_inside_a_simple_row_clears_the_flag() {
    let mut g = grid(2, 8);
    let t = tables();
    filled(&mut g, 0, "abcdefgh");
    assert!(g.row_flags(0).simple());
    g.erase_cells(0, 3..4, Fill::BLANK);
    assert!(
        !g.row_flags(0).simple(),
        "even an erase to the default style"
    );
    assert_eq!(g.validate(&t), Ok(()));
    filled(&mut g, 1, "abc");
    g.erase_cells(1, 5..8, Fill::BLANK);
    assert!(!g.row_flags(1).simple(), "even beyond the written text");
}

#[test]
fn erase_rows_with_the_default_fill_makes_a_blank_simple_row_and_keeps_the_uid() {
    let mut g = grid(2, 6);
    let mut t = tables();
    let s = style(&mut t, 2);
    let uid = g.live_row(0).unwrap().uid;
    let _ = g.put_ascii(0, 0, b"ab", s, NONE);
    let _ = g.put(0, 2, WIDE, 2, D, NONE);
    g.set_row_flags(0, RowFlags::EMPTY.with_wrap(true).with_no_reflow(true));
    let epoch = g.live_epoch();
    g.erase_rows(0..1, Fill::BLANK);
    let row = g.live_row(0).unwrap();
    assert!(row.cells.iter().all(|c| *c == Cell::EMPTY));
    assert!(
        row.flags.simple()
            && !row.flags.wrap()
            && !row.flags.no_reflow()
            && !row.flags.styled()
            && !row.flags.grapheme(),
        "wrap, no-reflow and the hints are gone"
    );
    assert_eq!((row.uid, g.row_extent(0), g.row_text_style(0)), (uid, 0, D));
    assert_eq!(g.live_epoch(), epoch + 1, "the wrap flag went");
    assert_eq!(g.validate(&t), Ok(()));
    let _ = g.put_ascii(0, 0, b"zz", D, NONE);
    assert!(
        g.row_flags(0).simple(),
        "the next ASCII write keeps the blank SIMPLE row simple"
    );
}

#[test]
fn erase_rows_with_a_background_fill_is_a_styled_row_that_is_not_simple() {
    let mut g = grid(2, 6);
    let mut t = tables();
    let s = style(&mut t, 3);
    g.erase_rows(0..2, Fill::background(s));
    for r in 0..2 {
        assert!(g
            .row_cells(r)
            .iter()
            .all(|c| c.scalar().is_none() && c.style() == s));
        assert!(!g.row_flags(r).simple() && g.row_flags(r).styled());
        assert_eq!(g.row_extent(r), 6);
    }
    assert_eq!(g.stats().cells_copied, 12);
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_cleared_simple_flag_comes_back_only_through_erase_rows() {
    let mut g = grid(1, 6);
    let _ = g.put(0, 0, WIDE, 2, D, NONE);
    assert!(!g.row_flags(0).simple());
    let _ = g.put_ascii(0, 3, b"ab", D, NONE);
    assert!(
        !g.row_flags(0).simple(),
        "put_ascii only keeps the flag, it never sets it"
    );
    g.erase_cells(0, 0..6, Fill::BLANK);
    assert!(!g.row_flags(0).simple());
    g.erase_rows(0..1, Fill::BLANK);
    assert!(g.row_flags(0).simple());
}

#[test]
fn selective_erase_rows_acts_like_erase_cells_on_each_row() {
    let mut g = grid(2, 6);
    let t = tables();
    let prot = CellAttrs {
        protected: true,
        semantic: Semantic::None,
    };
    let _ = g.put_ascii(0, 0, b"ab", D, prot);
    let _ = g.put_ascii(0, 2, b"cd", D, NONE);
    g.set_row_flags(0, RowFlags::EMPTY.with_no_reflow(true).with_wrap(true));
    g.erase_rows(
        0..2,
        Fill {
            style: D,
            kind: FillKind::UnprotectedOnly,
        },
    );
    assert_eq!(text(&g, 0), "ab    ");
    assert!(
        g.row_flags(0).no_reflow() && !g.row_flags(0).wrap(),
        "only the wrap flags go"
    );
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
#[allow(clippy::reversed_empty_ranges)] // the hostile ranges are the point of the test
fn erase_arguments_outside_the_grid_are_ignored_and_stamp_nothing() {
    let mut g = grid(2, 4);
    g.erase_cells(9, 0..3, Fill::BLANK);
    g.erase_cells(0, 3..1, Fill::BLANK);
    g.erase_cells(0, 100..200, Fill::BLANK);
    g.erase_rows(5..9, Fill::BLANK);
    g.erase_rows(1..0, Fill::BLANK);
    assert_eq!(g.stats().rows_stamped, 0);
}

#[test]
fn insert_cells_shifts_right_and_drops_what_falls_off_the_margin() {
    let mut g = grid(1, 8);
    let t = tables();
    filled(&mut g, 0, "abcdefgh");
    g.insert_cells(0, 2, 2, 5, Fill::BLANK);
    assert_eq!(text(&g, 0), "ab  cdgh");
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn delete_cells_shifts_left_and_blanks_the_right_end_of_the_band() {
    let mut g = grid(1, 8);
    let t = tables();
    filled(&mut g, 0, "abcdefgh");
    g.delete_cells(0, 2, 2, 5, Fill::BLANK);
    assert_eq!(text(&g, 0), "abef  gh");
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn inserted_and_deleted_blanks_carry_the_fill_style() {
    let mut g = grid(1, 6);
    let mut t = tables();
    let s = style(&mut t, 4);
    filled(&mut g, 0, "abcdef");
    g.insert_cells(0, 1, 1, 5, Fill::background(s));
    assert_eq!(g.cell(0, 1).style(), s);
    g.delete_cells(0, 0, 1, 5, Fill::background(s));
    assert_eq!(g.cell(0, 5).style(), s);
    assert!(g.row_flags(0).styled());
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_pair_cut_by_the_margin_is_blanked() {
    let t = tables();
    // wide pair at 4..5, right margin 4: the pair straddles the margin
    let mut g = grid(1, 8);
    let _ = g.put_ascii(0, 0, b"a", D, NONE);
    let _ = g.put(0, 4, WIDE, 2, D, NONE);
    g.insert_cells(0, 0, 1, 4, Fill::BLANK);
    assert_eq!((g.cell(0, 4), g.cell(0, 5)), (Cell::EMPTY, Cell::EMPTY));
    assert_eq!(g.validate(&t), Ok(()));

    let mut g = grid(1, 8);
    let _ = g.put_ascii(0, 0, b"a", D, NONE);
    let _ = g.put(0, 4, WIDE, 2, D, NONE);
    g.delete_cells(0, 0, 1, 4, Fill::BLANK);
    assert_eq!(
        (g.cell(0, 3), g.cell(0, 4), g.cell(0, 5)),
        (Cell::EMPTY, Cell::EMPTY, Cell::EMPTY)
    );
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_pair_pushed_against_the_margin_loses_its_tail_and_is_blanked() {
    let mut g = grid(1, 8);
    let t = tables();
    let _ = g.put(0, 2, WIDE, 2, D, NONE);
    g.insert_cells(0, 0, 2, 3, Fill::BLANK);
    assert_eq!(g.validate(&t), Ok(()));
    assert!(
        g.row_cells(0).iter().all(|c| c.wide() == Wide::Narrow),
        "{:?}",
        g.row_cells(0)
    );
}

#[test]
fn a_cut_at_the_insert_column_blanks_both_halves() {
    let mut g = grid(1, 8);
    let t = tables();
    let _ = g.put(0, 2, WIDE, 2, D, NONE);
    g.insert_cells(0, 3, 1, 7, Fill::BLANK);
    assert_eq!((g.cell(0, 2), g.cell(0, 3)), (Cell::EMPTY, Cell::EMPTY));
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn delete_that_leaves_a_surviving_tail_blanks_it() {
    let mut g = grid(1, 8);
    let t = tables();
    let _ = g.put(0, 3, WIDE, 2, D, NONE);
    g.delete_cells(0, 2, 2, 7, Fill::BLANK);
    assert_eq!(g.validate(&t), Ok(()));
    assert!(g.row_cells(0).iter().all(|c| c.wide() == Wide::Narrow));
}

#[test]
fn insert_and_delete_clear_simple_set_the_extent_and_count_moves() {
    let mut g = grid(2, 8);
    filled(&mut g, 0, "abc");
    filled(&mut g, 1, "abc");
    g.insert_cells(0, 0, 1, 7, Fill::BLANK);
    g.delete_cells(1, 0, 1, 7, Fill::BLANK);
    for r in 0..2 {
        assert!(!g.row_flags(r).simple());
        assert_eq!(g.row_extent(r), 8);
    }
    assert_eq!(g.stats().cells_moved, 14, "7 cells of each band");
}

#[test]
fn a_spacer_head_never_travels_inside_a_row() {
    let mut g = grid(1, 6);
    let t = tables();
    filled(&mut g, 0, "abcde");
    g.set_spacer_head(0);
    g.delete_cells(0, 0, 2, 5, Fill::BLANK);
    assert!(g.row_cells(0).iter().all(|c| c.wide() != Wide::SpacerHead));
    assert!(
        g.row_flags(0).wrap(),
        "the wrap flag is the row's, not the cell's"
    );
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn insert_and_delete_ignore_bad_arguments_and_clamp_the_rest() {
    let mut g = grid(1, 6);
    let t = tables();
    filled(&mut g, 0, "abcdef");
    g.insert_cells(0, 9, 1, 5, Fill::BLANK);
    g.insert_cells(0, 3, 1, 2, Fill::BLANK);
    g.insert_cells(0, 0, 0, 5, Fill::BLANK);
    g.delete_cells(7, 0, 1, 5, Fill::BLANK);
    assert_eq!(text(&g, 0), "abcdef");
    assert_eq!(
        g.stats().rows_stamped,
        1,
        "only the fill write stamped: the ignored calls did not"
    );
    g.insert_cells(0, 2, u16::MAX, 999, Fill::BLANK);
    assert_eq!(text(&g, 0), "ab    ");
    g.delete_cells(0, 0, u16::MAX, 999, Fill::BLANK);
    assert_eq!(text(&g, 0), "      ");
    assert_eq!(g.validate(&t), Ok(()));
}
