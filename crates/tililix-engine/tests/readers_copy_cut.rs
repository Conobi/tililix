mod copy_support;
mod selection_support;

use copy_support::*;
use selection_support::Pane;
use tililix_engine::readers::copy::{CopyError, CopyLimits};
use tililix_engine::readers::selection::Granularity::{Char, Line, Word};

fn pane() -> Pane {
    let mut p = Pane::new(5, 20);
    p.feed("alpha beta\r\n  gamma  \r\n\r\ndelta");
    p
}

#[test]
fn a_range_inside_one_row_copies_its_cells_inclusive() {
    let mut p = pane();
    select_live(&mut p, (0, 6), (0, 9));
    assert_eq!(copy_text(&mut p).unwrap().as_deref(), Some("beta"));
    // equal ends: the one cell
    select_live(&mut p, (0, 0), (0, 0));
    assert_eq!(copy_text(&mut p).unwrap().as_deref(), Some("a"));
}

#[test]
fn rows_join_with_newlines_blank_lines_stay_and_trailing_blanks_go() {
    let mut p = pane();
    select_live(&mut p, (0, 0), (3, 19));
    assert_eq!(
        copy_text(&mut p).unwrap().as_deref(),
        Some("alpha beta\n  gamma\n\ndelta")
    );
}

#[test]
fn trailing_blank_lines_of_the_range_are_dropped() {
    let mut p = pane();
    select_live(&mut p, (1, 0), (4, 19));
    assert_eq!(
        copy_text(&mut p).unwrap().as_deref(),
        Some("  gamma\n\ndelta")
    );
    select_live(&mut p, (1, 0), (2, 5));
    assert_eq!(copy_text(&mut p).unwrap().as_deref(), Some("  gamma"));
}

#[test]
fn only_blanks_is_none() {
    let mut p = pane();
    select_live(&mut p, (2, 0), (2, 19));
    assert_eq!(copy_text(&mut p).unwrap(), None);
    select_live(&mut p, (4, 0), (4, 19));
    assert_eq!(copy_text(&mut p).unwrap(), None);
}

#[test]
fn soft_wrapped_rows_copy_without_a_newline() {
    let mut p = Pane::new(5, 10);
    p.feed("0123456789abcdefghij0123");
    select_live(&mut p, (0, 0), (2, 3));
    assert_eq!(
        copy_text(&mut p).unwrap().as_deref(),
        Some("0123456789abcdefghij0123")
    );
}

#[test]
fn a_wide_character_is_taken_whole_from_either_half() {
    let mut p = Pane::new(3, 10);
    p.feed("a日b");
    select_live(&mut p, (0, 2), (0, 2)); // the tail of 日
    assert_eq!(copy_text(&mut p).unwrap().as_deref(), Some("日"));
    select_live(&mut p, (0, 0), (0, 1)); // ends on the head of 日
    assert_eq!(copy_text(&mut p).unwrap().as_deref(), Some("a日"));
}

#[test]
fn a_kitty_placeholder_cell_is_a_blank() {
    let mut p = Pane::new(3, 12);
    p.feed("x\u{10EEEE}y");
    select_live(&mut p, (0, 0), (0, 2));
    assert_eq!(copy_text(&mut p).unwrap().as_deref(), Some("x y"));
}

#[test]
fn granularity_does_not_change_the_text_of_a_span() {
    let mut p = pane();
    let hit = p.hit(0, 7);
    p.press(hit, Word).unwrap();
    assert_eq!(copy_text(&mut p).unwrap().as_deref(), Some("beta"));
    let hit = p.hit(1, 4);
    p.press(hit, Line).unwrap();
    assert_eq!(copy_text(&mut p).unwrap().as_deref(), Some("  gamma"));
    let _ = Char;
}

#[test]
fn ends_far_outside_the_text_clamp() {
    let mut p = pane();
    select(&mut p, (0, 0), (1, u32::MAX));
    assert_eq!(
        copy_text(&mut p).unwrap().as_deref(),
        Some("alpha beta\n  gamma")
    );
}

#[test]
fn a_cleared_selection_copies_nothing_and_a_missing_one_too() {
    let mut p = pane();
    select_live(&mut p, (0, 0), (0, 3));
    p.feed("\x1b[?1049h"); // alternate screen: the selection is released on the next sync
    assert_eq!(copy_text(&mut p).unwrap(), None);
    let mut q = Pane::new(3, 10);
    q.press(q.hit(0, 0), Char).unwrap(); // a press without a drag has no span
    assert_eq!(copy_text(&mut q).unwrap(), None);
}

#[test]
fn the_copy_keeps_the_selection() {
    let mut p = pane();
    select_live(&mut p, (0, 0), (0, 3));
    let before = p.span();
    copy_text(&mut p).unwrap();
    assert_eq!(p.span(), before);
}

#[test]
fn a_tail_longer_than_one_cut_is_cut_again_and_copies_the_same_text() {
    let mut p = Pane::new(5, 20);
    p.lines(200, "some text on every row ");
    select(&mut p, (0, 0), (150, 5));
    let whole = copy_text(&mut p).unwrap().unwrap();
    let lim = CopyLimits {
        tail_bytes: 256,
        ..CopyLimits::default()
    };
    let cut = take(&mut p, lim).unwrap().unwrap();
    assert!(cut.tail_pending(), "one cut holds a few lines only");
    assert_eq!(
        copy_limited(&mut p, lim).unwrap().as_deref(),
        Some(whole.as_str())
    );
    assert_eq!(whole.lines().count(), 151);
}

#[test]
fn a_cut_tail_is_not_finished_without_the_lock() {
    let mut p = Pane::new(5, 20);
    p.lines(200, "some text on every row ");
    select(&mut p, (0, 0), (150, 5));
    let lim = CopyLimits {
        tail_bytes: 256,
        ..CopyLimits::default()
    };
    let cut = take(&mut p, lim).unwrap().unwrap();
    assert_eq!(cut.finish(&mut cache()), Err(CopyError::Retry));
}

#[test]
fn concealed_text_copies_as_its_characters() {
    let mut p = Pane::new(3, 20);
    p.feed("\x1b[8mhidden\x1b[0m");
    select_live(&mut p, (0, 0), (0, 5));
    assert_eq!(copy_text(&mut p).unwrap().as_deref(), Some("hidden"));
}

#[test]
fn a_selection_from_the_anchor_spans_the_whole_history() {
    let mut p = Pane::new(5, 20).small_blocks();
    p.lines(60, "row ");
    p.settle();
    let stored = p.screen().history_state().lines;
    select(&mut p, (0, 0), (stored + 4, u32::MAX));
    let text = copy_text(&mut p).unwrap().unwrap();
    assert_eq!(
        text.lines().count(),
        61,
        "the empty first line, 60 rows, no trailing blank"
    );
    assert!(
        text.starts_with("\nrow 0\nrow 1\n") && text.ends_with("row 59"),
        "{:?}",
        &text[..20]
    );
}

#[test]
fn output_and_resizes_below_the_limit_keep_the_selected_text() {
    let mut p = Pane::new(5, 20);
    p.feed("one two three\r\nfour five six");
    select_live(&mut p, (0, 4), (1, 3));
    let want = copy_text(&mut p).unwrap();
    assert_eq!(want.as_deref(), Some("two three\nfour"));
    p.feed("\r\nmore output\r\nand more");
    p.rig.resize(5, 30).unwrap();
    p.sync();
    assert_eq!(copy_text(&mut p).unwrap(), want);
}

#[test]
fn the_cut_is_send() {
    fn is_send<T: Send>() {}
    is_send::<tililix_engine::readers::copy::CopyCut>();
}
