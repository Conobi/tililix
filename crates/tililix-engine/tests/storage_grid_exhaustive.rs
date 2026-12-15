//! Every sequence of up to four operations from a twelve-operation alphabet keeps the invariants.

use tililix_engine::storage::{
    CellAttrs, Color, Fill, Region, RowFlags, Screen, ScreenKey, Size, Style, StyleId,
    TableBudgets, Tables,
};

const D: StyleId = StyleId::DEFAULT;
const NONE: CellAttrs = CellAttrs::NONE;
const SIZE: Size = Size { rows: 3, cols: 4 };

fn ignore<T>(_value: T) {}

const ALPHABET: usize = 12;

fn apply(code: usize, s: &mut Screen, t: &Tables, style: StyleId) {
    let full = Region::full(SIZE);
    match code {
        0 => ignore(s.grid_mut().put_ascii(1, 1, b"ab", D, NONE)),
        1 => ignore(s.grid_mut().put(0, 1, '日', 2, style, NONE)),
        2 => ignore(s.grid_mut().put(2, 3, '日', 2, D, NONE)),
        3 => s.grid_mut().erase_cells(0, 1..3, Fill::BLANK),
        4 => s.grid_mut().erase_rows(1..2, Fill::background(style)),
        5 => s.grid_mut().insert_cells(0, 1, 1, 3, Fill::BLANK),
        6 => s.grid_mut().delete_cells(1, 0, 1, 3, Fill::BLANK),
        7 => ignore(s.scroll_up(t, full, 1, Fill::BLANK)),
        8 => ignore(s.scroll_down(full, 1, Fill::background(style))),
        9 => ignore(s.insert_lines(1, 1, full, Fill::BLANK)),
        10 => ignore(s.delete_lines(0, 1, full, Fill::BLANK)),
        _ => {
            s.grid_mut().set_spacer_head(0);
            s.grid_mut()
                .set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
        }
    }
}

fn fresh(style: StyleId) -> Screen {
    let mut s = Screen::new(ScreenKey::Primary, SIZE).unwrap();
    let _ = s.grid_mut().put_ascii(0, 0, b"abcd", D, NONE);
    let _ = s.grid_mut().put(1, 1, '日', 2, D, NONE);
    let _ = s.grid_mut().put_ascii(2, 0, b"xy", style, NONE);
    s
}

#[test]
fn every_sequence_of_up_to_four_operations_keeps_every_invariant() {
    let mut tables = Tables::new(TableBudgets::default(), 3);
    let style = tables.intern_style(Style {
        bg: Color::Palette(2),
        ..Style::default()
    });
    let mut checked = 0_u32;
    let mut seq = Vec::new();
    for len in 1..=4_u32 {
        for index in 0..ALPHABET.pow(len) {
            seq.clear();
            let mut rest = index;
            for _ in 0..len {
                seq.push(rest % ALPHABET);
                rest /= ALPHABET;
            }
            let mut s = fresh(style);
            for (i, &code) in seq.iter().enumerate() {
                apply(code, &mut s, &tables, style);
                assert_eq!(
                    s.grid().validate(&tables),
                    Ok(()),
                    "sequence {seq:?} broke after step {i}"
                );
                let mut keys = Vec::new();
                s.live_keys(&mut keys);
                assert_eq!(keys.len(), 3);
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 12 + 144 + 1_728 + 20_736);
}

#[test]
fn every_three_cell_row_of_every_cell_kind_survives_every_row_edit() {
    // cell kinds: empty, narrow, wide pair start, the pair is placed as a unit
    for pattern in 0..3_u32.pow(2) {
        for edit in 0..6 {
            let mut s = Screen::new(ScreenKey::Primary, Size { rows: 1, cols: 4 }).unwrap();
            let tables = Tables::new(TableBudgets::default(), 1);
            let mut col = 0_u16;
            let mut rest = pattern;
            for _ in 0..2 {
                match rest % 3 {
                    1 => {
                        let _ = s.grid_mut().put_ascii(0, col, b"n", D, NONE);
                        col += 1;
                    }
                    2 => {
                        let _ = s.grid_mut().put(0, col, '日', 2, D, NONE);
                        col += 2;
                    }
                    _ => col += 1,
                }
                rest /= 3;
            }
            for start in 0..4_u16 {
                match edit {
                    0 => s.grid_mut().erase_cells(0, start..4, Fill::BLANK),
                    1 => s.grid_mut().erase_cells(0, 0..start, Fill::BLANK),
                    2 => s.grid_mut().insert_cells(0, start, 1, 3, Fill::BLANK),
                    3 => s.grid_mut().delete_cells(0, start, 1, 3, Fill::BLANK),
                    4 => s.grid_mut().insert_cells(0, 0, 2, start, Fill::BLANK),
                    _ => s.grid_mut().delete_cells(0, 0, 2, start, Fill::BLANK),
                }
                assert_eq!(
                    s.grid().validate(&tables),
                    Ok(()),
                    "pattern {pattern} edit {edit} start {start}"
                );
            }
        }
    }
}
