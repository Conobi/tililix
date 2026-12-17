//! Row offset arithmetic over every row shape up to eight columns.

use tililix_engine::readers::selection::offset::{col_to_off, off_to_col, row_len, widen_cols};
use tililix_engine::storage::Wide;

/// Every valid row of `cols` cells: narrow cells, wide pairs (head then tail), and an optional
/// spacer head as the last cell.
fn shapes(cols: usize) -> Vec<Vec<Wide>> {
    fn grow(row: &mut Vec<Wide>, cols: usize, out: &mut Vec<Vec<Wide>>) {
        if row.len() == cols {
            out.push(row.clone());
            return;
        }
        row.push(Wide::Narrow);
        grow(row, cols, out);
        row.pop();
        if row.len() + 2 <= cols {
            row.extend([Wide::Wide, Wide::SpacerTail]);
            grow(row, cols, out);
            row.truncate(row.len() - 2);
        }
        if row.len() + 1 == cols {
            row.push(Wide::SpacerHead);
            grow(row, cols, out);
            row.pop();
        }
    }
    let mut out = Vec::new();
    grow(&mut Vec::new(), cols, &mut out);
    out
}

#[test]
fn row_len_counts_every_cell_but_a_spacer_head() {
    for cols in 1_u16..=8 {
        assert_eq!(row_len(cols, false), u32::from(cols));
        assert_eq!(row_len(cols, true), u32::from(cols) - 1);
    }
    assert_eq!(row_len(0, true), 0, "no underflow");
}

/// Catches: an off-by-one in either direction that moves every selection by a cell.
#[test]
fn off_to_col_inverts_col_to_off_for_every_non_head_cell() {
    for cols in 1_u16..=8 {
        for head in [false, true] {
            for start in [0_u32, 1, 7, 4096, u32::MAX - 8] {
                let last = if head { cols - 1 } else { cols };
                for col in 0..last {
                    let off = col_to_off(start, col);
                    assert_eq!(
                        off_to_col(start, cols, head, off),
                        Some(col),
                        "{cols} {head} {start} {col}"
                    );
                }
            }
        }
    }
}

#[test]
fn offsets_never_decrease_with_the_column() {
    for start in [0_u32, 5, u32::MAX - 3, u32::MAX] {
        let mut previous = 0;
        for col in 0..=u16::MAX {
            let off = col_to_off(start, col);
            assert!(off >= previous && off >= start);
            previous = off;
        }
    }
}

/// Catches: a spacer head that claims its own offset: it holds the next row's first offset, so a
/// hit on it selects the wide character that wrapped.
#[test]
fn a_spacer_head_shares_the_next_rows_first_offset() {
    for cols in 1_u16..=8 {
        let start = 10;
        let next_start = start + row_len(cols, true);
        assert_eq!(col_to_off(start, cols - 1), next_start);
        assert_eq!(
            off_to_col(start, cols, true, next_start),
            None,
            "the head cell is not a column of this row's text"
        );
        assert_eq!(off_to_col(next_start, cols, false, next_start), Some(0));
    }
}

#[test]
fn off_to_col_refuses_offsets_outside_the_row() {
    assert_eq!(off_to_col(10, 4, false, 9), None);
    assert_eq!(off_to_col(10, 4, false, 14), None);
    assert_eq!(off_to_col(10, 4, false, 13), Some(3));
    assert_eq!(off_to_col(0, 0, false, 0), None);
    assert_eq!(off_to_col(0, u16::MAX, false, u32::MAX), None);
}

/// Catches: a widening that grows the wrong way (head on the left, tail on the right), grows a
/// range that is already whole, or is not idempotent. Walks every shape and every range.
#[test]
fn widen_cols_over_every_row_shape() {
    let mut walked = 0_u32;
    for cols in 1_u16..=8 {
        for row in shapes(usize::from(cols)) {
            let wide = |c: u16| row.get(usize::from(c)).copied().unwrap_or(Wide::Narrow);
            for lo in 0..cols {
                for hi in lo..cols {
                    let (l, h) = widen_cols(cols, lo, hi, wide).expect("a row with cells");
                    assert!(l <= lo && h >= hi, "a superset: {row:?} {lo}..{hi}");
                    assert_ne!(wide(l), Wide::SpacerTail, "{row:?} {lo}..{hi}");
                    assert_ne!(wide(h), Wide::Wide, "{row:?} {lo}..{hi}");
                    assert_eq!(
                        l == lo,
                        wide(lo) != Wide::SpacerTail,
                        "minimal on the left: {row:?}"
                    );
                    assert_eq!(
                        h == hi,
                        wide(hi) != Wide::Wide,
                        "minimal on the right: {row:?}"
                    );
                    assert_eq!(widen_cols(cols, l, h, wide), Some((l, h)), "idempotent");
                    walked += 1;
                }
            }
        }
    }
    assert!(walked > 1_000, "{walked} ranges");
}

#[test]
fn widen_cols_clamps_to_the_row_and_refuses_an_empty_one() {
    let narrow = |_: u16| Wide::Narrow;
    assert_eq!(widen_cols(0, 0, 0, narrow), None);
    assert_eq!(widen_cols(4, 9, 20, narrow), Some((3, 3)));
}
