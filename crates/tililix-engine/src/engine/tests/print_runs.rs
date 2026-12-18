//! Run writers and the per-scalar path against the scalar loop that defines them, over the whole screen: cells,
//! style ids, row flags (wrap, legacy width, Kitty placeholder), cursor, previous scalar and table figures. Key
//! mutations: the pre-check lets an extending scalar through after a lone one; a mixed run ignores a
//! non-qualifying scalar, the previous scalar, the legacy-width mark or the pair check at its last cell.

#![allow(
    clippy::disallowed_types,
    reason = "proptest's prop_oneof! builds a TupleUnion"
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "test code: indices and counts come from the generated input and are bounded by it"
)]

use super::Fx;
use crate::engine::modes::Mode;
use crate::engine::print::{print_one, print_text, repeat, RepBudget};
use crate::engine::rig::cell_text;
use crate::parser::{CharsetId, CharsetOp, GSlot};
use crate::storage::{CellAttrs, Color, ScreenKey, Semantic, Style, StyleId, Wide};
use proptest::prelude::*;
use std::fmt::Write as _;

/// Every cell, row flag (but `SIMPLE`, a hint the ASCII writer keeps and the scalar path drops), extent, cursor, pending wrap, previous scalar and table figure, as one string.
fn dump(fx: &Fx) -> String {
    dump_with(fx, false)
}

/// [`dump`] that keeps the `SIMPLE` row hint, on the rows that hold a scalar above U+007F, when `simple` is set.
fn dump_with(fx: &Fx, simple: bool) -> String {
    let screen = fx.screens.get(ScreenKey::Primary);
    let tables = fx.screens.tables();
    let grid = screen.grid();
    let mut out = String::new();
    for r in 0..fx.term.size.rows {
        let row = grid.row_at(r).expect("row");
        let keep = simple
            && row
                .cells()
                .iter()
                .any(|cell| cell_text(cell, tables).is_some_and(|t| !t.is_ascii()));
        let _ = write!(
            out,
            "{r}: {:?} ext={} |",
            if keep {
                row.flags()
            } else {
                row.flags().with_simple(false)
            },
            row.extent()
        );
        for cell in row.cells() {
            let _ = write!(
                out,
                " {:?}/{:?}/{:?}/{:?}",
                cell_text(cell, tables),
                cell.style(),
                cell.flags(),
                cell.wide()
            );
        }
        out.push('\n');
    }
    let _ = write!(
        out,
        "cursor {:?} prev {:?} tables {:?}",
        fx.cursor(),
        fx.term.previous_char,
        tables.usage()
    );
    out
}

#[derive(Clone, Debug)]
struct Setup {
    rows: u16,
    cols: u16,
    grapheme: bool,
    wrap: bool,
    insert: bool,
    dec_special: bool,
    margins: Option<(u16, u16)>,
    cursor: (u16, u16),
    pending: bool,
    prefill: Vec<(u16, u16, char, u8)>,
    styled: bool,
    /// DECSCA: the pen protects what it writes.
    protected: bool,
    /// OSC 133 mark on the pen: 0 none, 1 prompt, 2 input, 3 output.
    semantic: u8,
    /// An OSC 8 hyperlink is open on the pen.
    link: bool,
    /// The prefilled cells carry a style of their own, so a write over them changes the row's text style.
    styled_prefill: bool,
}

fn build(s: &Setup) -> Fx {
    let mut fx = Fx::new(s.rows, s.cols);
    fx.term.modes.set(Mode::GraphemeCluster, s.grapheme);
    fx.term.modes.set(Mode::Wraparound, s.wrap);
    fx.term.modes.set(Mode::Insert, s.insert);
    if s.dec_special {
        let st = fx.term.screen_state_mut();
        st.charsets.apply(CharsetOp::Designate {
            slot: GSlot::G0,
            set: CharsetId::DecSpecial,
        });
    }
    let prefill_style = if s.styled_prefill {
        fx.screens.tables_mut().intern_style(Style {
            fg: Color::Palette(1),
            ..Style::default()
        })
    } else {
        StyleId::DEFAULT
    };
    for &(r, c, ch, w) in &s.prefill {
        let grid = fx.screens.get_mut(ScreenKey::Primary).grid_mut();
        let _ = grid.put(
            r % s.rows,
            c % s.cols,
            ch,
            w,
            prefill_style,
            CellAttrs::NONE,
        );
    }
    if let Some((l, r)) = s.margins {
        let l = l.min(s.cols - 2);
        fx.margins(0, s.rows - 1, l, r.clamp(l + 1, s.cols - 1));
    }
    {
        let pen = &mut fx.term.screen_state_mut().pen;
        pen.protected = s.protected;
        pen.semantic = [
            Semantic::None,
            Semantic::Prompt,
            Semantic::Input,
            Semantic::Output,
        ][usize::from(s.semantic % 4)];
        if s.link {
            pen.style
                .set_link(fx.screens.tables_mut(), None, "https://example.test/a");
        }
    }
    if s.styled {
        fx.term
            .screen_state_mut()
            .pen
            .style
            .set(|st| st.attrs = st.attrs.with_bold(true));
    }
    // A pending wrap only exists at the last usable column.
    let col = if s.pending {
        fx.term.region.right
    } else {
        s.cursor.1 % s.cols
    };
    fx.at(s.cursor.0 % s.rows, col);
    fx.term.screen_state_mut().cursor.pending_wrap = s.pending;
    fx
}

fn same(setup: &Setup, text: &str) {
    let (mut run, mut each) = (build(setup), build(setup));
    run.run(|cx| print_text(cx, text));
    for c in text.chars() {
        each.run(|cx| print_one(cx, c));
    }
    assert_eq!(dump(&run), dump(&each), "{setup:?} {text:?}");
    if !text.is_ascii() {
        // A row holding non-ASCII text has lost the hint, by run or by scalar.
        assert_eq!(
            dump_with(&run, true),
            dump_with(&each, true),
            "SIMPLE: {setup:?} {text:?}"
        );
    }
    run.ok();
    each.ok();
}

/// ASCII, Latin-1, CJK, emoji, Hangul L/V/T/LV, marks, Prepend, regional indicators, ZWJ, selectors, the Kitty
/// placeholder, the replacement character, a full-width letter, and the narrow set the row writer takes (box
/// drawing, NBSP, Latin Extended-A, punctuation, an arrow) with a soft hyphen.
const ALPHABET: [char; 31] = [
    'a',
    'Z',
    ' ',
    '~',
    '\u{e9}',
    '\u{b0}',
    '\u{4E16}',
    '\u{754C}',
    '\u{1F600}',
    '\u{1100}',
    '\u{1161}',
    '\u{11A8}',
    '\u{AC00}',
    '\u{301}',
    '\u{600}',
    '\u{1F1E6}',
    '\u{200D}',
    '\u{FE0F}',
    '\u{10EEEE}',
    '\u{FFFD}',
    '\u{1F468}',
    '\u{FF21}',
    '\u{AC01}',
    '\u{FE0E}',
    '\u{2500}',
    '\u{2502}',
    '\u{a0}',
    '\u{ad}',
    '\u{153}',
    '\u{2022}',
    '\u{2192}',
];

fn setup() -> impl Strategy<Value = Setup> {
    (
        (2u16..5, 2u16..13),
        (
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
        ),
        prop::option::of((0u16..6, 1u16..13)),
        (0u16..6, 0u16..14, any::<bool>()),
        (any::<bool>(), 0u8..4, any::<bool>(), any::<bool>()),
        prop::collection::vec(
            (
                0u16..6,
                0u16..14,
                prop::sample::select(vec!['a', '\u{4E16}', '\u{e9}']),
                1u8..3,
            ),
            0..6,
        ),
    )
        .prop_map(
            |(
                (rows, cols),
                (grapheme, wrap, insert, dec_special, styled),
                margins,
                cursor,
                (protected, semantic, link, styled_prefill),
                prefill,
            )| {
                Setup {
                    rows,
                    cols,
                    grapheme,
                    wrap,
                    // Rare: IRM and a charset take the scalar path, which the fixed tests below cover.
                    insert: insert && cols % 7 == 0,
                    dec_special: dec_special && cols % 7 == 1,
                    margins,
                    cursor: (cursor.0, cursor.1),
                    pending: cursor.2,
                    prefill,
                    styled,
                    protected,
                    semantic,
                    link,
                    styled_prefill,
                }
            },
        )
}

fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(prop::sample::select(ALPHABET.to_vec()), 0..40)
        .prop_map(|v| v.into_iter().collect())
}

/// [`same`] for text arriving in two pieces, the second with no predecessor but the grid.
fn same_in_pieces(setup: &Setup, first: &str, second: &str) {
    let (mut run, mut each) = (build(setup), build(setup));
    for piece in [first, second] {
        run.run(|cx| print_text(cx, piece));
        for c in piece.chars() {
            each.run(|cx| print_one(cx, c));
        }
    }
    assert_eq!(dump(&run), dump(&each), "{setup:?} {first:?} {second:?}");
    run.ok();
}

#[test]
fn a_piece_that_starts_with_a_narrow_run_reads_its_predecessor_from_the_grid() {
    // Key mutation: the cell behind the cursor is taken as joinless when it is a Prepend or ends a cluster.
    let g = Setup {
        rows: 3,
        cols: 6,
        ..base_setup()
    };
    for first in [
        "",
        "a",
        "\u{600}",
        "\u{2502}",
        "e\u{301}",
        "\u{4E16}",
        "\u{4E16}\u{4E16}\u{4E16}",
        "abcdef",
        "abcde\u{600}",
        "\u{1F468}\u{200D}",
    ] {
        for second in [
            "\u{2502}\u{2502}\u{2502}",
            "\u{2192}\u{e9}",
            "\u{2502}\u{301}",
            // Joins after a ZWJ only: the cluster's first scalar as predecessor would break before it.
            "\u{25B6}\u{25B6}",
        ] {
            for wrap in [true, false] {
                let g = Setup { wrap, ..g.clone() };
                same_in_pieces(&g, first, second);
                same_in_pieces(
                    &Setup {
                        cursor: (1, 3),
                        ..g
                    },
                    first,
                    second,
                );
            }
        }
    }
}

proptest! {
    #[test]
    fn two_pieces_equal_the_print_one_loop(s in setup(), first in text(), second in text()) {
        same_in_pieces(&s, &first, &second);
    }

    #[test]
    fn print_text_equals_the_print_one_loop_on_random_text_modes_margins_and_cursors(
        s in setup(),
        t in text(),
    ) {
        same(&s, &t);
    }
}

fn base_setup() -> Setup {
    Setup {
        rows: 3,
        cols: 7,
        grapheme: true,
        wrap: true,
        insert: false,
        dec_special: false,
        margins: None,
        cursor: (0, 0),
        pending: false,
        prefill: vec![],
        styled: false,
        protected: false,
        semantic: 0,
        link: false,
        styled_prefill: false,
    }
}

#[test]
fn insert_mode_and_a_dec_charset_take_the_scalar_path_and_still_agree() {
    let base = Setup {
        cols: 8,
        insert: true,
        cursor: (0, 2),
        ..base_setup()
    };
    same(&base, "ab\u{4E16}c");
    same(
        &Setup {
            insert: false,
            dec_special: true,
            ..base
        },
        "jklm\u{4E16}",
    );
}

#[test]
fn a_narrow_run_stops_wraps_and_breaks_wide_pairs_as_the_scalar_loop_does() {
    // Key mutations: the run joins past a Prepend; a wrapped segment keeps the first row's cursor; the pair
    // left of the run or right of it survives; a mark after the run finds no predecessor.
    for text in [
        "\u{2502}\u{a0}\u{a0} \u{251c}\u{2500}\u{2500} name",
        "\u{256d}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{256e}",
        "gar\u{e7}on \u{e0} c\u{153}ur, d\u{e9}j\u{e0} vu",
        "\u{2502}\u{301}\u{2502}",
        "\u{600}\u{2502}\u{2502}",
        "\u{2502}\u{2502}\u{4E16}\u{2502}\u{1F600}\u{2502}",
        "\u{2022} one \u{2192} two\u{2026}",
        // A lone narrow scalar before one outside the set: the mixed run takes both.
        "\u{e9}\u{20AC} \u{e9}\u{4E16}\u{e9}\u{301}\u{20AC}",
    ] {
        for grapheme in [true, false] {
            for wrap in [true, false] {
                for cursor in [(0, 0), (1, 5), (1, 6), (2, 6)] {
                    for margins in [None, Some((2, 4))] {
                        let g = Setup {
                            grapheme,
                            wrap,
                            cursor,
                            margins,
                            prefill: vec![(0, 1, '\u{4E16}', 2), (1, 5, '\u{4E16}', 2), (2, 0, '\u{4E16}', 2)],
                            ..base_setup()
                        };
                        same(&g, text);
                        same(&Setup { pending: true, ..g }, text);
                    }
                }
            }
        }
    }
}

#[test]
fn a_cjk_scalar_after_a_prepend_joins_and_after_ascii_does_not() {
    let g = Setup {
        rows: 2,
        cols: 8,
        ..base_setup()
    };
    same(&g, "\u{600}\u{4E16}");
    same(&g, "a\u{4E16}\u{754C}");
    same(&g, "\u{1100}\u{AC00}\u{11A8}");
    same(&g, "\u{1F1E6}\u{1F1E6}\u{1F1E6}");
}

#[test]
fn a_stored_scalar_is_the_predecessor_only_while_it_stands_alone() {
    // Key mutation: the predecessor after a joined mark is still taken as the lone scalar.
    let g = Setup {
        rows: 2,
        cols: 10,
        ..base_setup()
    };
    same(&g, "e\u{301}\u{4E16}\u{301}\u{1F468}\u{200D}\u{1F469}x");
    // The run and the loop share the predecessor rule, so also pin the outcome: the joiner leaves no lone
    // scalar behind, and the second emoji joins the first into one wide cell.
    let mut fx = Fx::new(2, 10);
    fx.term.modes.set(Mode::GraphemeCluster, true);
    fx.run(|cx| print_text(cx, "\u{1F468}\u{200D}\u{1F469}x"));
    assert_eq!(fx.term.screen_state().cursor.col, 3);
    fx.ok();
}

#[test]
fn a_style_change_between_ascii_runs_on_a_simple_row_and_a_wide_scalar_then_a_narrow_write() {
    let mut fx = Fx::new(3, 10);
    fx.run(|cx| print_text(cx, "ab"));
    fx.term
        .screen_state_mut()
        .pen
        .style
        .set(|st| st.attrs = st.attrs.with_bold(true));
    fx.run(|cx| print_text(cx, "cd\u{4E16}"));
    fx.at(0, 8);
    fx.run(|cx| print_text(cx, "xy"));
    assert_eq!(fx.text(0), "abcd\u{4E16}  xy");
    assert_eq!(
        fx.screens.get(ScreenKey::Primary).grid().cell(0, 4).wide(),
        Wide::Wide
    );
    fx.ok();
}

#[test]
fn a_mixed_run_stops_where_the_scalar_loop_would_take_another_path() {
    // Key mutations: the run does not stop at a non-qualifying scalar; the run does not set `previous_char`.
    let g = base_setup();
    for text in [
        "\u{4E16}\u{754C}\u{4E16}",
        "\u{4E16}\u{754C}\u{4E16}\u{754C}",
        "\u{4E16}a\u{754C}",
        "a\u{4E16}b\u{e9}\u{754C}c",
        "\u{4E16}\u{10EEEE}\u{754C}",
        "\u{4E16}\u{301}\u{754C}",
        "\u{4E16}\u{600}\u{754C}",
        "\u{4E16}\u{4E16}\u{4E16}\u{1F600}x\u{FF21}",
        "\u{4E16}\u{FE0F}\u{4E16}",
        "\u{4E16}abcdefg\u{754C}",
        "\u{4E16}abcdefgh\u{754C}",
        "\u{4E16}abcdefghi\u{754C}",
        "\u{4E16}abcdef",
        "\u{4E16}abcdefg",
        "\u{4E16}abcdefgh",
        "\u{4E16}a\u{754C}bcdefghi",
        "\u{4E16}\u{4E16}\u{4E16}\u{4E16}\u{4E16}\u{4E16}abcdefg",
        "\u{e9}\u{b0}\u{4E16}\u{e9}",
        "\u{1F600}\u{1F600}\u{1F600}\u{1F600}",
        "\u{1100}\u{1161}\u{11A8}\u{AC00}\u{AC01}",
        "\u{4E16}\u{FFFD}\u{4E16}",
    ] {
        for grapheme in [true, false] {
            let g = Setup {
                grapheme,
                ..g.clone()
            };
            same(&g, text);
            same(
                &Setup {
                    wrap: false,
                    ..g.clone()
                },
                text,
            );
            same(
                &Setup {
                    cursor: (1, 6),
                    ..g.clone()
                },
                text,
            );
            same(
                &Setup {
                    cursor: (1, 5),
                    ..g.clone()
                },
                text,
            );
            same(
                &Setup {
                    cursor: (1, 5),
                    pending: true,
                    ..g.clone()
                },
                text,
            );
            same(
                &Setup {
                    cursor: (1, 1),
                    ..g.clone()
                },
                text,
            );
            same(
                &Setup {
                    margins: Some((2, 4)),
                    cursor: (0, 2),
                    ..g.clone()
                },
                text,
            );
            same(
                &Setup {
                    margins: Some((2, 3)),
                    cursor: (0, 3),
                    ..g.clone()
                },
                text,
            );
            same(
                &Setup {
                    margins: Some((3, 3)),
                    cursor: (0, 3),
                    ..g.clone()
                },
                text,
            );
            same(
                &Setup {
                    styled: true,
                    ..g.clone()
                },
                text,
            );
            same(
                &Setup {
                    prefill: vec![(1, 0, '\u{4E16}', 2), (0, 3, '\u{4E16}', 2)],
                    cursor: (1, 1),
                    ..g.clone()
                },
                text,
            );
        }
    }
}

#[test]
fn the_legacy_width_flag_is_set_once_per_segment_when_a_scalar_above_latin_one_is_inside() {
    // Key mutation: the flag is set only for the first scalar of the segment.
    let off = Setup {
        grapheme: false,
        ..base_setup()
    };
    same(&off, "ab\u{e9}\u{4E16}");
    same(&off, "ab\u{e9}\u{b0}");
    same(&off, "a\u{e9}\u{754C}\u{e9}");
    let mut fx = build(&off);
    fx.run(|cx| print_text(cx, "a\u{e9}\u{754C}"));
    assert!(fx
        .screens
        .get(ScreenKey::Primary)
        .grid()
        .row_at(0)
        .expect("row")
        .flags()
        .legacy_width());
    let mut latin = build(&off);
    latin.run(|cx| print_text(cx, "a\u{e9}\u{b0}"));
    assert!(!latin
        .screens
        .get(ScreenKey::Primary)
        .grid()
        .row_at(0)
        .expect("row")
        .flags()
        .legacy_width());
}

#[test]
fn the_kitty_placeholder_row_flag_survives_a_run_around_it() {
    let g = base_setup();
    same(&g, "\u{4E16}\u{10EEEE}\u{754C}");
    same(
        &Setup {
            grapheme: false,
            ..g
        },
        "\u{4E16}\u{10EEEE}\u{754C}",
    );
}

proptest! {
    #[test]
    fn a_mixed_text_equals_the_print_one_loop_with_clusters_on_and_off(
        s in setup(),
        t in prop::collection::vec(prop_oneof![
            4 => prop::sample::select(vec!['a', 'z', ' ', '~']),
            3 => prop::sample::select(vec!['\u{4E16}', '\u{754C}', '\u{FF21}', '\u{AC00}']),
            3 => prop::sample::select(vec!['\u{1F600}', '\u{1F468}', '\u{1F1E6}']),
            1 => prop::sample::select(vec!['\u{e9}', '\u{b0}']),
            1 => prop::sample::select(vec!['\u{301}', '\u{200D}', '\u{FE0F}', '\u{600}', '\u{10EEEE}']),
        ], 0..40),
        grapheme in any::<bool>(),
    ) {
        let t: String = t.into_iter().collect();
        same(&Setup { grapheme, ..s }, &t);
    }
}

/// A long text of wide scalars with short ASCII spans between them: one run on a wide row, with no cut to hand off at.
fn long_mixed(parts: &[(char, usize)]) -> String {
    let mut out = String::new();
    for &(c, n) in parts {
        out.extend(std::iter::repeat_n(c, n));
    }
    out
}

#[test]
fn a_long_mixed_run_with_ascii_spans_between_wide_scalars_writes_every_scalar_once() {
    // Key mutation: a run loses or repeats a scalar at an ASCII span inside it.
    for wide_before in [1, 64, 130] {
        for grapheme in [true, false] {
            let g = Setup {
                rows: 3,
                cols: 200,
                grapheme,
                ..base_setup()
            };
            let text = long_mixed(&[
                ('\u{4E16}', wide_before),
                ('a', 7),
                ('\u{754C}', 5),
                ('b', 3),
            ]);
            same(&g, &text);
            let text = long_mixed(&[('\u{e9}', wide_before), ('a', 7), ('\u{754C}', 70)]);
            same(&g, &text);
        }
    }
}

proptest! {
    #[test]
    fn a_long_mixed_text_equals_the_print_one_loop_on_wide_rows(
        cols in 66u16..150,
        col in 0u16..150,
        grapheme in any::<bool>(),
        parts in prop::collection::vec(prop_oneof![
            4 => prop::sample::select(vec!['\u{4E16}', '\u{754C}', '\u{FF21}', '\u{1F600}']).prop_map(String::from),
            3 => prop::collection::vec(prop::sample::select(vec!['a', 'z', ' ', '~']), 1..8)
                .prop_map(|v| v.into_iter().collect::<String>()),
            1 => prop::sample::select(vec!['\u{e9}', '\u{b0}']).prop_map(String::from),
        ], 30..80),
    ) {
        let t: String = parts.concat();
        let g = Setup { cols, grapheme, cursor: (0, col % cols), ..base_setup() };
        same(&g, &t);
    }
}

#[test]
fn rep_after_a_mixed_run_repeats_its_last_scalar_within_the_budget() {
    let mut fx = Fx::new(3, 8);
    fx.term.modes.set(Mode::GraphemeCluster, true);
    // After a lone `a` two wide scalars follow: a run of their own, which must record its last scalar.
    fx.run(|cx| print_text(cx, "a\u{4E16}\u{754C}"));
    assert_eq!(fx.term.previous_char, Some('\u{754C}'));
    let mut budget = RepBudget::new(4);
    fx.run(|cx| repeat(cx, &mut budget, 60_000));
    assert_eq!(budget.remaining(), 0);
    fx.ok();
}

#[test]
fn a_stale_spacer_head_above_is_released_by_a_run_like_by_the_scalar_loop() {
    // Key mutation: the run skips `release_stale_head` at the second cell, or calls it for a cell it never writes.
    for grapheme in [true, false] {
        for second in ["ab\u{4E16}", "\u{4E16}a", "a\u{4E16}b", "\u{e9}\u{4E16}"] {
            let g = Setup {
                grapheme,
                ..base_setup()
            };
            let prepare = || {
                let mut fx = build(&g);
                // Six columns, then a wide scalar at the last one: a spacer head ends row 0 and the wide
                // scalar starts row 1.
                fx.run(|cx| print_text(cx, "abcdef\u{4E16}"));
                fx
            };
            let (mut run, mut each) = (prepare(), prepare());
            run.at(1, 0);
            each.at(1, 0);
            run.run(|cx| print_text(cx, second));
            for c in second.chars() {
                each.run(|cx| print_one(cx, c));
            }
            assert_eq!(dump(&run), dump(&each), "{grapheme} {second:?}");
            run.ok();
        }
    }
}

#[test]
fn a_narrow_ascii_write_at_column_zero_releases_the_head_above_and_a_row_without_a_head_is_left_alone(
) {
    // Key mutation: `release_stale_head` skips the check when the flag of the row above is set.
    for text in ["ab", "x", "abcdef"] {
        let prepare = || {
            let mut fx = build(&base_setup());
            fx.run(|cx| print_text(cx, "abcdef\u{4E16}"));
            fx
        };
        let (mut run, mut each) = (prepare(), prepare());
        assert!(run
            .screens
            .get(ScreenKey::Primary)
            .grid()
            .raw_row_flags(0)
            .has_spacer_head());
        run.at(1, 0);
        each.at(1, 0);
        run.run(|cx| print_text(cx, text));
        for c in text.chars() {
            each.run(|cx| print_one(cx, c));
        }
        assert_eq!(dump(&run), dump(&each), "{text:?}");
        let head = run.screens.get(ScreenKey::Primary).grid().cell(0, 5).wide();
        assert_eq!(
            head,
            Wide::Narrow,
            "the head is a narrow blank now: {text:?}"
        );
        // Row 2 has a line above (row 1) that never held a head: nothing to release, nothing changes.
        run.at(2, 0);
        each.at(2, 0);
        run.run(|cx| print_text(cx, text));
        for c in text.chars() {
            each.run(|cx| print_one(cx, c));
        }
        assert_eq!(dump(&run), dump(&each), "no head: {text:?}");
        run.ok();
    }
}

#[test]
fn a_flood_where_every_other_scalar_disqualifies_does_constant_work_per_scalar() {
    // Key mutation: the wide run does not stop at a non-qualifying scalar (it re-measures from the start).
    // Hard bound: the qualifier is asked at most twice per scalar (once by the run, once by the scalar path).
    let text: String = "世\u{10EEEE}".repeat(5_000);
    for clusters in [false, true] {
        let mut fx = Fx::new(24, 80);
        if clusters {
            fx.term.modes.set(Mode::GraphemeCluster, true);
        }
        crate::engine::print::MEMBER_CALLS.with(|c| c.set(0));
        fx.run(|cx| print_text(cx, &text));
        let calls = crate::engine::print::MEMBER_CALLS.with(std::cell::Cell::get);
        assert!(
            calls <= 2 * 10_000,
            "{calls} qualifier calls for 10000 scalars, clusters {clusters}"
        );
    }
}

#[test]
fn a_wide_scalar_at_the_last_column_of_every_row_falls_to_the_scalar_path_and_agrees() {
    // Key mutation: the run writes a wide scalar that does not fit and clips it.
    same(&base_setup(), &format!("{}世ab", "x".repeat(79)).repeat(40));
}

fn clustered_setup() -> Setup {
    Setup {
        rows: 2,
        cols: 12,
        grapheme: true,
        ..base_setup()
    }
}

#[test]
fn a_combining_flood_past_the_cap_costs_no_table_work() {
    let mut fx = build(&Setup {
        cols: 10,
        ..clustered_setup()
    });
    let flood: String = std::iter::once('e')
        .chain(std::iter::repeat_n('\u{301}', 100))
        .collect();
    fx.run(|cx| print_text(cx, &flood));
    let flat = fx.screens.tables().usage();
    fx.run(|cx| print_text(cx, &"\u{301}".repeat(500)));
    let after = fx.screens.tables().usage();
    assert_eq!(
        (after.misses_since_sweep, after.cluster_entries),
        (flat.misses_since_sweep, flat.cluster_entries),
        "marks past the 64-mark cap are dropped by the scan before any table call"
    );
    assert_eq!(fx.text(0).chars().count(), 65, "a base and 64 marks");
    fx.ok();
}

/// A scan memo for the cell at (0, 0) that describes `lead` alone, planted with the given epoch shift.
fn plant_memo(fx: &mut Fx, lead: &str, epoch_shift: u64) {
    use crate::engine::state::ClusterMemo;
    use crate::unicode::{ClusterLimits, ClusterScan};
    let index = fx
        .screens
        .get(ScreenKey::Primary)
        .grid()
        .cell(0, 0)
        .cluster_index()
        .expect("a cluster");
    let limits = ClusterLimits {
        max_scalars: 65,
        max_bytes: 260,
    };
    let mut chars = lead.chars();
    let mut scan = ClusterScan::start(u32::from(chars.next().expect("a lead")), limits);
    for c in chars {
        scan.absorb(u32::from(c));
    }
    fx.term.scratch.cluster_scan = Some(ClusterMemo {
        index,
        epoch: fx.screens.tables().epoch().wrapping_add(epoch_shift),
        scan,
    });
}

#[test]
fn a_memo_from_another_epoch_is_not_used_for_the_same_index() {
    // Key mutation: `replay` ignores the memo's epoch. The planted scan (a Hangul L in 3 bytes, as long as
    // `e` plus a mark) would let a V join; the replayed cell `e` + mark makes it break.
    let g = clustered_setup();
    let (mut a, mut b) = (build(&g), build(&g));
    for fx in [&mut a, &mut b] {
        fx.run(|cx| print_text(cx, "e\u{301}"));
    }
    plant_memo(&mut a, "\u{1100}", 1);
    a.run(|cx| print_text(cx, "\u{1161}"));
    b.run(|cx| print_text(cx, "\u{1161}"));
    assert_eq!(dump(&a), dump(&b));
}

#[test]
fn a_memo_whose_text_length_differs_is_replayed_not_reused() {
    // Key mutation: `replay` drops the byte-length guard. Same index and epoch, but the planted scan covers
    // more text than the cell holds, as a refused extension leaves it.
    let g = clustered_setup();
    let (mut a, mut b) = (build(&g), build(&g));
    for fx in [&mut a, &mut b] {
        fx.run(|cx| print_text(cx, "e\u{301}"));
    }
    plant_memo(&mut a, "\u{1100}\u{1161}", 0);
    a.run(|cx| print_text(cx, "\u{11A8}"));
    b.run(|cx| print_text(cx, "\u{11A8}"));
    assert_eq!(dump(&a), dump(&b));
}

#[test]
fn the_same_cluster_built_by_extension_and_by_whole_text_gives_the_same_cell() {
    let g = clustered_setup();
    let (mut a, mut b) = (build(&g), build(&g));
    a.run(|cx| print_text(cx, "e\u{301}\u{302}x"));
    b.run(|cx| {
        let _ = cx.screen.grid_mut().put_cluster(
            &mut *cx.tables,
            0,
            0,
            "e\u{301}\u{302}",
            1,
            crate::storage::StyleId::DEFAULT,
            crate::storage::CellAttrs::NONE,
        );
    });
    assert_eq!(a.text(0), "e\u{301}\u{302}x");
    // The extension path interned the intermediate cluster too, so indices differ; the text must not.
    let text = |fx: &Fx| {
        let cell = fx.screens.get(ScreenKey::Primary).grid().cell(0, 0);
        let index = cell.cluster_index().expect("a cluster");
        fx.screens.tables().cluster(index).to_owned()
    };
    assert_eq!(text(&a), text(&b));
}
