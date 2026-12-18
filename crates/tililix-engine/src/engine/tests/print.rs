//! The printer. Key mutations: `wrap` set at a margin; pending wrap off by one; the wide-at-edge spacer head
//! missing; the fast path diverging from `print_one`; IRM ignored.

use super::Fx;
use crate::engine::modes::Mode;
use crate::engine::print::{print_one, print_text, repeat, RepBudget};
use crate::parser::{CharsetId, CharsetOp, GSlot};
use crate::storage::{Content, ScreenKey, Wide};

pub(super) fn p(fx: &mut Fx, text: &str) {
    fx.run(|cx| print_text(cx, text));
}

fn cell_wide(fx: &Fx, row: u16, col: u16) -> Wide {
    fx.screens
        .get(ScreenKey::Primary)
        .grid()
        .cell(row, col)
        .wide()
}

fn history_len(fx: &mut Fx) -> u64 {
    let (screen, tables) = fx.screens.split_active();
    screen.settle(&*tables);
    screen.frozen().frozen_end().get() - screen.frozen().first_line().get()
}

#[test]
fn ascii_advances_the_cursor() {
    let mut fx = Fx::new(4, 6);
    p(&mut fx, "abc");
    assert_eq!(fx.text(0), "abc");
    assert_eq!(fx.cursor(), (0, 3, false));
    fx.ok();
}

#[test]
fn the_last_column_sets_pending_wrap_and_the_next_cell_wraps() {
    // Key mutation: `advance` reports pending one cell late.
    let mut fx = Fx::new(4, 6);
    p(&mut fx, "abcdef");
    assert_eq!(fx.cursor(), (0, 5, true));
    p(&mut fx, "g");
    assert_eq!(fx.rows()[..2], ["abcdef", "g"]);
    assert!(fx.wrapped(0));
    assert!(fx.continuation(1));
    assert_eq!(fx.cursor(), (1, 1, false));
    fx.ok();
}

#[test]
fn without_autowrap_the_last_cell_is_overwritten() {
    let mut fx = Fx::new(4, 6);
    fx.term.modes.set(Mode::Wraparound, false);
    p(&mut fx, "abcdefg");
    assert_eq!(fx.text(0), "abcdeg");
    // libghostty keeps the pending flag at the last column even with autowrap off; the next cell consumes it.
    assert_eq!(fx.cursor(), (0, 5, true));
    assert!(!fx.wrapped(0));
}

#[test]
fn a_wrap_at_a_right_margin_is_a_hard_break() {
    // Key mutation: the `wrap` flag is set at a margin too.
    let mut fx = Fx::new(4, 6);
    fx.margins(0, 3, 0, 3);
    p(&mut fx, "abcde");
    assert_eq!(fx.rows()[..2], ["abcd", "e"]);
    assert!(!fx.wrapped(0));
    assert!(!fx.continuation(1));
    assert_eq!(fx.cursor(), (1, 1, false));
}

#[test]
fn printing_at_the_bottom_scrolls_into_history() {
    let mut fx = Fx::new(2, 4);
    p(&mut fx, "abcdefghi");
    assert_eq!(fx.rows(), ["efgh", "i"]);
    // The scrolled row is the head of the logical line still being printed: history counts finished
    // lines, so it is the open line, not a stored one.
    let (screen, tables) = fx.screens.split_active();
    screen.settle(&*tables);
    assert!(screen.frozen().has_open_line());
    assert_eq!(fx.cursor(), (1, 1, false));
    // Key mutation: the continuation flag is skipped when the wrap scrolls and the cursor row number stays.
    assert!(fx.continuation(1));
    fx.ok();
}

#[test]
fn a_wrap_continues_a_prompt_or_input_mark_unless_it_ends_at_the_line_end() {
    // Key mutation: the wrap marks only prompt pens (libghostty's index epilogue marks input pens too).
    use crate::storage::{RowPrompt, Semantic};
    for (semantic, clear_eol, want) in [
        (Semantic::Prompt, false, RowPrompt::Continuation),
        (Semantic::Prompt, true, RowPrompt::Continuation),
        (Semantic::Input, false, RowPrompt::Continuation),
        (Semantic::Input, true, RowPrompt::None),
        (Semantic::Output, false, RowPrompt::None),
    ] {
        let mut fx = Fx::new(3, 4);
        let pen = &mut fx.term.screen_state_mut().pen;
        pen.semantic = semantic;
        pen.semantic_clear_eol = clear_eol;
        p(&mut fx, "abcde");
        assert_eq!(fx.prompt(1), want, "{semantic:?} clear_eol {clear_eol}");
        assert_eq!(
            fx.term.screen_state().pen.semantic_clear_eol,
            clear_eol,
            "the wrap keeps the flag"
        );
    }
}

#[test]
fn a_wide_scalar_takes_two_cells_and_a_spacer_tail() {
    let mut fx = Fx::new(2, 6);
    p(&mut fx, "a世b");
    assert_eq!(fx.text(0), "a世b");
    assert_eq!(cell_wide(&fx, 0, 1), Wide::Wide);
    assert_eq!(cell_wide(&fx, 0, 2), Wide::SpacerTail);
    assert_eq!(fx.cursor(), (0, 4, false));
    fx.ok();
}

#[test]
fn wide_at_last_column_writes_spacer_head_and_wraps() {
    // Key mutation: the wide cell is written at the last column or the spacer head is missing.
    let mut fx = Fx::new(3, 4);
    p(&mut fx, "abc世");
    assert_eq!(cell_wide(&fx, 0, 3), Wide::SpacerHead);
    assert!(fx.wrapped(0));
    assert!(fx.continuation(1));
    assert_eq!(fx.text(1), "世");
    assert_eq!(fx.cursor(), (1, 2, false));
    fx.ok();
}

#[test]
fn wide_at_a_margin_blanks_the_cell_and_wraps_without_flags() {
    let mut fx = Fx::new(3, 6);
    fx.margins(0, 2, 0, 2);
    p(&mut fx, "ab世");
    assert_eq!(fx.text(0), "ab");
    assert!(!fx.wrapped(0));
    assert_eq!(fx.text(1), "世");
    assert_eq!(cell_wide(&fx, 0, 2), Wide::Narrow);
    fx.ok();
}

#[test]
fn a_wide_scalar_in_a_one_column_band_blanks_the_cell() {
    let mut fx = Fx::new(3, 4);
    fx.margins(0, 2, 1, 1);
    fx.at(0, 1);
    p(&mut fx, "世");
    assert_eq!(fx.text(0), "");
    assert!(!fx.wrapped(0));
    assert_eq!(fx.cursor(), (0, 1, true));
    fx.ok();
}

#[test]
fn wide_at_the_last_column_without_autowrap_is_dropped() {
    let mut fx = Fx::new(2, 4);
    fx.term.modes.set(Mode::Wraparound, false);
    p(&mut fx, "abc世");
    assert_eq!(fx.text(0), "abc");
    assert_eq!(fx.cursor(), (0, 3, false));
}

#[test]
fn insert_mode_shifts_the_row_right() {
    // Key mutation: IRM is ignored.
    let mut fx = Fx::new(2, 6);
    p(&mut fx, "abcd");
    fx.at(0, 1);
    fx.term.modes.set(Mode::Insert, true);
    p(&mut fx, "X");
    assert_eq!(fx.text(0), "aXbcd");
    p(&mut fx, "世");
    assert_eq!(fx.text(0), "aX世bc", "the last cell is pushed off the row");
    fx.ok();
}

#[test]
fn the_charset_maps_the_glyph_and_previous_char_keeps_the_scalar() {
    let mut fx = Fx::new(2, 6);
    fx.term
        .screen_state_mut()
        .charsets
        .apply(CharsetOp::Designate {
            slot: GSlot::G0,
            set: CharsetId::DecSpecial,
        });
    p(&mut fx, "qx");
    assert_eq!(fx.text(0), "\u{2500}\u{2502}");
    assert_eq!(fx.term.previous_char, Some('x'));
}

#[test]
fn writing_over_half_a_wide_pair_leaves_no_orphan() {
    let mut fx = Fx::new(2, 6);
    p(&mut fx, "a世b");
    fx.at(0, 2);
    p(&mut fx, "X");
    assert_eq!(fx.text(0), "a Xb");
    fx.at(0, 0);
    p(&mut fx, "abc");
    fx.ok();
}

#[test]
fn nothing_prints_to_the_status_line() {
    let mut fx = Fx::new(2, 4);
    fx.term.status_display = crate::parser::StatusDisplay::StatusLine;
    p(&mut fx, "abc世");
    assert_eq!(fx.text(0), "");
    assert_eq!(fx.cursor(), (0, 0, false));
}

const CORPUS: &[&str] = &[
    "",
    "hello",
    "abcdefghij",
    "a世b世c世",
    "abc世",
    "世世世世世",
    "x\u{e9}y\u{2500}z",
    "0123456789abcdefghijklmnopqrstuvwxyz",
    "e\u{301}x",
    "\u{1F468}\u{200D}\u{1F469}ab",
    "\u{2764}\u{FE0F}c",
    "ab\u{2764}\u{FE0F}",
    "\u{301}a",
];

#[test]
fn print_text_equals_print_one() {
    // Key mutation: the fast path leaves the cursor or pending wrap one cell off at a row end.
    for text in CORPUS {
        for (rows, cols, grapheme) in [
            (3, 2, false),
            (3, 3, true),
            (4, 5, false),
            (2, 7, true),
            (5, 40, true),
        ] {
            let mut fast = Fx::new(rows, cols);
            let mut slow = Fx::new(rows, cols);
            for fx in [&mut fast, &mut slow] {
                fx.term.modes.set(Mode::GraphemeCluster, grapheme);
            }
            fast.run(|cx| print_text(cx, text));
            for c in text.chars() {
                slow.run(|cx| print_one(cx, c));
            }
            let ctx = format!("{text:?} at {rows}x{cols}, clusters {grapheme}");
            assert_eq!(fast.rows(), slow.rows(), "{ctx}");
            assert_eq!(fast.cursor(), slow.cursor(), "{ctx}");
            for r in 0..rows {
                assert_eq!(fast.wrapped(r), slow.wrapped(r), "{ctx} row {r}");
                assert_eq!(fast.continuation(r), slow.continuation(r), "{ctx} row {r}");
            }
            assert_eq!(history_len(&mut fast), history_len(&mut slow), "{ctx}");
        }
    }
}

/// Mode 2027 is off by default (as in libghostty): the cluster tests turn it on, the legacy ones leave it off.
fn clustered(rows: u16, cols: u16) -> Fx {
    let mut fx = Fx::new(rows, cols);
    fx.term.modes.set(Mode::GraphemeCluster, true);
    fx
}

fn flag(fx: &Fx, row: u16) -> crate::storage::RowFlags {
    fx.screens.get(ScreenKey::Primary).grid().row_flags(row)
}

#[test]
fn a_combining_mark_joins_the_previous_cell() {
    let mut fx = clustered(2, 6);
    p(&mut fx, "e\u{301}x");
    assert_eq!(fx.text(0), "e\u{301}x");
    assert_eq!(fx.cursor(), (0, 2, false));
    fx.ok();
}

#[test]
fn a_zwj_sequence_is_one_wide_cell() {
    let mut fx = clustered(2, 6);
    p(&mut fx, "\u{1F468}\u{200D}\u{1F469}!");
    assert_eq!(fx.text(0), "\u{1F468}\u{200D}\u{1F469}!");
    assert_eq!(cell_wide(&fx, 0, 0), Wide::Wide);
    assert_eq!(fx.cursor(), (0, 3, false));
}

#[test]
fn vs16_widens_a_narrow_base_and_vs15_narrows_a_wide_one() {
    let mut fx = clustered(2, 6);
    p(&mut fx, "\u{2764}\u{FE0F}");
    assert_eq!(cell_wide(&fx, 0, 0), Wide::Wide);
    assert_eq!(fx.cursor(), (0, 2, false));
    let mut fx = clustered(2, 6);
    p(&mut fx, "\u{231A}\u{FE0E}");
    assert_eq!(cell_wide(&fx, 0, 0), Wide::Narrow);
    assert_eq!(fx.cursor(), (0, 1, false));
    fx.ok();
}

#[test]
fn a_narrow_selector_on_a_narrow_cell_keeps_the_cursor_and_the_pending_wrap() {
    // Key mutation: every narrowing selector moves the cursor and ends the pending wrap.
    let mut fx = clustered(2, 4);
    p(&mut fx, "abc\u{2764}");
    assert_eq!(fx.cursor(), (0, 3, true));
    p(&mut fx, "\u{FE0E}");
    assert_eq!(fx.text(0), "abc\u{2764}\u{FE0E}");
    assert_eq!(fx.cursor(), (0, 3, true));
    p(&mut fx, "\u{301}x");
    assert_eq!(fx.text(1), "x");
    fx.ok();
}

#[test]
fn a_wide_selector_on_a_wide_cell_leaves_the_cursor_alone() {
    let mut fx = clustered(2, 6);
    p(&mut fx, "\u{1F600}\u{FE0F}");
    assert_eq!(cell_wide(&fx, 0, 0), Wide::Wide);
    assert_eq!(fx.cursor(), (0, 2, false));
    fx.ok();
}

#[test]
fn a_mark_after_a_wide_cell_joins_its_head() {
    let mut fx = clustered(2, 6);
    p(&mut fx, "世\u{301}");
    assert_eq!(fx.text(0), "世\u{301}");
    assert_eq!(fx.cursor(), (0, 2, false));
}

#[test]
fn a_cluster_turning_wide_at_the_last_column_moves_to_the_next_row() {
    // Key mutation: the cluster is widened in place past the margin, or the old cell keeps its scalar.
    let mut fx = clustered(3, 4);
    p(&mut fx, "abc\u{2764}\u{FE0F}");
    assert_eq!(fx.text(0), "abc");
    assert_eq!(cell_wide(&fx, 0, 3), Wide::SpacerHead);
    assert!(fx.wrapped(0));
    assert_eq!(fx.text(1), "\u{2764}\u{FE0F}");
    assert_eq!(cell_wide(&fx, 1, 0), Wide::Wide);
    assert_eq!(fx.cursor(), (1, 2, false));
    fx.ok();
}

#[test]
fn cluster_full_drops_the_scalar_and_keeps_width() {
    // Key mutation: the cap is ignored, or the cursor moves for a dropped mark.
    let mut fx = clustered(2, 8);
    p(&mut fx, "e");
    for _ in 0..70 {
        p(&mut fx, "\u{301}");
    }
    assert_eq!(fx.text(0).chars().count(), 65);
    assert_eq!(fx.cursor(), (0, 1, false));
    p(&mut fx, "x");
    assert_eq!(fx.cursor(), (0, 2, false));
    fx.ok();
}

#[test]
fn a_zero_width_scalar_at_the_line_start_is_dropped_and_keeps_previous_char() {
    let mut fx = Fx::new(2, 6);
    p(&mut fx, "a");
    fx.at(0, 0);
    fx.run(|cx| crate::engine::edit::delete_chars(cx, 1));
    p(&mut fx, "\u{301}");
    assert_eq!(fx.text(0), "");
    assert_eq!(fx.term.previous_char, Some('a'));
}

#[test]
fn legacy_width_attaches_zero_width_scalars_and_flags_the_row() {
    let mut fx = Fx::new(2, 8);
    fx.term.modes.set(Mode::GraphemeCluster, false);
    p(&mut fx, "e\u{301}\u{200D}x");
    assert_eq!(fx.text(0), "e\u{301}\u{200D}x");
    assert_eq!(fx.cursor(), (0, 2, false));
    p(&mut fx, "a\u{FE0F}");
    assert_eq!(
        fx.text(0),
        "e\u{301}\u{200D}xa",
        "FE0F after a non-pictographic base is dropped"
    );
    p(&mut fx, "世");
    assert!(flag(&fx, 0).legacy_width());
    fx.ok();
}

#[test]
fn legacy_attach_with_autowrap_off_at_the_last_column_joins_the_cell_before() {
    let mut fx = Fx::new(2, 4);
    fx.term.modes.set(Mode::Wraparound, false);
    p(&mut fx, "abcd");
    p(&mut fx, "\u{301}");
    assert_eq!(fx.text(0), "abc\u{301}d");
}

#[test]
fn the_cluster_mode_does_not_flag_the_row_as_legacy() {
    let mut fx = clustered(2, 8);
    p(&mut fx, "世");
    assert!(!flag(&fx, 0).legacy_width());
}

#[test]
fn the_private_placeholder_scalar_flags_the_row() {
    let mut fx = Fx::new(2, 8);
    p(&mut fx, "\u{10EEEE}");
    assert!(flag(&fx, 0).kitty_placeholder());
}

#[test]
fn a_mark_with_autowrap_off_at_the_last_column_joins_the_cell_under_the_cursor() {
    let mut fx = clustered(2, 4);
    fx.term.modes.set(Mode::Wraparound, false);
    p(&mut fx, "abcd");
    p(&mut fx, "\u{301}");
    assert_eq!(fx.text(0), "abcd\u{301}");
    assert_eq!(fx.cursor(), (0, 3, true));
}

#[test]
fn a_mark_while_a_wrap_is_pending_joins_the_last_cell() {
    // Key mutation: the look-back ignores a pending wrap and extends the cell before the last one.
    let mut fx = clustered(2, 4);
    p(&mut fx, "abcd");
    p(&mut fx, "\u{301}");
    assert_eq!(fx.text(0), "abcd\u{301}");
    assert_eq!(fx.cursor(), (0, 3, true));
}

#[test]
fn repeat_prints_the_previous_scalar_again() {
    let mut fx = Fx::new(2, 8);
    p(&mut fx, "ab");
    let mut budget = RepBudget::new(528);
    fx.run(|cx| repeat(cx, &mut budget, 3));
    assert_eq!(fx.text(0), "abbbb");
    fx.run(|cx| repeat(cx, &mut budget, 0));
    assert_eq!(fx.text(0), "abbbbb", "a zero count repeats once");
}

#[test]
fn repeat_without_a_previous_scalar_does_nothing() {
    let mut fx = Fx::new(2, 8);
    let mut budget = RepBudget::new(528);
    fx.run(|cx| repeat(cx, &mut budget, 5));
    assert_eq!(fx.text(0), "");
}

#[test]
fn repeat_count_capped_at_one_screen() {
    // Key mutation: the count is not capped; the work is one screen, one row and one period.
    let mut fx = Fx::new(2, 4);
    p(&mut fx, "x");
    let mut budget = RepBudget::new(1_000_000);
    fx.run(|cx| repeat(cx, &mut budget, u16::MAX));
    let spent = 1_000_000 - budget.remaining();
    assert!((12..=12 + 4 + 2 + 3).contains(&spent), "spent {spent}");
}

#[test]
fn repeat_under_insert_mode_charges_a_row_width_only_for_what_cannot_go_by_rows() {
    // Key mutation: a scalar outside the row-batched path costs one unit, so a REP flood of it does O(cols)
    // work per unit. ASCII costs one cell per copy even under IRM.
    let mut fx = Fx::new(2, 8);
    fx.run(|cx| {
        cx.term.modes.set(Mode::Insert, true);
    });
    p(&mut fx, "ab");
    let mut budget = RepBudget::new(1000);
    fx.run(|cx| repeat(cx, &mut budget, 3));
    assert_eq!(fx.text(0), "abbbb");
    assert_eq!(
        1000 - budget.remaining(),
        3,
        "ASCII under IRM: one cell per copy"
    );
    let mut fx = Fx::new(2, 8);
    fx.run(|cx| {
        cx.term.modes.set(Mode::Insert, true);
    });
    p(&mut fx, "世");
    let mut budget = RepBudget::new(1000);
    fx.run(|cx| repeat(cx, &mut budget, 3));
    assert_eq!(
        1000 - budget.remaining(),
        3 * 8,
        "a wide scalar: a row's width per copy"
    );
    let mut tight = RepBudget::new(2 * 8 + 7);
    fx.run(|cx| repeat(cx, &mut tight, 100));
    assert_eq!(
        tight.remaining(),
        7,
        "two more prints fit; the third does not"
    );
}

#[test]
fn a_count_past_one_screen_leaves_the_cursor_at_the_count_modulo_the_width() {
    // Key mutation: the count is cut at rows x cols, so the final column ignores the rest.
    for count in [13u16, 14, 15, 16, 17, 100, 1001] {
        let mut fx = Fx::new(3, 6);
        p(&mut fx, "ab");
        let mut budget = RepBudget::new(1_000_000);
        fx.run(|cx| repeat(cx, &mut budget, count));
        let at = (2 + usize::from(count)) % 6;
        let (row, col, pending) = fx.cursor();
        assert_eq!(row, 2, "count {count}");
        assert_eq!(
            (col, pending),
            if at == 0 {
                (5, true)
            } else {
                (u16::try_from(at).unwrap_or(0), false)
            },
            "count {count}"
        );
        assert_eq!(
            fx.text(2).chars().count().min(6),
            if at == 0 { 6 } else { at },
            "count {count}"
        );
        fx.ok();
    }
}

#[test]
fn rep_flood_stays_bounded_by_bytes_fed() {
    // Key mutation: the budget is not decremented.
    let mut fx = Fx::new(2, 4);
    p(&mut fx, "x");
    let mut budget = RepBudget::new(8);
    assert_eq!(budget.remaining(), 8);
    for _ in 0..1000 {
        fx.run(|cx| repeat(cx, &mut budget, u16::MAX));
    }
    assert_eq!(budget.remaining(), 0);
    assert_eq!(fx.cursor().0, 1);
}

#[test]
fn repeat_of_a_wide_scalar_repeats_the_whole_cell() {
    let mut fx = Fx::new(2, 8);
    p(&mut fx, "世");
    let mut budget = RepBudget::new(100);
    fx.run(|cx| repeat(cx, &mut budget, 2));
    assert_eq!(fx.text(0), "世世世");
}

#[test]
fn repeat_follows_the_current_charset() {
    let mut fx = Fx::new(2, 8);
    p(&mut fx, "q");
    fx.term
        .screen_state_mut()
        .charsets
        .apply(CharsetOp::Designate {
            slot: GSlot::G0,
            set: CharsetId::DecSpecial,
        });
    let mut budget = RepBudget::new(100);
    fx.run(|cx| repeat(cx, &mut budget, 1));
    assert_eq!(fx.text(0), "q\u{2500}");
}

#[test]
fn overwriting_the_wide_cell_a_wrap_started_drops_the_spacer_head_above() {
    // Key mutation: the head ending the row above stays after its wide cell is overwritten.
    let mut fx = Fx::new(3, 5);
    p(&mut fx, "abcd\u{4E16}");
    assert_eq!(cell_wide(&fx, 0, 4), Wide::SpacerHead);
    assert_eq!(cell_wide(&fx, 1, 0), Wide::Wide);
    fx.at(1, 0);
    p(&mut fx, "x");
    assert_eq!(cell_wide(&fx, 0, 4), Wide::Narrow);
    assert!(fx.wrapped(0));
    fx.ok();
}

#[test]
fn vs16_after_a_cursor_moved_right_of_the_margin_widens_in_place() {
    // Key mutation: the last usable column comes from the base cell instead of the cursor.
    let mut rig = crate::engine::rig::Rig::new(3, 8);
    rig.feed("\x1b[?2027h\x1b[?69h\x1b[1;4sabc\u{2764}\x1b[1;5H\u{FE0F}x".as_bytes());
    assert_eq!(rig.cell_width(0, 3), 2);
    assert_eq!(rig.cell_width(0, 4), 0);
    assert_eq!(rig.rows_text()[1], "");
}

#[test]
fn a_spacer_head_carries_the_pens_protection_and_style() {
    // Key mutation: the head is a plain blank, so a selective erase wipes it and its attributes are lost.
    let mut fx = Fx::new(3, 4);
    fx.term.screen_state_mut().pen.protected = true;
    fx.term
        .screen_state_mut()
        .pen
        .style
        .set(|s| s.attrs = s.attrs.with_bold(true));
    p(&mut fx, "abc世");
    let grid = fx.screens.get(ScreenKey::Primary).grid();
    let head = grid.cell(0, 3);
    assert_eq!(head.wide(), Wide::SpacerHead);
    assert!(head.flags().protected());
    assert_eq!(head.style(), grid.cell(0, 0).style());
    assert_ne!(head.style(), crate::storage::StyleId::DEFAULT);
    fx.ok();
}

#[test]
fn a_remembered_scan_gives_the_cells_a_replay_would() {
    // Key mutation: the memo outlives the cell's text, or its scan is not the replayed one.
    let texts = [
        "e\u{301}\u{302}\u{303}x",
        "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}y",
        "\u{1F1EB}\u{1F1F7}\u{1F1E9}\u{1F1EA}\u{1F1FA}",
        "\u{2764}\u{FE0F}\u{FE0F}\u{200D}\u{1F525}",
        "\u{915}\u{94D}\u{937}\u{93F}",
        "a\u{301}\u{1F3FB}\u{200D}b",
    ];
    for text in texts {
        let mut kept = clustered(3, 12);
        let mut replayed = clustered(3, 12);
        for ch in text.chars() {
            let s = ch.to_string();
            p(&mut kept, &s);
            replayed.term.scratch.cluster_scan = None;
            p(&mut replayed, &s);
        }
        assert_eq!(kept.text(0), replayed.text(0), "{text:?}");
        assert_eq!(kept.cursor(), replayed.cursor(), "{text:?}");
        kept.ok();
    }
}

#[test]
fn a_memo_for_another_cell_is_not_used() {
    // Key mutation: the memo is applied to a different cluster without comparing the pooled string.
    let mut fx = clustered(2, 8);
    p(&mut fx, "e\u{301}");
    fx.at(1, 0);
    p(&mut fx, "\u{1F468}");
    p(&mut fx, "\u{200D}\u{1F469}");
    assert_eq!(fx.text(1), "\u{1F468}\u{200D}\u{1F469}");
    assert_eq!(fx.text(0), "e\u{301}");
    fx.ok();
}

#[test]
fn the_text_event_prefix_is_printed_then_the_remainder_in_order() {
    use crate::unicode::Text;
    let mut fx = Fx::new(3, 12);
    fx.run(|cx| crate::engine::print::print_event(cx, Text::new("ab\u{e9}cd")));
    assert_eq!(fx.text(0), "ab\u{e9}cd");
    assert_eq!(fx.cursor(), (0, 5, false));
    fx.ok();
}

#[test]
fn an_untrusted_piece_prints_like_a_scanned_one() {
    use crate::unicode::Text;
    let (mut a, mut b) = (Fx::new(3, 6), Fx::new(3, 6));
    a.run(|cx| crate::engine::print::print_event(cx, Text::new("abcdefgh")));
    b.run(|cx| crate::engine::print::print_event(cx, Text::untrusted("abcdefgh")));
    assert_eq!((a.rows(), a.cursor()), (b.rows(), b.cursor()));
}

/// Feeds `text` to a 4 by 10 engine and returns the kind of cell 9 of the first row.
fn head_cell_after(text: &str) -> Wide {
    let mut rig = crate::engine::rig::Rig::new(4, 10);
    rig.feed(text.as_bytes());
    rig.screens()
        .get(ScreenKey::Primary)
        .grid()
        .cell(0, 9)
        .wide()
}

#[test]
fn a_cluster_widened_on_the_last_column_releases_its_head_when_it_lands_over_half_a_pair() {
    // The cluster rewraps to column 1 (the left margin), where the tail of an older wide cell stood: that pair
    // is cut, so the head above no longer stands in for it, as libghostty does.
    let stream = "\u{1b}[?2027h\u{1b}[?69h\u{1b}[2;1H世\u{1b}[2;10s\u{1b}[1;10H\u{2764}\u{fe0f}";
    assert_eq!(head_cell_after(stream), Wide::Narrow);
}

#[test]
fn a_cluster_widened_on_the_last_column_keeps_its_head_when_it_lands_over_a_whole_wide_cell() {
    let stream = "\u{1b}[?2027h\u{1b}[2;1H世\u{1b}[1;10H\u{2764}\u{fe0f}";
    assert_eq!(head_cell_after(stream), Wide::SpacerHead);
}

#[test]
fn a_cluster_widened_in_place_over_a_wide_cell_releases_the_head_above() {
    // The base is at column 0, so its new tail cuts the wide cell that started at column 1.
    let stream = "\u{1b}[?2027h\u{1b}[?69h\u{1b}[2;1H\u{2764}世\u{1b}[2;10s\u{1b}[1;10H世\
                  \u{1b}[?69l\u{1b}[2;2H\u{fe0f}";
    assert_eq!(head_cell_after(stream), Wide::Narrow);
}

#[test]
fn a_wide_scalar_that_does_not_fit_at_the_edge_releases_the_head_above_the_pair_it_cuts() {
    // The limit is the screen edge: the spacer head written there lands on the tail of the pair at column 0.
    let mut rig = crate::engine::rig::Rig::new(3, 2);
    rig.feed("\u{1b}[?2027h\u{e9}世\u{1b}[2;2H\u{1f600}".as_bytes());
    let grid = rig.screens().get(ScreenKey::Primary).grid();
    assert_eq!(grid.cell(0, 1).wide(), Wide::Narrow);
}

#[test]
fn a_wide_scalar_that_does_not_fit_at_a_margin_releases_the_head_above_the_pair_it_cuts() {
    // The limit is a right margin at column 1: the blank left there lands on a wide cell.
    let stream =
        "\u{1b}[?69h\u{1b}[2;2H世\u{1b}[2;10s\u{1b}[1;10H世\u{1b}[1;2s\u{1b}[2;2H\u{1f600}";
    assert_eq!(head_cell_after(stream), Wide::Narrow);
}

#[test]
fn a_print_that_leaves_a_blank_instead_of_a_wide_cell_writes_it_with_the_whole_pen() {
    // As a cell write and not an erase: every pen attribute stays, and so does the wrap of a row it ends.
    for (cols, col, setup) in [(8, 4, "\u{1b}[?69h\u{1b}[1;5s"), (1, 0, "")] {
        let mut rig = crate::engine::rig::Rig::new(3, cols);
        let fill = "a".repeat(usize::from(cols) + 1);
        let at = format!("\u{1b}[1;{}H", col + 1);
        rig.feed(format!("{fill}\u{1b}[7m{setup}{at}世").as_bytes());
        let grid = rig.screens().get(ScreenKey::Primary).grid();
        let cell = grid.cell(0, col);
        assert_eq!(cell.content(), Content::EMPTY, "{cols} columns");
        assert_ne!(
            cell.style(),
            crate::storage::StyleId::DEFAULT,
            "{cols} columns"
        );
        assert!(grid.row_flags(0).wrap(), "{cols} columns");
    }
}

#[test]
fn a_print_that_leaves_a_blank_instead_of_a_wide_cell_gives_it_the_pen_background() {
    // At a right margin, and on a one-column screen, an X under the cursor must become a blank in the pen's
    // background: not stay, and not take the default style.
    for (cols, col, setup) in [(8, 4, "\u{1b}[?69h\u{1b}[1;5s"), (1, 0, "")] {
        let mut rig = crate::engine::rig::Rig::new(3, cols);
        let at = format!("\u{1b}[1;{}H", col + 1);
        rig.feed(format!("{at}X\u{1b}[43m{setup}{at}世").as_bytes());
        let cell = rig.screens().get(ScreenKey::Primary).grid().cell(0, col);
        assert_eq!(cell.content(), Content::EMPTY, "{cols} columns");
        assert_ne!(
            cell.style(),
            crate::storage::StyleId::DEFAULT,
            "{cols} columns"
        );
        assert_eq!(rig.invariants(), Ok(()));
    }
}
