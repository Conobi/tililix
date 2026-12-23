//! A line with no wide cell is told by its cell count at every width, whatever its scalars are:
//! the freezer flags it, and the flag's row count and cell positions equal the text walk's.

use proptest::prelude::*;
use tililix_engine::storage::block::LineFlags;
use tililix_engine::storage::wrap::{row_col_of, rows_for, rows_of_text, Wrapped};
use tililix_engine::storage::{
    CellAttrs, Fill, FrozenLine, Region, RowFlags, Screen, ScreenKey, Size, StyleId, TableBudgets,
    Tables,
};
use tililix_engine::unicode::WidthMode;

/// Narrow scalars past ASCII that nothing can join: Latin, Greek, Cyrillic, symbols, box drawing.
const NARROW: &[char] = &[
    'a',
    'Z',
    ' ',
    '~',
    '0',
    '\u{e9}',
    '\u{ff}',
    '\u{23ce}',
    '\u{3a9}',
    '\u{44f}',
    '\u{2500}',
    '\u{2022}',
    '\u{20ac}',
    '\u{2192}',
    '\u{2593}',
    '\u{b7}',
    '\u{1d11e}',
];

/// Scalars that join a neighbour in a text walk (marks, joiners, jamo, regional indicators, a
/// virama, a variation selector): a line holding one must never be told by its cells unless it agrees.
const JOINERS: &[char] = &[
    '\u{301}',
    '\u{200d}',
    '\u{fe0f}',
    '\u{1100}',
    '\u{1161}',
    '\u{11a8}',
    '\u{1f1fa}',
    '\u{1f1f8}',
    '\u{94d}',
    '\u{915}',
    '\u{93e}',
    '\u{600}',
    '\u{1f3fb}',
    '\u{a9}',
];

/// Freezes one logical line of `chars` written across `cols`-wide rows joined by the wrap flag.
fn freeze_line(chars: &[(char, u8)], cols: u16) -> FrozenLine {
    let tables = Tables::new(TableBudgets::default(), 3);
    let per = usize::from(cols);
    let mut cells: Vec<Vec<(char, u8)>> = vec![Vec::new()];
    let mut used = 0_usize;
    for &(c, w) in chars {
        if used + usize::from(w) > per {
            cells.push(Vec::new());
            used = 0;
        }
        cells.last_mut().expect("row").push((c, w));
        used += usize::from(w);
    }
    let rows = u16::try_from(cells.len() + 1).expect("rows");
    let mut s = Screen::new(ScreenKey::Primary, Size { rows, cols }).expect("screen");
    for (r, row) in cells.iter().enumerate() {
        let r16 = u16::try_from(r).expect("row");
        let mut col = 0_u16;
        for &(c, w) in row {
            let _ = s
                .grid_mut()
                .put(r16, col, c, w, StyleId::DEFAULT, CellAttrs::NONE);
            col += u16::from(w);
        }
        let flags = RowFlags::EMPTY
            .with_wrap(r + 1 < cells.len())
            .with_wrap_continuation(r > 0);
        s.grid_mut().set_row_flags(r16, flags);
    }
    s.scroll_up(&tables, Region::full(s.size()), rows, Fill::BLANK);
    s.settle(&tables);
    let f = s.frozen();
    f.line(f.first_line()).expect("read").expect("line")
}

fn mode_of(flags: LineFlags) -> WidthMode {
    if flags.has(LineFlags::LEGACY_WIDTH) {
        WidthMode::Legacy
    } else {
        WidthMode::Grapheme
    }
}

/// The flag's shortcut and the text walk give the same rows and cell positions at `width`.
fn assert_shortcut_equals_walk(line: &FrozenLine, width: u16) {
    let mode = mode_of(line.flags);
    assert_eq!(
        rows_for(line.cells, width),
        rows_of_text(&line.text, mode, width),
        "rows at {width}: {:?}",
        line.text
    );
    for seg in Wrapped::new(&line.text, mode, width) {
        let (row, col) = row_col_of(seg.cell, width);
        assert_eq!(
            (seg.at.row, seg.at.col),
            (row, col),
            "cell {} at {width}",
            seg.cell
        );
    }
}

proptest! {
    #[test]
    fn a_line_of_narrow_scalars_is_counted_from_its_cells_at_every_width(
        picks in proptest::collection::vec(0..NARROW.len(), 0..400),
        cols in 1_u16..=40,
        widths in proptest::collection::vec(1_u16..=300, 8),
    ) {
        let chars: Vec<(char, u8)> = picks.iter().map(|&i| (NARROW[i], 1)).collect();
        let line = freeze_line(&chars, cols);
        prop_assert!(line.flags.has(LineFlags::SIMPLE_WIDTH), "{:?}", line.text);
        for w in widths {
            assert_shortcut_equals_walk(&line, w);
        }
        assert_shortcut_equals_walk(&line, 1);
    }

    #[test]
    fn a_line_with_a_wide_cell_is_never_flagged(
        picks in proptest::collection::vec(0..NARROW.len(), 1..120),
        at in 0_usize..120,
        cols in 2_u16..=40,
    ) {
        let mut chars: Vec<(char, u8)> = picks.iter().map(|&i| (NARROW[i], 1)).collect();
        let at = at % chars.len();
        chars.insert(at, ('\u{4e16}', 2));
        let line = freeze_line(&chars, cols);
        prop_assert!(!line.flags.has(LineFlags::SIMPLE_WIDTH), "{:?}", line.text);
    }

    #[test]
    fn a_wide_cell_that_straddles_the_edge_costs_a_row_the_cell_rule_misses(
        pad in 0_usize..8,
    ) {
        // At width w: w - 1 narrow cells, a wide cell that wraps whole, w - 1 more narrow cells.
        let w = u16::try_from(pad + 2).expect("width");
        let mut chars: Vec<(char, u8)> = vec![('a', 1); pad + 1];
        chars.push(('\u{4e16}', 2));
        chars.extend(vec![('b', 1); pad + 1]);
        let line = freeze_line(&chars, 40);
        prop_assert_eq!(rows_for(line.cells, w), 2);
        prop_assert_eq!(rows_of_text(&line.text, mode_of(line.flags), w), 3);
        prop_assert!(!line.flags.has(LineFlags::SIMPLE_WIDTH));
    }

    #[test]
    fn a_flagged_line_never_disagrees_with_the_walk_even_with_joiners_between_cells(
        picks in proptest::collection::vec(0..NARROW.len() + JOINERS.len(), 0..200),
        cols in 1_u16..=40,
        widths in proptest::collection::vec(1_u16..=300, 8),
    ) {
        let chars: Vec<(char, u8)> = picks
            .iter()
            .map(|&i| (NARROW.iter().chain(JOINERS).copied().nth(i).expect("scalar"), 1))
            .collect();
        let line = freeze_line(&chars, cols);
        if line.flags.has(LineFlags::SIMPLE_WIDTH) {
            for w in widths {
                assert_shortcut_equals_walk(&line, w);
            }
        }
    }
}
