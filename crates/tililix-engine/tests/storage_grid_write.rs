//! The cell writers: ASCII runs, wide cells, clusters, spacers, and the simple-row flag.

use tililix_engine::storage::{
    Cell, CellAttrs, ClusterBudget, Color, ExtendResult, Grid, PutOutcome, RowFlags, Semantic,
    Size, Style, StyleId, TableBudgets, Tables, Wide,
};

fn grid(rows: u16, cols: u16) -> Grid {
    Grid::new(Size { rows, cols }).expect("small grid")
}

fn tables() -> Tables {
    Tables::new(TableBudgets::default(), 7)
}

fn style(tables: &mut Tables, n: u8) -> StyleId {
    tables.intern_style(Style {
        fg: Color::Palette(n),
        ..Style::default()
    })
}

fn text(g: &Grid, tables: &Tables, row: u16) -> String {
    g.row_cells(row)
        .iter()
        .filter(|c| !matches!(c.wide(), Wide::SpacerTail | Wide::SpacerHead))
        .map(|c| match (c.scalar(), c.cluster_index()) {
            (Some(ch), _) => ch.to_string(),
            (None, Some(_)) => Grid::cluster(tables, c).to_string(),
            _ => " ".to_string(),
        })
        .collect()
}

const NONE: CellAttrs = CellAttrs::NONE;

#[test]
fn put_ascii_writes_a_run_and_stops_at_the_first_foreign_byte() {
    let mut g = grid(2, 10);
    let t = tables();
    assert_eq!(g.put_ascii(0, 2, b"abc\x7fdef", StyleId::DEFAULT, NONE), 3);
    assert_eq!(text(&g, &t, 0), "  abc     ");
    assert_eq!(g.cell(0, 2).scalar(), Some('a'));
    assert_eq!(g.row_extent(0), 5);
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn put_ascii_clips_at_the_row_end_and_ignores_everything_outside() {
    let mut g = grid(2, 10);
    assert_eq!(g.put_ascii(0, 8, b"xyz", StyleId::DEFAULT, NONE), 2);
    assert_eq!(g.put_ascii(0, 10, b"x", StyleId::DEFAULT, NONE), 0);
    assert_eq!(g.put_ascii(0, u16::MAX, b"x", StyleId::DEFAULT, NONE), 0);
    assert_eq!(g.put_ascii(5, 0, b"x", StyleId::DEFAULT, NONE), 0);
    assert_eq!(g.put_ascii(0, 0, b"", StyleId::DEFAULT, NONE), 0);
    assert_eq!(g.put_ascii(0, 0, b"\x1b[0m", StyleId::DEFAULT, NONE), 0);
    assert_eq!(g.put_ascii(0, 0, b"\xc3\xa9", StyleId::DEFAULT, NONE), 0);
}

#[test]
fn put_ascii_stores_style_and_attributes_in_every_cell() {
    let mut g = grid(1, 6);
    let mut t = tables();
    let s = style(&mut t, 3);
    let attrs = CellAttrs {
        protected: true,
        semantic: Semantic::Prompt,
    };
    assert_eq!(g.put_ascii(0, 1, b"abc", s, attrs), 3);
    for col in 1..4 {
        let c = g.cell(0, col);
        assert_eq!(
            (c.style(), c.protected(), c.semantic(), c.wide()),
            (s, true, Semantic::Prompt, Wide::Narrow)
        );
    }
    assert_eq!(g.cell(0, 0), Cell::EMPTY);
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn ignored_writes_do_not_stamp() {
    let mut g = grid(2, 4);
    let _ = g.put_ascii(0, 9, b"x", StyleId::DEFAULT, NONE);
    let _ = g.put_ascii(7, 0, b"x", StyleId::DEFAULT, NONE);
    let _ = g.put_ascii(0, 0, b"\n", StyleId::DEFAULT, NONE);
    assert_eq!(g.stats().rows_stamped, 0);
    let _ = g.put_ascii(1, 0, b"x", StyleId::DEFAULT, NONE);
    assert_eq!(g.stats().rows_stamped, 1);
}

#[test]
fn plain_ascii_keeps_a_blank_row_simple_and_adopts_the_style() {
    let mut g = grid(2, 8);
    let mut t = tables();
    assert!(g.row_flags(0).simple());
    let s = style(&mut t, 2);
    assert_eq!(g.put_ascii(0, 0, b"abc", s, NONE), 3);
    assert!(g.row_flags(0).simple());
    assert_eq!(g.row_text_style(0), s);
    assert!(g.row_flags(0).styled());
    assert_eq!(g.put_ascii(0, 3, b"de", s, NONE), 2);
    assert!(g.row_flags(0).simple(), "same style, no gap");
    assert_eq!(g.put_ascii(0, 1, b"X", s, NONE), 1);
    assert!(
        g.row_flags(0).simple(),
        "overwriting inside the extent is gap-free"
    );
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn another_style_other_attributes_or_a_gap_clear_the_flag() {
    let mut g = grid(4, 8);
    let mut t = tables();
    let (a, b) = (style(&mut t, 1), style(&mut t, 2));
    // a second style
    let _ = g.put_ascii(0, 0, b"ab", a, NONE);
    let _ = g.put_ascii(0, 2, b"cd", b, NONE);
    assert!(!g.row_flags(0).simple());
    // protected attributes
    let _ = g.put_ascii(1, 0, b"ab", StyleId::DEFAULT, NONE);
    let _ = g.put_ascii(
        1,
        2,
        b"cd",
        StyleId::DEFAULT,
        CellAttrs {
            protected: true,
            semantic: Semantic::None,
        },
    );
    assert!(!g.row_flags(1).simple());
    // a semantic mark on a blank row
    let _ = g.put_ascii(
        2,
        0,
        b"ab",
        StyleId::DEFAULT,
        CellAttrs {
            protected: false,
            semantic: Semantic::Output,
        },
    );
    assert!(!g.row_flags(2).simple());
    // a gap in a row whose text style is not the default
    let _ = g.put_ascii(3, 0, b"ab", a, NONE);
    let _ = g.put_ascii(3, 5, b"cd", a, NONE);
    assert!(!g.row_flags(3).simple());
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_gap_in_a_default_style_row_is_allowed_and_a_gap_on_a_styled_blank_row_is_not() {
    let mut g = grid(2, 8);
    let mut t = tables();
    let _ = g.put_ascii(0, 5, b"ab", StyleId::DEFAULT, NONE);
    assert!(g.row_flags(0).simple());
    assert_eq!(g.row_extent(0), 7);
    let a = style(&mut t, 1);
    let _ = g.put_ascii(1, 3, b"ab", a, NONE);
    assert!(
        !g.row_flags(1).simple(),
        "cells 0..3 are default but the text style would be A"
    );
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_default_write_leaves_the_styled_hint_clear() {
    let mut g = grid(1, 4);
    let _ = g.put_ascii(0, 0, b"ab", StyleId::DEFAULT, NONE);
    assert!(!g.row_flags(0).styled() && !g.row_flags(0).grapheme());
}

const WIDE: char = '日';

fn ignore<T>(_value: T) {}

#[test]
fn put_writes_one_wide_cell_with_a_spacer_tail() {
    let mut g = grid(2, 6);
    let mut t = tables();
    let s = style(&mut t, 4);
    let attrs = CellAttrs {
        protected: true,
        semantic: Semantic::Input,
    };
    assert_eq!(g.put(0, 1, WIDE, 2, s, attrs), PutOutcome::Written);
    let (head, tail) = (g.cell(0, 1), g.cell(0, 2));
    assert_eq!((head.scalar(), head.wide()), (Some(WIDE), Wide::Wide));
    assert_eq!((tail.scalar(), tail.wide()), (None, Wide::SpacerTail));
    assert_eq!(
        (tail.style(), tail.protected(), tail.semantic()),
        (s, true, Semantic::Input)
    );
    assert_eq!(text(&g, &t, 0), " 日   ");
    assert_eq!(g.row_extent(0), 3);
    assert!(!g.row_flags(0).simple() && g.row_flags(0).styled());
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_refused_put_changes_and_stamps_nothing() {
    let mut g = grid(2, 4);
    let d = StyleId::DEFAULT;
    assert_eq!(
        g.put(0, 3, WIDE, 2, d, NONE),
        PutOutcome::NoRoom,
        "wide at the last column"
    );
    assert_eq!(
        g.put(0, 4, 'a', 1, d, NONE),
        PutOutcome::NoRoom,
        "past the row"
    );
    assert_eq!(
        g.put(2, 0, 'a', 1, d, NONE),
        PutOutcome::NoRoom,
        "past the grid"
    );
    assert_eq!(g.put(0, 0, 'a', 0, d, NONE), PutOutcome::ZeroWidth);
    assert_eq!(g.stats().rows_stamped, 0);
    assert!(g.row_cells(0).iter().all(|c| *c == Cell::EMPTY));
    let mut one = grid(1, 1);
    assert_eq!(
        one.put(0, 0, WIDE, 2, d, NONE),
        PutOutcome::NoRoom,
        "a wide cell never fits one column"
    );
    assert_eq!(one.put(0, 0, 'a', 1, d, NONE), PutOutcome::Written);
}

#[test]
fn a_width_above_two_is_a_wide_cell_and_nul_is_the_empty_content() {
    let mut g = grid(1, 6);
    assert_eq!(
        g.put(0, 0, WIDE, 9, StyleId::DEFAULT, NONE),
        PutOutcome::Written
    );
    assert_eq!(g.cell(0, 0).wide(), Wide::Wide);
    assert_eq!(
        g.put(0, 3, '\0', 1, StyleId::DEFAULT, NONE),
        PutOutcome::Written
    );
    assert_eq!(g.cell(0, 3).scalar(), None);
}

const CASES: [&str; 8] = [
    "narrow over the head",
    "narrow over the tail",
    "ascii over the head",
    "ascii over the tail",
    "ascii run ending on the head",
    "ascii run starting on the tail",
    "wide overlapping the head",
    "wide overlapping the tail",
];

fn write_case(case: usize, g: &mut Grid) {
    let d = StyleId::DEFAULT;
    match case {
        0 => ignore(g.put(0, 2, 'x', 1, d, NONE)),
        1 => ignore(g.put(0, 3, 'x', 1, d, NONE)),
        2 => ignore(g.put_ascii(0, 2, b"x", d, NONE)),
        3 => ignore(g.put_ascii(0, 3, b"x", d, NONE)),
        4 => ignore(g.put_ascii(0, 0, b"abc", d, NONE)),
        5 => ignore(g.put_ascii(0, 3, b"abc", d, NONE)),
        6 => ignore(g.put(0, 1, 'æ', 2, d, NONE)),
        _ => ignore(g.put(0, 3, 'æ', 2, d, NONE)),
    }
}

#[test]
fn wide_pair_never_split_by_any_write() {
    for (case, name) in CASES.iter().enumerate() {
        let mut g = grid(1, 6);
        let t = tables();
        assert_eq!(
            g.put(0, 2, WIDE, 2, StyleId::DEFAULT, NONE),
            PutOutcome::Written
        );
        write_case(case, &mut g);
        assert_eq!(g.validate(&t), Ok(()), "{name}");
    }
}

#[test]
fn overwriting_one_half_blanks_the_other() {
    let d = StyleId::DEFAULT;
    let mut g = grid(1, 6);
    let _ = g.put(0, 2, WIDE, 2, d, NONE);
    let _ = g.put(0, 2, 'x', 1, d, NONE);
    assert_eq!(
        (g.cell(0, 2).scalar(), g.cell(0, 3)),
        (Some('x'), Cell::EMPTY)
    );
    let _ = g.put(0, 2, WIDE, 2, d, NONE);
    let _ = g.put_ascii(0, 3, b"y", d, NONE);
    assert_eq!(
        (g.cell(0, 2), g.cell(0, 3).scalar()),
        (Cell::EMPTY, Some('y'))
    );
}

#[test]
fn a_wide_cell_shifted_by_one_over_a_wide_pair_leaves_a_valid_row() {
    let d = StyleId::DEFAULT;
    let mut g = grid(1, 6);
    let t = tables();
    let _ = g.put(0, 1, WIDE, 2, d, NONE);
    let _ = g.put(0, 2, 'æ', 2, d, NONE);
    assert_eq!(g.cell(0, 1), Cell::EMPTY, "the old head lost its tail");
    assert_eq!(
        (g.cell(0, 2).wide(), g.cell(0, 3).wide()),
        (Wide::Wide, Wide::SpacerTail)
    );
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn put_cluster_stores_a_pool_cluster_and_a_lone_scalar_stays_a_scalar() {
    let mut g = grid(1, 8);
    let mut t = tables();
    let d = StyleId::DEFAULT;
    assert_eq!(
        g.put_cluster(&mut t, 0, 0, "e\u{301}", 1, d, NONE),
        PutOutcome::Written
    );
    let cell = g.cell(0, 0);
    assert!(cell.cluster_index().is_some() && cell.scalar().is_none());
    assert_eq!(Grid::cluster(&t, &cell), "e\u{301}");
    assert!(g.row_flags(0).grapheme());
    assert_eq!(
        g.put_cluster(&mut t, 0, 2, "x", 1, d, NONE),
        PutOutcome::Written
    );
    assert_eq!(g.cell(0, 2).scalar(), Some('x'));
    assert_eq!(
        g.put_cluster(&mut t, 0, 4, "", 1, d, NONE),
        PutOutcome::ZeroWidth
    );
    assert_eq!(
        g.put_cluster(&mut t, 0, 7, "👨\u{200d}👩", 2, d, NONE),
        PutOutcome::NoRoom
    );
    assert_eq!(
        g.put_cluster(&mut t, 0, 5, "👨\u{200d}👩", 2, d, NONE),
        PutOutcome::Written
    );
    assert_eq!(
        (g.cell(0, 5).wide(), g.cell(0, 6).wide()),
        (Wide::Wide, Wide::SpacerTail)
    );
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_refused_cluster_keeps_its_first_scalar_and_is_counted() {
    let mut t = Tables::new(
        TableBudgets {
            clusters: ClusterBudget {
                max_entries: 1,
                max_bytes: 8 << 20,
            },
            ..TableBudgets::default()
        },
        3,
    );
    let mut g = grid(1, 6);
    let d = StyleId::DEFAULT;
    assert_eq!(
        g.put_cluster(&mut t, 0, 0, "e\u{301}", 1, d, NONE),
        PutOutcome::Written
    );
    assert_eq!(
        g.put_cluster(&mut t, 0, 1, "o\u{308}", 1, d, NONE),
        PutOutcome::Written
    );
    assert_eq!(
        g.cell(0, 1).scalar(),
        Some('o'),
        "pool full: first scalar only"
    );
    assert_eq!(t.usage().cluster_degraded, 1);
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn extend_cell_grows_a_cluster_and_refuses_at_the_ghostty_cap() {
    let mut g = grid(1, 4);
    let mut t = tables();
    let d = StyleId::DEFAULT;
    let _ = g.put(0, 1, 'a', 1, d, NONE);
    let mut results = Vec::new();
    for _ in 0..70 {
        results.push(g.extend_cell(&mut t, 0, 1, '\u{301}'));
    }
    assert_eq!(
        results
            .iter()
            .filter(|r| **r == ExtendResult::Extended)
            .count(),
        64
    );
    assert_eq!(
        results
            .iter()
            .filter(|r| **r == ExtendResult::ClusterFull)
            .count(),
        6
    );
    let text = Grid::cluster(&t, &g.cell(0, 1)).to_string();
    assert_eq!(text.chars().count(), 65, "the base plus 64 marks");
    assert!(text.len() <= 260);
    assert!(g.row_flags(0).grapheme() && !g.row_flags(0).simple());
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn extend_cell_refuses_empty_cells_and_spacers_and_keeps_the_wide_flag() {
    let mut g = grid(1, 6);
    let mut t = tables();
    let d = StyleId::DEFAULT;
    assert_eq!(
        g.extend_cell(&mut t, 0, 0, '\u{301}'),
        ExtendResult::NoCell,
        "empty cell"
    );
    assert_eq!(
        g.extend_cell(&mut t, 0, 9, '\u{301}'),
        ExtendResult::NoCell,
        "outside"
    );
    let _ = g.put(0, 1, WIDE, 2, d, NONE);
    assert_eq!(
        g.extend_cell(&mut t, 0, 2, '\u{301}'),
        ExtendResult::NoCell,
        "spacer tail"
    );
    assert_eq!(
        g.extend_cell(&mut t, 0, 1, '\u{fe0f}'),
        ExtendResult::Extended
    );
    assert_eq!(
        (g.cell(0, 1).wide(), g.cell(0, 2).wide()),
        (Wide::Wide, Wide::SpacerTail)
    );
    assert_eq!(Grid::cluster(&t, &g.cell(0, 1)), "日\u{fe0f}");
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn widen_and_narrow_round_trip_and_widening_at_the_last_column_fails() {
    let mut g = grid(1, 5);
    let t = tables();
    let d = StyleId::DEFAULT;
    let _ = g.put(0, 1, 'a', 1, d, NONE);
    assert_eq!(g.widen_to_wide(0, 1), Ok(()));
    assert_eq!(
        (g.cell(0, 1).wide(), g.cell(0, 2).wide()),
        (Wide::Wide, Wide::SpacerTail)
    );
    g.narrow_to_narrow(0, 1);
    assert_eq!(
        (g.cell(0, 1).wide(), g.cell(0, 2)),
        (Wide::Narrow, Cell::EMPTY)
    );
    g.narrow_to_narrow(0, 1);
    assert_eq!(
        g.cell(0, 1).wide(),
        Wide::Narrow,
        "narrowing a narrow cell is a no-op"
    );
    let _ = g.put(0, 4, 'z', 1, d, NONE);
    assert!(g.widen_to_wide(0, 4).is_err(), "no room at the last column");
    assert_eq!(g.cell(0, 4).wide(), Wide::Narrow);
    assert_eq!(
        g.widen_to_wide(0, 3),
        Ok(()),
        "an empty cell has nothing to widen"
    );
    assert_eq!(g.cell(0, 3), Cell::EMPTY);
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn widening_over_a_following_pair_blanks_that_pair() {
    let mut g = grid(1, 6);
    let t = tables();
    let d = StyleId::DEFAULT;
    let _ = g.put(0, 1, 'a', 1, d, NONE);
    let _ = g.put(0, 2, WIDE, 2, d, NONE);
    assert_eq!(g.widen_to_wide(0, 1), Ok(()));
    assert_eq!(
        (g.cell(0, 2).wide(), g.cell(0, 3)),
        (Wide::SpacerTail, Cell::EMPTY)
    );
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn set_spacer_head_marks_the_last_cell_and_sets_wrap() {
    let mut g = grid(2, 4);
    let t = tables();
    let before = g.live_epoch();
    g.set_spacer_head(0);
    assert_eq!(g.cell(0, 3).wide(), Wide::SpacerHead);
    assert!(g.row_flags(0).wrap());
    assert_eq!(
        g.live_epoch(),
        before + 1,
        "a wrap change moves the line numbering"
    );
    assert_eq!(g.row_extent(0), 4);
    assert_eq!(g.validate(&t), Ok(()));
    let mut narrow = grid(1, 1);
    narrow.set_spacer_head(0);
    assert_eq!(
        narrow.cell(0, 0),
        Cell::EMPTY,
        "a one-column row has no spacer head"
    );
}

#[test]
fn a_spacer_head_over_a_wide_tail_blanks_the_pair() {
    let mut g = grid(1, 4);
    let t = tables();
    let _ = g.put(0, 2, WIDE, 2, StyleId::DEFAULT, NONE);
    g.set_spacer_head(0);
    assert_eq!(
        (g.cell(0, 2), g.cell(0, 3).wide()),
        (Cell::EMPTY, Wide::SpacerHead)
    );
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn set_row_flags_takes_host_bits_only_and_a_no_op_is_free() {
    let mut g = grid(1, 4);
    let _ = g.put_ascii(0, 0, b"ab", StyleId::DEFAULT, NONE);
    let stamped = g.stats().rows_stamped;
    let hostile = RowFlags::EMPTY.with_no_reflow(true).with_wrap(true);
    g.set_row_flags(0, hostile);
    assert!(g.row_flags(0).wrap() && g.row_flags(0).no_reflow());
    assert!(
        g.row_flags(0).simple(),
        "SIMPLE is the engine's: a host write leaves it alone"
    );
    assert_eq!(g.live_epoch(), 1);
    assert_eq!(g.stats().rows_stamped, stamped + 1);
    g.set_row_flags(0, g.row_flags(0));
    assert_eq!(
        g.stats().rows_stamped,
        stamped + 1,
        "setting the same flags stamps nothing"
    );
    assert_eq!(g.live_epoch(), 1);
    g.set_row_flags(0, RowFlags::EMPTY.with_wrap(false));
    assert!(!g.row_flags(0).wrap() && !g.row_flags(0).no_reflow());
    assert_eq!(g.live_epoch(), 2);
    g.set_row_flags(9, hostile);
}

#[test]
fn clearing_wrap_blanks_the_spacer_head_the_row_could_no_longer_hold() {
    let mut g = grid(2, 4);
    let t = tables();
    g.set_spacer_head(0);
    g.set_row_flags(0, RowFlags::EMPTY);
    assert!(!g.row_flags(0).wrap());
    assert_eq!(g.cell(0, 3), Cell::EMPTY);
    assert_eq!(g.validate(&t), Ok(()));
}
