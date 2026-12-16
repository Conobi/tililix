//! ED, EL, ECH. Key mutations: wrap flags as storage leaves them instead of libghostty's; protection applied
//! to the wrong family; ECH not resetting the wrap; the pen background missing from erased cells.

use super::scroll::Recorder;
use super::Fx;
use crate::engine::erase::erase;
use crate::engine::scroll::DisplayErase;
use crate::engine::state::ProtectedMode;
use crate::parser::{EraseDisplay, EraseLine, EraseOp};
use crate::storage::{Color, RowFlags, RowPrompt, ScreenKey};

fn el(mode: EraseLine, selective: bool) -> EraseOp {
    EraseOp::Line { mode, selective }
}

fn ed(mode: EraseDisplay, selective: bool) -> EraseOp {
    EraseOp::Display { mode, selective }
}

fn six() -> Fx {
    let mut fx = Fx::new(4, 6);
    fx.rows_from(&["aaaaaa", "bbbbbb", "cccccc", "dddddd"]);
    fx
}

#[test]
fn erase_line_right_left_all() {
    let mut fx = six();
    fx.at(0, 2);
    fx.run(|cx| erase(cx, el(EraseLine::Right, false)));
    assert_eq!(fx.text(0), "aa");
    fx.at(1, 2);
    fx.run(|cx| erase(cx, el(EraseLine::Left, false)));
    assert_eq!(fx.text(1), "   bbb");
    fx.at(2, 5);
    fx.run(|cx| erase(cx, el(EraseLine::All, false)));
    assert_eq!(fx.text(2), "");
    assert_eq!(fx.text(3), "dddddd");
    fx.ok();
}

#[test]
fn erase_line_clears_pending_wrap_and_erases_the_cursor_cell() {
    let mut fx = six();
    fx.at(0, 5);
    fx.term.screen_state_mut().cursor.pending_wrap = true;
    fx.run(|cx| erase(cx, el(EraseLine::Right, false)));
    assert_eq!(fx.text(0), "aaaaa");
    assert!(!fx.cursor().2);
}

#[test]
fn erase_line_right_resets_the_wrap_and_the_next_rows_continuation() {
    // Key mutation: the flags are left to storage's rules or not reset.
    let mut fx = six();
    let g = fx.screens.get_mut(ScreenKey::Primary).grid_mut();
    g.set_row_flags(0, RowFlags::EMPTY.with_wrap(true));
    g.set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
    fx.at(0, 2);
    fx.run(|cx| erase(cx, el(EraseLine::Right, false)));
    assert!(!fx.wrapped(0));
    assert!(!fx.continuation(1));
}

#[test]
fn erase_line_left_leaves_every_flag_alone() {
    // Key mutation: storage clears the continuation when an erase starts at column 0.
    let mut fx = six();
    let g = fx.screens.get_mut(ScreenKey::Primary).grid_mut();
    g.set_row_flags(
        1,
        RowFlags::EMPTY.with_wrap(true).with_wrap_continuation(true),
    );
    fx.at(1, 3);
    fx.run(|cx| erase(cx, el(EraseLine::Left, false)));
    assert!(fx.wrapped(1));
    assert!(fx.continuation(1));
}

#[test]
fn erased_cells_take_the_pen_background() {
    // Key mutation: blanks are default-style.
    let mut fx = six();
    fx.term
        .screen_state_mut()
        .pen
        .style
        .set(|s| s.bg = Color::Palette(5));
    fx.at(0, 4);
    fx.run(|cx| erase(cx, el(EraseLine::Right, false)));
    assert_eq!(fx.bg(0, 4), Color::Palette(5));
    assert_eq!(fx.bg(0, 5), Color::Palette(5));
    assert_eq!(fx.bg(0, 3), Color::Default);
}

#[test]
fn erase_chars_erases_n_cells_and_clamps() {
    let mut fx = six();
    fx.at(0, 1);
    fx.run(|cx| erase(cx, EraseOp::Chars(2)));
    assert_eq!(fx.text(0), "a  aaa");
    fx.run(|cx| erase(cx, EraseOp::Chars(u16::MAX)));
    assert_eq!(fx.text(0), "a");
    fx.ok();
}

#[test]
fn erase_chars_resets_the_row_wrap_even_mid_row() {
    // Key mutation: the wrap is reset only when the erase reaches the last column.
    let mut fx = six();
    let g = fx.screens.get_mut(ScreenKey::Primary).grid_mut();
    g.set_row_flags(0, RowFlags::EMPTY.with_wrap(true));
    g.set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
    fx.at(0, 1);
    fx.run(|cx| erase(cx, EraseOp::Chars(1)));
    assert!(!fx.wrapped(0));
    assert!(!fx.continuation(1));
}

#[test]
fn erasing_half_of_a_wide_pair_erases_the_pair() {
    let mut fx = Fx::new(2, 6);
    fx.put_char(0, 0, 'a', 1);
    fx.put_char(0, 1, '世', 2);
    fx.put_char(0, 3, 'b', 1);
    fx.at(0, 2);
    fx.run(|cx| erase(cx, EraseOp::Chars(1)));
    assert_eq!(fx.text(0), "a  b");
    fx.ok();
}

#[test]
fn protection_rules_differ_per_operation() {
    // Key mutation: ECH honours DEC protection, or EL ignores ISO protection.
    let protected_row = |mode| {
        let mut fx = Fx::new(2, 6);
        fx.put_protected(0, "abcdef");
        fx.term.screen_state_mut().protected_mode = mode;
        fx.at(0, 0);
        fx
    };
    let mut fx = protected_row(ProtectedMode::Iso);
    fx.run(|cx| erase(cx, el(EraseLine::All, false)));
    assert_eq!(fx.text(0), "abcdef", "ISO protects against plain EL");
    let mut fx = protected_row(ProtectedMode::Dec);
    fx.run(|cx| erase(cx, el(EraseLine::All, false)));
    assert_eq!(fx.text(0), "", "DEC protection needs the selective form");
    let mut fx = protected_row(ProtectedMode::Dec);
    fx.run(|cx| erase(cx, el(EraseLine::All, true)));
    assert_eq!(fx.text(0), "abcdef");
    let mut fx = protected_row(ProtectedMode::Dec);
    fx.run(|cx| erase(cx, EraseOp::Chars(6)));
    assert_eq!(fx.text(0), "", "ECH ignores DEC protection");
    let mut fx = protected_row(ProtectedMode::Iso);
    fx.run(|cx| erase(cx, EraseOp::Chars(6)));
    assert_eq!(fx.text(0), "abcdef", "ECH honours ISO protection");
}

fn history_len(fx: &mut Fx) -> u64 {
    let (screen, tables) = fx.screens.split_active();
    screen.settle(&*tables);
    screen.frozen().frozen_end().get() - screen.frozen().first_line().get()
}

#[test]
fn erase_display_below_and_above() {
    let mut fx = six();
    fx.at(1, 2);
    fx.run(|cx| erase(cx, ed(EraseDisplay::Below, false)));
    assert_eq!(fx.rows(), ["aaaaaa", "bb", "", ""]);
    let mut fx = six();
    fx.at(1, 2);
    fx.run(|cx| erase(cx, ed(EraseDisplay::Above, false)));
    assert_eq!(fx.rows(), ["", "   bbb", "cccccc", "dddddd"]);
    fx.ok();
}

#[test]
fn erase_display_all_keeps_the_cursor_and_clears_pending_wrap() {
    let mut fx = six();
    fx.at(1, 5);
    fx.term.screen_state_mut().cursor.pending_wrap = true;
    let mut rec = Recorder::default();
    fx.run_hook(&mut rec, |cx| erase(cx, ed(EraseDisplay::All, false)));
    assert_eq!(fx.rows(), ["", "", "", ""]);
    assert_eq!(fx.cursor(), (1, 5, false));
    assert_eq!(rec.erased, [DisplayErase::Screen]);
    assert_eq!(history_len(&mut fx), 0);
}

#[test]
fn erase_display_uses_the_pen_background() {
    let mut fx = six();
    fx.term
        .screen_state_mut()
        .pen
        .style
        .set(|s| s.bg = Color::Palette(3));
    fx.run(|cx| erase(cx, ed(EraseDisplay::All, false)));
    assert_eq!(fx.bg(3, 5), Color::Palette(3));
    assert_eq!(fx.bg(0, 0), Color::Palette(3));
}

#[test]
fn erase_display_resets_the_flags_of_the_rows_it_clears() {
    let mut fx = six();
    fx.screens
        .get_mut(ScreenKey::Primary)
        .grid_mut()
        .set_row_flags(2, RowFlags::EMPTY.with_wrap(true));
    fx.at(0, 0);
    fx.run(|cx| erase(cx, ed(EraseDisplay::Below, false)));
    assert!(!fx.wrapped(2));
}

#[test]
fn protected_cells_survive_an_iso_or_selective_display_erase() {
    let mut fx = Fx::new(2, 4);
    fx.put_protected(0, "abcd");
    fx.put(1, "efgh");
    fx.term.screen_state_mut().protected_mode = ProtectedMode::Iso;
    fx.run(|cx| erase(cx, ed(EraseDisplay::All, false)));
    assert_eq!(fx.rows(), ["abcd", ""]);
}

fn mark_prompt(fx: &mut Fx, row: u16, mark: RowPrompt) {
    fx.screens
        .get_mut(ScreenKey::Primary)
        .grid_mut()
        .set_row_flags(row, RowFlags::EMPTY.with_semantic_prompt(mark));
}

fn prompt_screen() -> Fx {
    let mut fx = Fx::new(4, 6);
    fx.term.primary.prompt_seen = true;
    fx.put(0, "output");
    fx.put(1, "$ cmd");
    mark_prompt(&mut fx, 1, RowPrompt::Prompt);
    fx
}

#[test]
fn ed_2_at_prompt_scrolls_into_history_first() {
    // Key mutation: the prompt scan is skipped and the rows are erased in place.
    let mut fx = prompt_screen();
    fx.at(1, 2);
    let mut rec = Recorder::default();
    fx.run_hook(&mut rec, |cx| erase(cx, ed(EraseDisplay::All, false)));
    assert_eq!(fx.rows(), ["", "", "", ""]);
    assert_eq!(history_len(&mut fx), 2);
    assert_eq!(rec.erased, [DisplayErase::ScrollClear]);
    assert_eq!(
        fx.cursor(),
        (0, 0, false),
        "a cursor above the pushed rows goes home"
    );
}

#[test]
fn ed_2_not_at_prompt_erases_in_place() {
    // Key mutation: a text row without a mark is treated as blank and the scan goes on.
    // Text below the prompt row, with no mark, means a program is drawing: no scroll.
    let mut fx = prompt_screen();
    fx.put(3, "drawing");
    fx.run(|cx| erase(cx, ed(EraseDisplay::All, false)));
    assert_eq!(history_len(&mut fx), 0);
    let mut fx = prompt_screen();
    fx.put(2, "text");
    fx.run(|cx| erase(cx, ed(EraseDisplay::All, false)));
    assert_eq!(
        history_len(&mut fx),
        0,
        "a row with text and no mark stops the scan"
    );
}

#[test]
fn ed_2_needs_prompt_seen_and_a_mark() {
    let mut fx = prompt_screen();
    fx.term.primary.prompt_seen = false;
    fx.run(|cx| erase(cx, ed(EraseDisplay::All, false)));
    assert_eq!(history_len(&mut fx), 0);
    let mut fx = Fx::new(4, 6);
    fx.term.primary.prompt_seen = true;
    fx.put(0, "text");
    fx.run(|cx| erase(cx, ed(EraseDisplay::All, false)));
    assert_eq!(
        history_len(&mut fx),
        0,
        "running out of rows is not a prompt"
    );
}

#[test]
fn a_continuation_row_counts_as_a_prompt() {
    let mut fx = prompt_screen();
    mark_prompt(&mut fx, 1, RowPrompt::Continuation);
    fx.run(|cx| erase(cx, ed(EraseDisplay::All, false)));
    assert_eq!(history_len(&mut fx), 2);
}

#[test]
fn scroll_then_clear_pushes_the_content_without_a_prompt() {
    let mut fx = six();
    let mut rec = Recorder::default();
    fx.run_hook(&mut rec, |cx| {
        erase(cx, ed(EraseDisplay::ScrollThenClear, false));
    });
    assert_eq!(fx.rows(), ["", "", "", ""]);
    assert_eq!(history_len(&mut fx), 4);
    assert_eq!(rec.erased, [DisplayErase::ScrollClear]);
}

#[test]
fn a_selective_display_erase_keeps_the_row_flags() {
    // Key mutation: rows erased under protection lose their wrap flag, as an unprotected erase does.
    let mut fx = six();
    let flags = RowFlags::EMPTY.with_wrap(true);
    fx.screens
        .get_mut(ScreenKey::Primary)
        .grid_mut()
        .set_row_flags(0, flags);
    fx.at(2, 0);
    fx.run(|cx| erase(cx, ed(EraseDisplay::Above, true)));
    assert!(fx.wrapped(0));
    fx.run(|cx| erase(cx, ed(EraseDisplay::Above, false)));
    assert!(!fx.wrapped(0));
}

#[test]
fn ed_3_empties_the_history_and_leaves_the_screen_and_cursor_alone() {
    let mut fx = six();
    fx.run(|cx| erase(cx, ed(EraseDisplay::ScrollThenClear, false)));
    fx.rows_from(&["aaaaaa", "bbbbbb"]);
    fx.at(1, 3);
    assert!(history_len(&mut fx) > 0);
    fx.run(|cx| erase(cx, ed(EraseDisplay::Scrollback, false)));
    assert_eq!(history_len(&mut fx), 0);
    assert_eq!(fx.text(0), "aaaaaa");
    assert_eq!(fx.cursor(), (1, 3, false));
    fx.ok();
}
