use std::fs;

use tililix_engine::graphics::scanner::diacritics::{diacritic, index_of, RANGES};

/// The `diacritics` list of the Ghostty source, in order.
fn ghostty_list() -> Vec<u32> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../tililix-vt/ghostty/src/terminal/kitty/graphics_unicode.zig"
    );
    let text = fs::read_to_string(path).unwrap_or_else(|e| {
        panic!("{path}: {e}; run `git submodule update --init crates/tililix-vt/ghostty`")
    });
    let start = text
        .find("const diacritics: []const u21 = &.{")
        .expect("the diacritics list");
    let body = &text[start..];
    let end = body.find("};").expect("the end of the list");
    body[..end]
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter_map(|word| word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")))
        .map(|hex| u32::from_str_radix(hex, 16).expect("hex"))
        .collect()
}

#[test]
fn the_table_has_297_entries_in_86_ranges_and_is_strictly_increasing() {
    assert_eq!(RANGES.len(), 86);
    let all: Vec<u32> = (0..297_u16)
        .map(|i| diacritic(i).expect("entry") as u32)
        .collect();
    assert_eq!(all.len(), 297);
    assert!(all.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(diacritic(297), None);
}

#[test]
fn index_of_and_diacritic_are_inverse() {
    for i in 0..297_u16 {
        let ch = diacritic(i).expect("entry");
        assert_eq!(index_of(u32::from(ch)), Some(i), "{ch:?}");
    }
}

#[test]
fn nothing_else_has_an_index() {
    let listed: Vec<u32> = (0..297_u16)
        .map(|i| u32::from(diacritic(i).expect("entry")))
        .collect();
    for cp in (0..0x2_0000_u32)
        .filter(|cp| !listed.contains(cp))
        .step_by(7)
    {
        assert_eq!(index_of(cp), None, "{cp:#X}");
    }
    assert_eq!(index_of(u32::MAX), None);
}

#[test]
fn the_table_equals_ghostty_s_own_copy() {
    let theirs = ghostty_list();
    let ours: Vec<u32> = (0..297_u16)
        .map(|i| u32::from(diacritic(i).expect("entry")))
        .collect();
    assert_eq!(ours, theirs);
    assert_eq!(index_of(0x483), Some(30));
    assert_eq!(index_of(0x1D242), Some(294));
}
use proptest::prelude::*;
use tililix_engine::graphics::scanner::{
    placeholder_cell, PlaceholderCell, PlaceholderRun, RunScanner,
};
use tililix_engine::storage::{Color, Style};

fn marks(indices: &[u16]) -> String {
    indices
        .iter()
        .map(|&i| diacritic(i).expect("entry"))
        .collect()
}

/// A cell at `col` showing image `low` (and placement `place`, 0 for none) with the diacritics `idx`.
fn cell(col: u16, low: u8, place: u8, idx: &[u16]) -> PlaceholderCell {
    let under = if place == 0 {
        Color::Default
    } else {
        Color::Rgb(0, 0, place)
    };
    PlaceholderCell::new(col, Color::Rgb(0, 0, low), under, &marks(idx))
}

fn scan(row: u16, cells: &[PlaceholderCell]) -> Vec<PlaceholderRun> {
    let mut out = Vec::new();
    let mut s = RunScanner::new();
    s.start_row(row);
    for c in cells {
        s.cell(c, &mut |r| out.push(r));
    }
    s.end_row(&mut |r| out.push(r));
    out
}

#[test]
fn a_start_cell_without_marks_is_row_zero_column_zero() {
    let runs = scan(4, &[cell(2, 1, 0, &[])]);
    assert_eq!(
        runs,
        vec![PlaceholderRun {
            row: 4,
            col: 2,
            len: 1,
            image: 1,
            placement: 0,
            image_row: 0,
            image_col: 0
        }]
    );
}

#[test]
fn bare_cells_continue_a_run_and_marked_cells_must_agree() {
    let cells = [
        cell(0, 1, 7, &[2, 3]),
        cell(1, 1, 7, &[]),
        cell(2, 1, 7, &[2, 5]),
        cell(3, 1, 7, &[2, 6]),
    ];
    let runs = scan(0, &cells);
    assert_eq!(runs.len(), 1);
    assert_eq!(
        (
            runs[0].len,
            runs[0].image_row,
            runs[0].image_col,
            runs[0].placement
        ),
        (4, 2, 3, 7)
    );
}

// Catches: the run rule ignoring the column mark.
#[test]
fn a_column_that_does_not_follow_the_run_starts_a_new_one() {
    let runs = scan(0, &[cell(0, 1, 0, &[0, 0]), cell(1, 1, 0, &[0, 5])]);
    assert_eq!(runs.len(), 2);
    assert_eq!((runs[1].col, runs[1].image_col), (1, 5));
}

#[test]
fn a_different_row_diacritic_id_or_placement_starts_a_new_run() {
    assert_eq!(
        scan(0, &[cell(0, 1, 0, &[0, 0]), cell(1, 1, 0, &[1, 1])]).len(),
        2
    );
    assert_eq!(scan(0, &[cell(0, 1, 0, &[]), cell(1, 2, 0, &[])]).len(), 2);
    assert_eq!(scan(0, &[cell(0, 1, 3, &[]), cell(1, 1, 4, &[])]).len(), 2);
}

#[test]
fn a_cell_that_is_not_adjacent_ends_the_run() {
    assert_eq!(scan(0, &[cell(0, 1, 0, &[]), cell(2, 1, 0, &[])]).len(), 2);
}

#[test]
fn the_third_diacritic_is_the_high_byte_of_the_image_id() {
    let runs = scan(0, &[cell(0, 5, 0, &[0, 0, 2])]);
    assert_eq!(runs[0].image, 5 | (2 << 24));
    // A run with a high byte is not continued by a cell without one only if it names another.
    assert_eq!(
        scan(0, &[cell(0, 5, 0, &[0, 0, 2]), cell(1, 5, 0, &[])]).len(),
        1
    );
    assert_eq!(
        scan(0, &[cell(0, 5, 0, &[0, 0, 2]), cell(1, 5, 0, &[0, 1, 3])]).len(),
        2
    );
    assert_eq!(
        scan(0, &[cell(0, 5, 0, &[]), cell(1, 5, 0, &[0, 1, 3])]).len(),
        2,
        "a high byte the run lacks"
    );
}

#[test]
fn an_invalid_diacritic_is_absent_for_its_own_position_only() {
    // 'A' is no diacritic: the row is absent, the column (index 3) and high byte (index 1) still count.
    let text: String = [
        'A',
        diacritic(3).expect("entry"),
        diacritic(1).expect("entry"),
    ]
    .iter()
    .collect();
    let c = PlaceholderCell::new(0, Color::Rgb(0, 0, 9), Color::Default, &text);
    let runs = scan(0, &[c]);
    assert_eq!(
        (runs[0].image_row, runs[0].image_col, runs[0].image),
        (0, 3, 9 | (1 << 24))
    );
}

#[test]
fn colour_ids_follow_the_palette_and_rgb_rules() {
    let pal = PlaceholderCell::new(0, Color::Palette(200), Color::Palette(9), "");
    let rgb = PlaceholderCell::new(1, Color::Rgb(1, 2, 3), Color::Rgb(0, 1, 0), "");
    assert_eq!(
        (scan(0, &[pal])[0].image, scan(0, &[pal])[0].placement),
        (200, 9)
    );
    assert_eq!(
        (scan(0, &[rgb])[0].image, scan(0, &[rgb])[0].placement),
        (0x01_0203, 0x00_0100)
    );
}

#[test]
fn a_run_never_crosses_a_row() {
    let mut out = Vec::new();
    let mut s = RunScanner::new();
    s.start_row(0);
    s.cell(&cell(79, 1, 0, &[]), &mut |r| out.push(r));
    s.end_row(&mut |r| out.push(r));
    s.start_row(1);
    s.cell(&cell(0, 1, 0, &[]), &mut |r| out.push(r));
    s.end_row(&mut |r| out.push(r));
    assert_eq!(out.len(), 2);
    assert_eq!((out[0].row, out[1].row), (0, 1));
}

#[test]
fn a_cell_of_a_frame_row_reads_as_a_placeholder_only_with_the_placeholder_base() {
    let style = Style {
        fg: Color::Rgb(0, 0, 4),
        ..Style::default()
    };
    let text = format!(
        "\u{10EEEE}{}{}",
        diacritic(1).expect("entry"),
        diacritic(2).expect("entry")
    );
    let c = placeholder_cell(6, &text, &style).expect("a placeholder");
    assert_eq!(scan(0, &[c])[0].image_row, 1);
    assert_eq!(scan(0, &[c])[0].image_col, 2);
    assert!(placeholder_cell(6, "x", &style).is_none());
    assert!(placeholder_cell(6, "", &style).is_none());
    assert!(
        placeholder_cell(6, "\u{10EEEE}", &style).is_some(),
        "the bare base is a cell with no marks"
    );
}

/// Decoded cell: low id, placement, row, col, high.
type Dec = (u8, u8, Option<u16>, Option<u16>, Option<u16>);

/// The libghostty rule, written out slowly and independently of the scanner.
/// Start column, length, low id, placement, row, column and high byte of a reference run.
type RefRun = (u16, u16, u8, u8, u16, u16, Option<u16>);

fn reference(cells: &[(u16, Dec)]) -> Vec<RefRun> {
    // (col, len, low, place, row, col_idx, high)
    let mut out: Vec<RefRun> = Vec::new();
    let mut open: Option<(u16, u16, Dec)> = None; // start col, len, start decoded (row/col made 0)
    for &(col, d) in cells {
        let mut keep = false;
        if let Some((start, len, s)) = open.as_mut() {
            let adjacent = col == *start + *len;
            let same = d.0 == s.0 && d.1 == s.1;
            let row_ok = d.2.is_none() || d.2 == s.2;
            let col_ok =
                d.3.is_none() || d.3.map(u32::from) == s.3.map(|c| u32::from(c) + u32::from(*len));
            let high_ok = d.4.is_none() || d.4 == s.4;
            if adjacent && same && row_ok && col_ok && high_ok {
                *len += 1;
                keep = true;
            }
        }
        if !keep {
            if let Some((start, len, s)) = open.take() {
                out.push((
                    start,
                    len,
                    s.0,
                    s.1,
                    s.2.unwrap_or(0),
                    s.3.unwrap_or(0),
                    s.4,
                ));
            }
            open = Some((
                col,
                1,
                (
                    d.0,
                    d.1,
                    Some(d.2.unwrap_or(0)),
                    Some(d.3.unwrap_or(0)),
                    d.4,
                ),
            ));
        }
    }
    if let Some((start, len, s)) = open {
        out.push((
            start,
            len,
            s.0,
            s.1,
            s.2.unwrap_or(0),
            s.3.unwrap_or(0),
            s.4,
        ));
    }
    out
}

fn build(col: u16, d: Dec) -> PlaceholderCell {
    let mut idx: Vec<u16> = Vec::new();
    match (d.2, d.3, d.4) {
        (None, None, None) => {}
        (r, c, h) => {
            idx.push(r.unwrap_or(9_999)); // 9_999 is no diacritic: absent
            if c.is_some() || h.is_some() {
                idx.push(c.unwrap_or(9_999));
            }
            if let Some(h) = h {
                idx.push(h);
            }
        }
    }
    let m: String = idx.iter().map(|&i| diacritic(i).unwrap_or('A')).collect();
    let under = if d.1 == 0 {
        Color::Default
    } else {
        Color::Rgb(0, 0, d.1)
    };
    PlaceholderCell::new(col, Color::Rgb(0, 0, d.0), under, &m)
}

fn dec_strategy() -> impl Strategy<Value = Dec> {
    (
        1_u8..3,
        0_u8..2,
        prop::option::of(0_u16..3),
        prop::option::of(0_u16..4),
        prop::option::of(0_u16..3),
    )
}

// Catches: the run rule ignoring the column mark.
#[test]
fn every_pair_of_cells_agrees_with_the_reference_rule() {
    let opt = |n: u16| std::iter::once(None).chain((0..n).map(Some));
    for low in 1..3_u8 {
        for place in 0..2_u8 {
            for row in opt(3) {
                for col in opt(3) {
                    for high in opt(3) {
                        let first: Dec = (low, place, row, col, high);
                        for low2 in 1..3_u8 {
                            for place2 in 0..2_u8 {
                                for row2 in opt(3) {
                                    for col2 in opt(3) {
                                        for high2 in opt(3) {
                                            let second: Dec = (low2, place2, row2, col2, high2);
                                            let want = reference(&[(0, first), (1, second)]);
                                            let got = scan(0, &[build(0, first), build(1, second)]);
                                            assert_eq!(
                                                got.len(),
                                                want.len(),
                                                "{first:?} then {second:?}"
                                            );
                                            assert_eq!(
                                                got.iter().map(|r| r.len).collect::<Vec<_>>(),
                                                want.iter().map(|w| w.1).collect::<Vec<_>>(),
                                                "{first:?} then {second:?}"
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

proptest! {
    #[test]
    fn streams_agree_with_the_reference_and_emit_at_most_one_run_per_cell(
        stream in prop::collection::vec((0_u16..3, dec_strategy()), 0..16)
    ) {
        let mut col = 0_u16;
        let mut cells = Vec::new();
        for (gap, d) in &stream {
            col += if *gap == 2 { 2 } else { 1 };
            cells.push((col, *d));
        }
        let want = reference(&cells);
        let built: Vec<PlaceholderCell> = cells.iter().map(|&(c, d)| build(c, d)).collect();
        let got = scan(0, &built);
        prop_assert_eq!(got.len(), want.len());
        prop_assert!(got.len() <= cells.len());
        prop_assert_eq!(got.iter().map(|r| u32::from(r.len)).sum::<u32>() as usize, cells.len());
        for (g, w) in got.iter().zip(&want) {
            prop_assert_eq!((g.col, g.len, g.image_row, g.image_col), (w.0, w.1, u32::from(w.4), u32::from(w.5)));
        }
    }
}
