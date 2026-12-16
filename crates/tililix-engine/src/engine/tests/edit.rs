//! ICH, DCH, IL, DL, DECIC, DECDC. Key mutations: wrap flags left set after ICH/DCH; blanks without the pen
//! background; margins ignored; counts unclamped.

use super::scroll::Recorder;
use super::Fx;
use crate::engine::edit;
use crate::engine::scroll::ScrollCause;
use crate::storage::{Color, RowFlags};

fn eight() -> Fx {
    let mut fx = Fx::new(3, 8);
    fx.rows_from(&["abcdefgh", "ijklmnop", "qrstuvwx"]);
    fx
}

#[test]
fn insert_chars_shifts_right_and_drops_the_overflow() {
    let mut fx = eight();
    fx.at(0, 2);
    fx.run(|cx| edit::insert_chars(cx, 2));
    assert_eq!(fx.text(0), "ab  cdef");
    assert_eq!(fx.cursor(), (0, 2, false));
    fx.ok();
}

#[test]
fn insert_chars_stops_at_the_right_margin_and_ignores_the_cursor_outside() {
    let mut fx = eight();
    fx.margins(0, 2, 2, 5);
    fx.at(0, 3);
    fx.run(|cx| edit::insert_chars(cx, 1));
    assert_eq!(fx.text(0), "abc degh");
    fx.at(0, 0);
    fx.term.screen_state_mut().cursor.pending_wrap = false;
    fx.run(|cx| edit::insert_chars(cx, 1));
    assert_eq!(fx.text(0), "abc degh");
}

#[test]
fn insert_chars_clears_pending_wrap_before_the_margin_check() {
    let mut fx = eight();
    fx.margins(0, 2, 2, 5);
    fx.at(0, 7);
    fx.term.screen_state_mut().cursor.pending_wrap = true;
    fx.run(|cx| edit::insert_chars(cx, 1));
    assert!(!fx.cursor().2);
}

#[test]
fn insert_chars_blanks_take_the_pen_background() {
    // Key mutation: blanks are default-style.
    let mut fx = eight();
    fx.term
        .screen_state_mut()
        .pen
        .style
        .set(|s| s.bg = Color::Palette(1));
    fx.at(0, 2);
    fx.run(|cx| edit::insert_chars(cx, 2));
    assert_eq!(fx.bg(0, 2), Color::Palette(1));
    assert_eq!(fx.bg(0, 3), Color::Palette(1));
    assert_eq!(fx.bg(0, 4), Color::Default);
}

#[test]
fn insert_chars_keeps_the_row_wrap() {
    // Key mutation: ICH clears `wrap` like DCH does (libghostty leaves an insert's flags alone).
    let mut fx = eight();
    let g = fx
        .screens
        .get_mut(crate::storage::ScreenKey::Primary)
        .grid_mut();
    g.set_row_flags(0, RowFlags::EMPTY.with_wrap(true));
    g.set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
    fx.at(0, 1);
    fx.run(|cx| edit::insert_chars(cx, 1));
    assert!(fx.wrapped(0));
    assert!(fx.continuation(1));
}

#[test]
fn a_huge_insert_count_blanks_to_the_margin_once() {
    // Key mutation: the count is not clamped to the room.
    let mut fx = eight();
    fx.at(0, 2);
    fx.run(|cx| edit::insert_chars(cx, u16::MAX));
    assert_eq!(fx.text(0), "ab");
    fx.ok();
}

#[test]
fn delete_chars_shifts_left_and_blanks_the_tail() {
    let mut fx = eight();
    fx.at(0, 2);
    fx.run(|cx| edit::delete_chars(cx, 2));
    assert_eq!(fx.text(0), "abefgh");
    fx.run(|cx| edit::delete_chars(cx, u16::MAX));
    assert_eq!(fx.text(0), "ab");
    fx.ok();
}

#[test]
fn delete_chars_outside_the_margins_keeps_the_pending_wrap() {
    // Key mutation: pending wrap cleared before the margin check.
    let mut fx = eight();
    fx.margins(0, 2, 2, 5);
    fx.at(0, 6);
    fx.term.screen_state_mut().cursor.pending_wrap = true;
    fx.run(|cx| edit::delete_chars(cx, 1));
    assert_eq!(fx.text(0), "abcdefgh");
    assert!(fx.cursor().2);
}

#[test]
fn delete_chars_inside_clears_pending_wrap() {
    let mut fx = eight();
    fx.at(0, 7);
    fx.term.screen_state_mut().cursor.pending_wrap = true;
    fx.run(|cx| edit::delete_chars(cx, 1));
    assert!(!fx.cursor().2);
}

fn rows4() -> Fx {
    let mut fx = Fx::new(4, 4);
    fx.rows_from(&["aaaa", "bbbb", "cccc", "dddd"]);
    fx
}

#[test]
fn insert_lines_pushes_rows_down_and_homes_the_column() {
    let mut fx = rows4();
    fx.at(1, 2);
    fx.run(|cx| edit::insert_lines(cx, 1));
    assert_eq!(fx.rows(), ["aaaa", "", "bbbb", "cccc"]);
    assert_eq!(fx.cursor(), (1, 0, false));
    fx.ok();
}

#[test]
fn delete_lines_pulls_rows_up_and_blanks_the_bottom() {
    let mut fx = rows4();
    fx.at(1, 2);
    fx.run(|cx| edit::delete_lines(cx, 1));
    assert_eq!(fx.rows(), ["aaaa", "cccc", "dddd", ""]);
    assert_eq!(fx.cursor(), (1, 0, false));
}

#[test]
fn the_cursor_goes_to_the_left_margin() {
    let mut fx = rows4();
    fx.margins(0, 3, 1, 2);
    fx.at(1, 2);
    fx.run(|cx| edit::insert_lines(cx, 1));
    assert_eq!(fx.cursor().1, 1);
}

#[test]
fn outside_the_region_nothing_moves_and_the_cursor_stays() {
    // Key mutation: the cursor-in-region check is dropped.
    let mut fx = rows4();
    fx.margins(1, 2, 0, 3);
    fx.at(3, 1);
    fx.term.screen_state_mut().cursor.pending_wrap = false;
    fx.run(|cx| edit::insert_lines(cx, 1));
    assert_eq!(fx.rows(), ["aaaa", "bbbb", "cccc", "dddd"]);
    assert_eq!(fx.cursor(), (3, 1, false));
}

#[test]
fn counts_are_clamped_to_the_rows_below_the_cursor() {
    // Key mutation: the count is not clamped.
    let mut fx = rows4();
    fx.at(2, 0);
    fx.run(|cx| edit::delete_lines(cx, u16::MAX));
    assert_eq!(fx.rows(), ["aaaa", "bbbb", "", ""]);
    fx.run(|cx| edit::insert_lines(cx, u16::MAX));
    assert_eq!(fx.rows(), ["aaaa", "bbbb", "", ""]);
}

#[test]
fn lines_inside_margins_leave_the_rows_outside_alone() {
    let mut fx = rows4();
    fx.margins(1, 2, 0, 3);
    fx.at(1, 0);
    fx.run(|cx| edit::insert_lines(cx, 1));
    assert_eq!(fx.rows(), ["aaaa", "", "bbbb", "dddd"]);
}

#[test]
fn the_hook_hears_il_and_dl_with_their_cause_only_for_margin_scrolls() {
    let mut fx = rows4();
    let mut rec = Recorder::default();
    fx.at(0, 0);
    fx.run_hook(&mut rec, |cx| edit::insert_lines(cx, 1));
    assert!(rec.before.is_empty());
    fx.margins(1, 3, 0, 3);
    fx.at(2, 0);
    fx.run_hook(&mut rec, |cx| edit::delete_lines(cx, 1));
    assert_eq!(rec.before, [(ScrollCause::DeleteLines, -1, 1, 3)]);
}

#[test]
fn new_lines_take_the_pen_background() {
    let mut fx = rows4();
    fx.term
        .screen_state_mut()
        .pen
        .style
        .set(|s| s.bg = Color::Palette(6));
    fx.at(1, 0);
    fx.run(|cx| edit::insert_lines(cx, 1));
    assert_eq!(fx.bg(1, 0), Color::Palette(6));
}

fn six() -> Fx {
    let mut fx = Fx::new(3, 6);
    fx.rows_from(&["abcdef", "ghijkl", "mnopqr"]);
    fx
}

#[test]
fn insert_columns_shifts_every_row_of_the_region() {
    let mut fx = six();
    fx.at(1, 2);
    fx.run(|cx| edit::insert_columns(cx, 1));
    assert_eq!(fx.rows(), ["ab cde", "gh ijk", "mn opq"]);
    assert_eq!(fx.cursor(), (1, 2, false));
    fx.ok();
}

#[test]
fn delete_columns_pulls_every_row_of_the_region() {
    let mut fx = six();
    fx.at(1, 2);
    fx.run(|cx| edit::delete_columns(cx, 2));
    assert_eq!(fx.rows(), ["abef", "ghkl", "mnqr"]);
}

#[test]
fn columns_stay_inside_the_vertical_margins() {
    let mut fx = six();
    fx.margins(1, 2, 0, 5);
    fx.at(1, 2);
    fx.run(|cx| edit::insert_columns(cx, 1));
    assert_eq!(fx.rows(), ["abcdef", "gh ijk", "mn opq"]);
}

#[test]
fn columns_do_nothing_with_the_cursor_outside_the_region() {
    // Key mutation: the cursor-in-region check is dropped.
    let mut fx = six();
    fx.margins(1, 2, 0, 5);
    fx.at(0, 2);
    fx.run(|cx| edit::delete_columns(cx, 1));
    assert_eq!(fx.rows(), ["abcdef", "ghijkl", "mnopqr"]);
}

#[test]
fn a_huge_column_count_is_clamped() {
    let mut fx = six();
    fx.at(0, 1);
    fx.run(|cx| edit::delete_columns(cx, u16::MAX));
    assert_eq!(fx.rows(), ["a", "g", "m"]);
}

#[test]
fn columns_clear_pending_wrap_and_a_delete_ends_every_rows_soft_wrap() {
    let mut fx = six();
    fx.screens
        .get_mut(crate::storage::ScreenKey::Primary)
        .grid_mut()
        .set_row_flags(1, RowFlags::EMPTY.with_wrap(true));
    fx.at(0, 5);
    fx.term.screen_state_mut().cursor.pending_wrap = true;
    fx.run(|cx| edit::insert_columns(cx, 1));
    assert!(!fx.cursor().2);
    // Key mutation: DECIC clears `wrap` (it is an insert), or DECDC keeps it.
    assert!(fx.wrapped(1));
    fx.run(|cx| edit::delete_columns(cx, 1));
    assert!(!fx.wrapped(1));
}

#[test]
fn delete_chars_ends_the_soft_wrap_of_its_row() {
    // Key mutation: DCH keeps `wrap` (and the next row's continuation) like an insert does.
    let mut fx = eight();
    let g = fx
        .screens
        .get_mut(crate::storage::ScreenKey::Primary)
        .grid_mut();
    g.set_row_flags(0, RowFlags::EMPTY.with_wrap(true));
    g.set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
    fx.at(0, 1);
    fx.run(|cx| edit::delete_chars(cx, 1));
    assert!(!fx.wrapped(0));
    assert!(!fx.continuation(1));
}
