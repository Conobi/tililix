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
    use tililix_engine::storage::{MixedRun, PutOutcome, Wide};

    /// The width of `c` as the printer measures it (1 up to U+00FF, else the table's).
    fn width(c: char, _after: &str) -> Option<u8> {
        Some(if u32::from(c) <= 0xFF {
            1
        } else {
            tililix_engine::unicode::props(u32::from(c)).cell_width()
        })
    }

    #[test]
    fn a_mixed_run_over_a_wide_tail_and_a_wide_head_blanks_the_orphans_at_both_ends() {
        // Key mutations: `put_mixed_run` skips the pair check at its first cell; at its last cell.
        let mut g = grid(12);
        wide_at(&mut g, 0, 2, '世');
        wide_at(&mut g, 0, 5, '界');
        let t = "世a";
        assert_eq!(
            g.put_mixed_run(0, 3, u16::MAX, t, ST, CellAttrs::NONE, width)
                .scalars,
            2
        );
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
        assert_eq!(
            g.put_mixed_run(0, 2, u16::MAX, t, ST, CellAttrs::NONE, width)
                .scalars,
            3
        );
        assert_eq!(g.cell(0, 4).scalar(), Some('é'));
        assert_eq!(
            g.put_mixed_run(1, 6, u16::MAX, "世", ST, CellAttrs::NONE, width),
            MixedRun::default(),
            "a wide scalar needs two cells"
        );
        assert_eq!(
            g.put_mixed_run(1, 9, u16::MAX, "a", ST, CellAttrs::NONE, width),
            MixedRun::default()
        );
        assert_eq!(
            g.put_mixed_run(1, 0, u16::MAX, "", ST, CellAttrs::NONE, width),
            MixedRun::default()
        );
    }

    /// Widths of `text` by the same table.
    fn widths_of(text: &str) -> Vec<u8> {
        text.chars().filter_map(|c| width(c, "")).collect()
    }

    #[test]
    fn a_run_stops_at_a_refused_scalar_and_keeps_what_it_wrote() {
        // Key mutation: the run rolls back, or goes on past a refusal.
        for bad in [None, Some(0u8), Some(3), Some(200), Some(u8::MAX)] {
            for at in 0..3usize {
                let mut g = grid(12);
                let mut seen = 0;
                let run = g.put_mixed_run(0, 2, u16::MAX, "abc", ST, CellAttrs::NONE, |_, _| {
                    seen += 1;
                    if seen == at + 1 {
                        bad
                    } else {
                        Some(1)
                    }
                });
                assert_eq!(usize::from(run.scalars), at, "{bad:?} at {at}");
                assert_eq!((usize::from(run.cells), run.bytes), (at, at));
                assert_eq!(g.cell(0, 2).scalar(), (at > 0).then_some('a'));
                assert_eq!(
                    g.cell(0, 2 + at as u16).content().bits(),
                    0,
                    "nothing after the refusal"
                );
                let tables = Tables::new(TableBudgets::default(), 1);
                assert_eq!(g.validate(&tables), Ok(()));
            }
        }
        let mut g = grid(12);
        let flags = g.hint_flags(0);
        let run = g.put_mixed_run(0, 2, u16::MAX, "abc", ST, CellAttrs::NONE, |_, _| None);
        assert_eq!(run, MixedRun::default());
        assert_eq!(
            g.hint_flags(0),
            flags,
            "a run that writes nothing changes no flag"
        );
    }

    #[test]
    fn a_run_longer_than_any_old_cap_is_one_call_and_sees_the_text_after_each_scalar() {
        let mut g = Grid::new(Size { rows: 1, cols: 400 }).expect("size");
        let text: String = "世é".repeat(100);
        let mut tails = Vec::new();
        let run = g.put_mixed_run(0, 0, u16::MAX, &text, ST, CellAttrs::NONE, |c, after| {
            tails.push(after.len());
            width(c, after)
        });
        assert_eq!(run.scalars, 200);
        assert_eq!((run.cells, run.bytes), (300, text.len()));
        assert!(tails.windows(2).all(|w| w[0] > w[1]) && tails.last() == Some(&0));
    }

    #[test]
    fn a_run_never_passes_its_last_column() {
        // Key mutation: the run ignores the margin and fills to the row end.
        let mut g = grid(12);
        let run = g.put_mixed_run(0, 2, 5, "世世世", ST, CellAttrs::NONE, width);
        assert_eq!(
            (run.scalars, run.cells),
            (2, 4),
            "columns 2..=5 hold two wide scalars"
        );
        assert_eq!(g.cell(0, 6).content().bits(), 0);
        let run = g.put_mixed_run(1, 2, 4, "世世", ST, CellAttrs::NONE, width);
        assert_eq!(
            (run.scalars, run.cells),
            (1, 2),
            "a wide scalar needs two columns before the margin"
        );
    }

    #[test]
    fn a_wide_head_the_run_overwrites_at_its_last_cell_blanks_the_tail_after_it() {
        // Key mutation: the right-edge pair check is dropped.
        let mut g = grid(12);
        wide_at(&mut g, 0, 5, '界');
        let run = g.put_mixed_run(0, 3, u16::MAX, "ab\u{e9}", ST, CellAttrs::NONE, width);
        assert_eq!(run.scalars, 3);
        assert_eq!(g.cell(0, 6).content().bits(), 0);
        let tables = Tables::new(TableBudgets::default(), 1);
        assert_eq!(g.validate(&tables), Ok(()));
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
                        let (mut run, mut each) = (build(), build());
            let w = widths_of(&text);
            let wrote = run.put_mixed_run(0, col, u16::MAX, &text, ST, CellAttrs::NONE, width).scalars;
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
            prop_assert_eq!(run.hint_flags(0), each.hint_flags(0));
        }
    }
}

#[test]
fn a_run_over_a_row_without_wide_cells_skips_the_pair_checks_and_one_with_a_pair_still_breaks_it() {
    // Key mutation: the pair check is skipped when `has_wide` is set.
    let mut t = Tables::new(TableBudgets::default(), 1);
    for start in [2_u16, 4] {
        let mut g = grid(10);
        wide_at(&mut g, 0, 3, '世');
        assert!(g.hint_flags(0).has_wide());
        assert_eq!(
            g.put_printable(
                0,
                start,
                Printable::prefix_of(b"abcdef"),
                ST,
                CellAttrs::NONE
            ),
            6
        );
        assert_eq!(g.validate(&t), Ok(()), "start {start}");
        for c in 3..5 {
            assert_ne!(
                g.cell(0, c).wide(),
                tililix_engine::storage::Wide::SpacerTail
            );
        }
    }
    let mut g = grid(10);
    let _ = g.put_printable(1, 0, Printable::prefix_of(b"abcdef"), ST, CellAttrs::NONE);
    let _ = g.put_printable(1, 2, Printable::prefix_of(b"xyz"), ST, CellAttrs::NONE);
    assert!(
        !g.hint_flags(1).has_wide(),
        "an ASCII-only row never gains the hint"
    );
    assert_eq!(g.validate(&t), Ok(()));
    let _ = &mut t;
}
