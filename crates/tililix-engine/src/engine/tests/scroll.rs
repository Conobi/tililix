//! Scrolling. Key mutations: the pen background missing from new rows; the hook called for a full-width top scroll;
//! the count not clamped to the region.

use super::Fx;
use crate::engine::modes::Mode;
use crate::engine::scroll::{self, DisplayErase, GraphicsHook, RegionScroll, ScrollCause};
use crate::parser::ScrollOp;
use crate::storage::{Color, RowPrompt, Screen, ScrollReport, Semantic};

#[derive(Default)]
pub(super) struct Recorder {
    pub(super) before: Vec<(ScrollCause, i16, u16, u16)>,
    pub(super) after: usize,
    pub(super) erased: Vec<DisplayErase>,
}

impl GraphicsHook for Recorder {
    fn before_region_scroll(&mut self, _s: &mut Screen, scroll: &RegionScroll) {
        self.before.push((
            scroll.cause,
            scroll.delta,
            scroll.region.top,
            scroll.region.bottom,
        ));
    }
    fn after_region_scroll(&mut self, _s: &mut Screen, _r: &ScrollReport) {
        self.after += 1;
    }
    fn display_erased(&mut self, _s: &mut Screen, e: DisplayErase) {
        self.erased.push(e);
    }
}

fn four() -> Fx {
    let mut fx = Fx::new(4, 4);
    fx.rows_from(&["aaaa", "bbbb", "cccc", "dddd"]);
    fx
}

#[test]
fn scroll_up_moves_rows_and_blanks_the_bottom() {
    let mut fx = four();
    fx.run(|cx| scroll::scroll(cx, ScrollOp::Up(1)));
    assert_eq!(fx.rows(), ["bbbb", "cccc", "dddd", ""]);
    fx.ok();
}

#[test]
fn scroll_down_moves_rows_and_blanks_the_top() {
    let mut fx = four();
    fx.run(|cx| scroll::scroll(cx, ScrollOp::Down(2)));
    assert_eq!(fx.rows(), ["", "", "aaaa", "bbbb"]);
}

#[test]
fn scrolling_keeps_the_cursor_and_the_pending_wrap() {
    let mut fx = four();
    fx.at(1, 3);
    fx.term.screen_state_mut().cursor.pending_wrap = true;
    fx.run(|cx| scroll::scroll(cx, ScrollOp::Up(1)));
    assert_eq!(fx.cursor(), (1, 3, true));
}

#[test]
fn a_huge_count_is_clamped_to_the_region() {
    // Key mutation: the count is passed to storage unclamped (and the hook reports it).
    let mut fx = four();
    fx.margins(1, 2, 0, 3);
    let mut rec = Recorder::default();
    fx.run_hook(&mut rec, |cx| scroll::scroll(cx, ScrollOp::Up(u16::MAX)));
    assert_eq!(fx.rows(), ["aaaa", "", "", "dddd"]);
    assert_eq!(rec.before, [(ScrollCause::ScrollUp, -2, 1, 2)]);
    assert_eq!(rec.after, 1);
}

#[test]
fn new_rows_take_the_pen_background_only() {
    // Key mutation: the fill is `Fill::BLANK`.
    let mut fx = four();
    fx.term.screen_state_mut().pen.style.set(|s| {
        s.bg = Color::Palette(2);
        s.fg = Color::Palette(5);
    });
    fx.run(|cx| scroll::scroll(cx, ScrollOp::Up(1)));
    assert_eq!(fx.bg(3, 0), Color::Palette(2));
    assert_eq!(fx.bg(3, 3), Color::Palette(2));
    assert_eq!(fx.bg(0, 0), Color::Default);
}

#[test]
fn the_hook_skips_a_scroll_of_the_whole_screen() {
    // Key mutation: the hook is called for every scroll.
    let mut fx = four();
    let mut rec = Recorder::default();
    fx.run_hook(&mut rec, |cx| scroll::scroll(cx, ScrollOp::Up(1)));
    assert!(rec.before.is_empty() && rec.after == 0);
    fx.margins(0, 3, 1, 2);
    fx.run_hook(&mut rec, |cx| scroll::scroll(cx, ScrollOp::Down(1)));
    assert_eq!(rec.before, [(ScrollCause::ScrollDown, 1, 0, 3)]);
}

#[test]
fn index_moves_down_and_scrolls_at_the_bottom_margin() {
    let mut fx = four();
    fx.at(1, 2);
    fx.run(scroll::index);
    assert_eq!(fx.cursor(), (2, 2, false));
    fx.at(3, 2);
    fx.run(scroll::index);
    assert_eq!(fx.rows(), ["bbbb", "cccc", "dddd", ""]);
    assert_eq!(fx.cursor(), (3, 2, false));
    fx.ok();
}

#[test]
fn index_inside_a_margin_region_scrolls_only_the_region() {
    let mut fx = four();
    fx.margins(1, 2, 0, 3);
    fx.at(2, 0);
    let mut rec = Recorder::default();
    fx.run_hook(&mut rec, scroll::index);
    assert_eq!(fx.rows(), ["aaaa", "cccc", "", "dddd"]);
    assert_eq!(rec.before, [(ScrollCause::Index, -1, 1, 2)]);
}

#[test]
fn index_below_the_bottom_margin_moves_down_and_stays_on_the_last_row() {
    let mut fx = four();
    fx.margins(0, 1, 0, 3);
    fx.at(2, 0);
    fx.run(scroll::index);
    assert_eq!(fx.cursor().0, 3);
    fx.run(scroll::index);
    assert_eq!(fx.cursor().0, 3);
    assert_eq!(fx.rows(), ["aaaa", "bbbb", "cccc", "dddd"]);
}

#[test]
fn index_at_the_bottom_outside_the_column_band_does_not_scroll() {
    // Key mutation: the column check is dropped.
    let mut fx = four();
    fx.margins(0, 3, 1, 2);
    fx.at(3, 0);
    fx.run(scroll::index);
    assert_eq!(fx.rows(), ["aaaa", "bbbb", "cccc", "dddd"]);
}

#[test]
fn reverse_index_scrolls_down_at_the_top_and_keeps_the_pending_wrap() {
    let mut fx = four();
    fx.at(0, 3);
    fx.term.screen_state_mut().cursor.pending_wrap = true;
    let mut rec = Recorder::default();
    fx.margins(0, 2, 0, 3);
    fx.run_hook(&mut rec, scroll::reverse_index);
    assert_eq!(fx.rows(), ["", "aaaa", "bbbb", "dddd"]);
    assert_eq!(fx.cursor(), (0, 3, true));
    assert_eq!(rec.before, [(ScrollCause::ReverseIndex, 1, 0, 2)]);
}

#[test]
fn next_line_is_index_then_carriage_return() {
    let mut fx = four();
    fx.at(1, 2);
    fx.run(scroll::next_line);
    assert_eq!(fx.cursor(), (2, 0, false));
}

#[test]
fn linefeed_keeps_the_column_unless_lnm_is_set() {
    let mut fx = four();
    fx.at(1, 2);
    fx.run(scroll::linefeed);
    assert_eq!(fx.cursor(), (2, 2, false));
    fx.term.modes.set(Mode::Linefeed, true);
    fx.run(scroll::linefeed);
    assert_eq!(fx.cursor(), (3, 0, false));
}

#[test]
fn back_index_inserts_a_column_at_the_left_margin_and_moves_left_elsewhere() {
    let mut fx = four();
    fx.margins(0, 3, 1, 3);
    fx.at(0, 1);
    fx.run(scroll::back_index);
    assert_eq!(fx.text(0), "a aa");
    fx.at(0, 3);
    fx.run(scroll::back_index);
    assert_eq!(fx.cursor(), (0, 2, false));
}

#[test]
fn forward_index_deletes_a_column_at_the_right_margin_and_moves_right_elsewhere() {
    let mut fx = four();
    fx.margins(0, 3, 1, 3);
    fx.at(0, 3);
    fx.run(scroll::forward_index);
    assert_eq!(fx.text(0), "aaa");
    assert_eq!(fx.cursor(), (0, 3, false));
    fx.at(0, 1);
    fx.run(scroll::forward_index);
    assert_eq!(fx.cursor(), (0, 2, false));
}

#[test]
fn a_prompt_pen_marks_the_new_row_a_continuation() {
    // Key mutation: the bookkeeping is skipped when the cursor only moves.
    let mut fx = four();
    fx.term.screen_state_mut().pen.semantic = Semantic::Prompt;
    fx.at(0, 0);
    fx.run(scroll::index);
    assert_eq!(fx.prompt(1), RowPrompt::Continuation);
    assert_eq!(fx.prompt(0), RowPrompt::None);
}

#[test]
fn the_bookkeeping_runs_on_the_stay_path_too() {
    let mut fx = four();
    fx.margins(0, 3, 1, 2);
    fx.term.screen_state_mut().pen.semantic = Semantic::Input;
    fx.at(3, 0);
    fx.run(scroll::index);
    assert_eq!(fx.prompt(3), RowPrompt::Continuation);
}

#[test]
fn a_clear_to_end_of_line_flag_ends_the_mark_at_the_index_without_marking_the_row() {
    // Key mutation: the flag is ignored and the row is marked.
    let mut fx = four();
    {
        let pen = &mut fx.term.screen_state_mut().pen;
        pen.semantic = Semantic::Prompt;
        pen.semantic_clear_eol = true;
    }
    fx.run(scroll::index);
    let pen = &fx.term.screen_state().pen;
    assert_eq!(pen.semantic, Semantic::Output);
    assert!(!pen.semantic_clear_eol);
    assert_eq!(fx.prompt(1), RowPrompt::None);
}

#[test]
fn output_pen_and_reverse_index_leave_the_rows_unmarked() {
    // Key mutation: the bookkeeping never returns early for the output pen.
    let mut fx = four();
    fx.run(scroll::index);
    assert_eq!(fx.prompt(1), RowPrompt::None);
    fx.term.screen_state_mut().pen.semantic = Semantic::Prompt;
    fx.at(2, 0);
    fx.run(scroll::reverse_index);
    assert_eq!(fx.prompt(1), RowPrompt::None);
}

#[test]
fn a_scroll_down_ends_the_soft_wraps_but_an_index_keeps_them() {
    // Key mutation: the shift keeps the flags of the rows it moves (SD), or clears them for an index (IND).
    let mut fx = four();
    fx.screens
        .get_mut(crate::storage::ScreenKey::Primary)
        .grid_mut()
        .set_row_flags(0, crate::storage::RowFlags::EMPTY.with_wrap(true));
    fx.run(|cx| scroll::scroll(cx, ScrollOp::Down(1)));
    assert!(!fx.wrapped(0) && !fx.wrapped(1));

    let mut fx = four();
    fx.margins(1, 3, 0, 3);
    fx.screens
        .get_mut(crate::storage::ScreenKey::Primary)
        .grid_mut()
        .set_row_flags(2, crate::storage::RowFlags::EMPTY.with_wrap(true));
    fx.at(3, 0);
    fx.run(scroll::index);
    assert!(fx.wrapped(1), "the row rotated up with its flag");
}

#[test]
fn a_scroll_up_of_a_top_anchored_region_keeps_the_flags_of_the_rows_it_moves() {
    // Key mutation: every margin scroll up clears the soft wraps, though a region at row 0 of the primary
    // screen rotates its rows like the whole screen does.
    let mut rig = crate::engine::rig::Rig::new(5, 5);
    rig.feed(b"abcdefghijklmno\x1b[1;4r\x1b[H\x1b[S");
    assert!(rig.row_wrapped(0), "row 1 moved up with its wrap");
    let mut rig = crate::engine::rig::Rig::new(5, 5);
    rig.feed(b"abcdefghijklmno\x1b[2;5r\x1b[2;1H\x1b[S");
    assert!(
        !rig.row_wrapped(1),
        "a region below row 0 ends the soft wraps"
    );
}
