//! Run writers against the cell-at-a-time writers they replace.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::storage::{CellAttrs, Grid, Size, StyleId, TableBudgets, Tables};
use tililix_engine::unicode::Printable;

const ST: StyleId = StyleId::DEFAULT;

fn grid(cols: u16) -> Grid {
    Grid::new(Size { rows: 3, cols }).expect("size")
}

fn wide_at(g: &mut Grid, row: u16, col: u16, ch: char) {
    let _ = g.put(row, col, ch, 2, ST, CellAttrs::NONE);
}

#[test]
fn an_ascii_run_starting_on_a_wide_tail_blanks_the_head() {
    // Key mutation: `put_printable` skips the pair check at its first cell.
    let mut g = grid(10);
    wide_at(&mut g, 0, 2, '世');
    assert_eq!(
        g.put_printable(0, 3, Printable::prefix_of(b"ab"), ST, CellAttrs::NONE),
        2
    );
    assert_eq!(
        g.cell(0, 2).content().bits(),
        0,
        "the head lost its tail and went blank"
    );
    assert_eq!(g.cell(0, 3).scalar(), Some('a'));
    assert_eq!(g.cell(0, 4).scalar(), Some('b'));
}

#[test]
fn an_ascii_run_ending_on_a_wide_head_blanks_the_tail() {
    // Key mutation: `put_printable` skips the pair check at its last cell.
    let mut g = grid(10);
    wide_at(&mut g, 0, 4, '世');
    assert_eq!(
        g.put_printable(0, 1, Printable::prefix_of(b"abcd"), ST, CellAttrs::NONE),
        4
    );
    assert_eq!(g.cell(0, 4).scalar(), Some('d'));
    assert_eq!(
        g.cell(0, 5).content().bits(),
        0,
        "the orphaned tail went blank"
    );
    let tables = Tables::new(TableBudgets::default(), 1);
    assert_eq!(
        g.validate(&tables),
        Ok(()),
        "no spacer tail is left without its head"
    );
}

#[test]
fn an_ascii_run_clips_at_the_row_end_and_put_ascii_keeps_its_contract() {
    let mut g = grid(4);
    assert_eq!(
        g.put_printable(0, 2, Printable::prefix_of(b"abcdef"), ST, CellAttrs::NONE),
        2
    );
    assert_eq!(g.put_ascii(1, 3, b"xyz\x01q", ST, CellAttrs::NONE), 1);
    assert_eq!(g.put_ascii(1, 0, b"\x01abc", ST, CellAttrs::NONE), 0);
    assert_eq!(g.put_ascii(1, 9, b"abc", ST, CellAttrs::NONE), 0);
    assert_eq!(g.put_ascii(2, 0, b"ab\xC3\xA9", ST, CellAttrs::NONE), 2);
}

mod mixed {
    use super::*;
    use proptest::prelude::*;
    use tililix_engine::storage::{PutOutcome, Wide};

    /// Widths of `text`, as the printer measures them (1 up to U+00FF, else the table's).
    fn widths(text: &str) -> Vec<u8> {
        text.chars()
            .map(|c| {
                if u32::from(c) <= 0xFF {
                    1
                } else {
                    tililix_engine::unicode::props(u32::from(c)).cell_width()
                }
            })
            .collect()
    }

    #[test]
    fn a_mixed_run_over_a_wide_tail_and_a_wide_head_blanks_the_orphans_at_both_ends() {
        // Key mutations: `put_mixed_run` skips the pair check at its first cell; at its last cell.
        let mut g = grid(12);
        wide_at(&mut g, 0, 2, '世');
        wide_at(&mut g, 0, 5, '界');
        let t = "世a";
        assert_eq!(g.put_mixed_run(0, 3, t, &widths(t), ST, CellAttrs::NONE), 2);
        assert_eq!(
            g.cell(0, 2).content().bits(),
            0,
            "the old head at 2 lost its tail at 3"
        );
        assert_eq!(g.cell(0, 3).scalar(), Some('世'));
        assert_eq!(g.cell(0, 4).wide(), Wide::SpacerTail);
        assert_eq!(g.cell(0, 5).scalar(), Some('a'));
        assert_eq!(
            g.cell(0, 6).content().bits(),
            0,
            "the old tail at 6 lost its head at 5"
        );
        let tables = Tables::new(TableBudgets::default(), 1);
        assert_eq!(g.validate(&tables), Ok(()));
    }

    #[test]
    fn a_mixed_run_writes_one_narrow_cell_and_two_wide_ones_and_stops_at_the_row_end() {
        let mut g = grid(7);
        let t = "世é界x";
        assert_eq!(g.put_mixed_run(0, 2, t, &widths(t), ST, CellAttrs::NONE), 3);
        assert_eq!(g.cell(0, 4).scalar(), Some('é'));
        assert_eq!(
            g.put_mixed_run(1, 6, "世", &[2], ST, CellAttrs::NONE),
            0,
            "a wide scalar needs two cells"
        );
        assert_eq!(g.put_mixed_run(1, 9, "a", &[1], ST, CellAttrs::NONE), 0);
        assert_eq!(g.put_mixed_run(1, 0, "", &[], ST, CellAttrs::NONE), 0);
    }

    #[test]
    fn a_mixed_run_with_a_width_other_than_one_or_two_writes_nothing() {
        // Key mutation: `put_mixed_run` trusts the caller's widths.
        for bad in [0u8, 3, 4, 200, u8::MAX] {
            for widths in [[bad, 1, 1], [1, bad, 1], [1, 1, bad]] {
                let mut g = grid(12);
                let before: Vec<_> = (0..12).map(|c| g.cell(0, c)).collect();
                let flags = g.row_flags(0);
                assert_eq!(
                    g.put_mixed_run(0, 2, "abc", &widths, ST, CellAttrs::NONE),
                    0,
                    "{widths:?}"
                );
                let after: Vec<_> = (0..12).map(|c| g.cell(0, c)).collect();
                assert_eq!(before, after, "{widths:?}");
                assert_eq!(g.row_flags(0), flags, "{widths:?}");
                let tables = Tables::new(TableBudgets::default(), 1);
                assert_eq!(g.validate(&tables), Ok(()));
            }
        }
        // Widths past the scalars of the text are never read.
        let mut g = grid(12);
        assert_eq!(
            g.put_mixed_run(0, 0, "ab", &[1, 1, 9], ST, CellAttrs::NONE),
            2
        );
    }

    proptest! {
        #[test]
        fn a_mixed_run_equals_one_put_per_scalar(
            cols in 4u16..14,
            col in 0u16..14,
            prefill in prop::collection::vec(
                (0u16..14, prop::sample::select(vec!['a', '世', 'é']), 1u8..3),
                0..8,
            ),
            text in prop::collection::vec(
                prop::sample::select(vec!['世', '界', '😀', 'a', 'z', 'é', '°']),
                1..8,
            ),
        ) {
            let col = col % cols;
            let build = || {
                let mut g = grid(cols);
                for &(c, ch, w) in &prefill {
                    let _ = g.put(0, c % cols, ch, w, ST, CellAttrs::NONE);
                }
                g
            };
            let text: String = text.into_iter().collect();
            let w = widths(&text);
            let (mut run, mut each) = (build(), build());
            let wrote = run.put_mixed_run(0, col, &text, &w, ST, CellAttrs::NONE);
            let (mut n, mut at) = (0u16, col);
            for (ch, &cw) in text.chars().zip(&w) {
                if each.put(0, at, ch, cw, ST, CellAttrs::NONE) != PutOutcome::Written {
                    break;
                }
                n += 1;
                at += u16::from(cw);
            }
            prop_assert_eq!(wrote, n);
            for c in 0..cols {
                prop_assert_eq!(run.cell(0, c), each.cell(0, c), "col {}", c);
            }
            prop_assert_eq!(run.row_flags(0), each.row_flags(0));
        }
    }
}
