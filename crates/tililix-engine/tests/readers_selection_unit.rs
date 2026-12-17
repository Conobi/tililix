//! Word and line bounds: the old widget's rules on the engine's cell offsets.

mod selection_support;
use selection_support::*;
use tililix_engine::readers::selection::{
    Granularity::{Line, Word},
    LINE_RADIUS_CELLS,
};
use tililix_engine::storage::ScreenKey;

fn offs(p: &Pane) -> (u32, u32) {
    let (a, b) = p.span().expect("a span");
    assert_eq!(a.line, b.line, "one line");
    (a.off, b.off)
}

#[test]
fn a_word_is_a_run_of_word_characters() {
    let mut p = Pane::new(4, 40);
    p.feed("ls -la ~/src/a.rs|grep x");
    for (col, want) in [(1, (0, 1)), (4, (3, 5)), (10, (8, 16)), (17, (17, 17))] {
        p.press(p.hit(0, col), Word).expect("a press");
        assert_eq!(offs(&p), want, "col {col}");
    }
    p.release();
}

#[test]
fn a_url_is_one_word_and_equals_and_at_split_words() {
    let mut p = Pane::new(4, 40);
    p.feed("see https://host/x?a=1&b#c now");
    p.press(p.hit(0, 8), Word).expect("a press");
    assert_eq!(offs(&p), (4, 19));
    p.press(p.hit(0, 22), Word).expect("a press");
    assert_eq!(offs(&p), (21, 25));
    p.release();
}

/// Catches: the `press` flag inverted (a drag step on a blank cell is in the gesture file).
#[test]
fn a_press_on_a_blank_cell_takes_the_line() {
    let mut p = Pane::new(4, 20);
    p.feed("ab cd");
    p.press(p.hit(0, 2), Word).expect("a press");
    assert_eq!(offs(&p), (0, 19), "the line to the row end");
    p.press(p.hit(0, 1), Word).expect("a press");
    assert_eq!(offs(&p), (0, 1));
    p.release();
}

/// Catches: a line end at the text end (the highlight would stop short of the row end).
#[test]
fn a_line_selects_every_row_of_a_soft_wrapped_line_to_the_end_of_the_last_row() {
    let mut p = Pane::new(4, 10);
    p.feed("abcdefghijklmnopqrstuvw");
    p.press(p.hit(2, 1), Line).expect("a press");
    assert_eq!(offs(&p), (0, 29));
    let (a, b) = p.span().expect("a span");
    assert_eq!(a.line, b.line, "one line");
    p.release();
}

#[test]
fn a_wide_character_is_one_word_and_its_offsets_count_both_cells() {
    let mut p = Pane::new(4, 20);
    p.feed("日本語 text");
    p.press(p.hit(0, 1), Word).expect("a press");
    assert_eq!(offs(&p), (0, 5));
    p.press(p.hit(0, 8), Word).expect("a press");
    assert_eq!(offs(&p), (7, 10));
    p.release();
}

#[test]
fn a_word_in_history_is_found_through_the_block_cache() {
    let mut p = Pane::new(3, 20).small_blocks();
    p.feed("alpha beta");
    p.lines(40, "x");
    p.settle();
    p.press(p.stored_hit(0, 7), Word).expect("a press");
    assert_eq!(offs(&p), (6, 9));
    p.press(p.stored_hit(0, 2), Line).expect("a press");
    assert_eq!(offs(&p), (0, 19));
    p.release();
}

/// Catches: a window of 4,097 or 4,095 cells.
#[test]
fn a_word_crossing_the_window_edge_is_cut_at_the_window() {
    assert_eq!(LINE_RADIUS_CELLS, 4096);
    let mut p = Pane::new(4, 80);
    p.feed(&"a".repeat(10_000));
    let at = p.cell(3, 40).off;
    assert_eq!(at, 9_960);
    p.press(p.hit(3, 40), Word).expect("a press");
    assert_eq!(offs(&p), (at - LINE_RADIUS_CELLS, 9_999));
    p.press(p.hit(3, 40), Line).expect("a press");
    assert_eq!(offs(&p), (0, 9_999));
    p.release();
}

#[test]
fn a_hostile_one_mib_line_press_reads_a_bounded_window() {
    let mut p = Pane::new(24, 80);
    p.feed(&"a".repeat(1 << 20));
    p.feed(&"b".repeat(80));
    let at = p.cell(23, 10).off;
    p.press(p.hit(23, 10), Word).expect("a press");
    let (a, b) = p.span().expect("a span");
    assert!(b.off - a.off <= 2 * LINE_RADIUS_CELLS, "{a:?} {b:?}");
    assert!(a.off <= at && at <= b.off);
    assert!(p.cache.bytes() <= p.cache.budget());
    p.release();
}

#[test]
fn a_press_past_the_text_of_a_line_takes_the_line() {
    let mut p = Pane::new(4, 20);
    p.feed("ab");
    p.press(p.hit(0, 15), Word).expect("a press");
    assert_eq!(offs(&p), (0, 19));
    p.press(p.hit(2, 0), Line).expect("a press");
    assert_eq!(offs(&p), (0, 19));
    assert_eq!(p.span().expect("a span").0.line, p.cell(2, 0).line);
    p.release();
}

/// Catches: a press lost to a corrupt block.
#[test]
fn a_read_failure_degrades_to_the_cell() {
    let mut p = Pane::new(3, 20).small_blocks();
    p.lines(40, "x");
    p.settle();
    p.rig
        .screens_mut()
        .get_mut(ScreenKey::Primary)
        .frozen_mut()
        .debug_corrupt_block(0);
    p.lines(16, "z");
    p.settle();
    let p0 = p.stored(0, 0);
    for g in [Word, Line] {
        p.press(p.stored_hit(0, 0), g).expect("a press");
        assert_eq!(p.span(), Some((p0, p0)), "{g:?}");
    }
    p.release();
}

#[test]
fn a_blank_cell_between_words_is_not_part_of_a_word() {
    let mut p = Pane::new(4, 20);
    p.feed("a  b");
    p.press(p.hit(0, 0), Word).expect("a press");
    assert_eq!(offs(&p), (0, 0));
    p.press(p.hit(0, 3), Word).expect("a press");
    assert_eq!(offs(&p), (3, 3));
    p.release();
}
