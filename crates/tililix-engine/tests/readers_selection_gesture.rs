//! Presses and drags: click resolution, anchors, quota, equal writes.

mod selection_support;
use selection_support::*;
use tililix_engine::readers::selection::Hit;
use tililix_engine::readers::selection::{
    Granularity::{Char, Line, Word},
    Selection, SelectionError, Synced,
};
use tililix_engine::storage::{AnchorPolicy, ScreenKey, HOST_ANCHORS};

/// Takes `n` host slots on the primary screen, as a view anchor or a second selection would.
fn occupy(p: &mut Pane, n: usize) {
    let at = p.cell(0, 0);
    let screen = p.rig.screens_mut().get_mut(ScreenKey::Primary);
    for _ in 0..n {
        screen
            .track_host(at, AnchorPolicy::DropOnChange)
            .expect("a free host slot");
    }
}

/// Catches: a char press that highlights at once.
#[test]
fn a_char_press_tracks_the_origin_and_shows_nothing() {
    let mut p = Pane::new(4, 20);
    p.feed("hello");
    p.press(p.hit(0, 2), Char).expect("a press");
    let sel = p.sel.as_ref().expect("a selection");
    assert_eq!(sel.span(), None);
    assert!(sel.has_origin());
    assert_eq!(p.anchors(), 2);
    p.release();
}

#[test]
fn a_word_press_selects_the_word_and_tracks_four_anchors() {
    let mut p = Pane::new(4, 20);
    p.feed("hello world");
    p.press(p.hit(0, 7), Word).expect("a press");
    let (a, b) = p.span().expect("a span");
    assert_eq!((a.off, b.off), (6, 10));
    assert_eq!(p.anchors(), 4);
    assert_eq!(p.text(), Some("world".into()));
    p.release();
}

#[test]
fn a_line_press_selects_the_whole_logical_line() {
    let mut p = Pane::new(4, 20);
    p.feed("one\r\ntwo");
    p.press(p.hit(1, 1), Line).expect("a press");
    let (a, b) = p.span().expect("a span");
    assert_eq!(a.line, b.line);
    assert_eq!((a.off, b.off), (0, 19));
    assert_eq!(p.text(), Some("two".into()));
    p.release();
}

#[test]
fn a_new_press_leaves_the_old_selection_until_it_is_released() {
    let mut p = Pane::new(4, 20);
    p.feed("hello world");
    let (h1, h2) = (p.hit(0, 1), p.hit(0, 7));
    let set = p.rig.screens_mut();
    let first = Selection::start(set, ScreenKey::Primary, h1, Word, &mut p.cache).expect("start");
    let second = Selection::start(set, ScreenKey::Primary, h2, Word, &mut p.cache).expect("start");
    let held =
        |set: &tililix_engine::storage::ScreenSet| set.get(ScreenKey::Primary).anchor_count();
    assert_eq!(held(set), 8);
    first.release(set);
    assert_eq!(held(set), 4);
    second.release(set);
    assert_eq!(held(set), 0);
}

#[test]
fn start_refused_at_the_host_quota_keeps_the_old_selection_and_leaks_nothing() {
    let mut p = Pane::new(4, 20);
    p.feed("hello world");
    p.press(p.hit(0, 1), Word).expect("a press");
    occupy(&mut p, HOST_ANCHORS - 4);
    let (span, text) = (p.span(), p.text());
    assert_eq!(p.press(p.hit(0, 7), Word), Err(SelectionError::Full));
    assert_eq!(p.anchors(), HOST_ANCHORS);
    assert_eq!((p.span(), p.text()), (span, text));
    p.release();
}

/// Catches: `track_pair` without rollback.
#[test]
fn start_rolls_back_the_first_anchor_when_the_second_is_refused() {
    let mut p = Pane::new(4, 20);
    p.feed("hello");
    occupy(&mut p, HOST_ANCHORS - 1);
    assert_eq!(p.press(p.hit(0, 2), Char), Err(SelectionError::Full));
    assert_eq!(p.anchors(), HOST_ANCHORS - 1);
    assert!(p.sel.is_none());
}

#[test]
fn a_press_on_the_other_screen_than_the_active_one_is_gone() {
    let mut p = Pane::new(4, 20);
    p.feed("hello");
    let hit = p.hit(0, 2);
    let r = Selection::start(
        p.rig.screens_mut(),
        ScreenKey::Alternate,
        hit,
        Char,
        &mut p.cache,
    );
    assert_eq!(r.err(), Some(SelectionError::Gone));
    assert_eq!(p.anchors(), 0);
}

/// Catches: trusting the frame's `pos` after the epoch moved.
#[test]
fn a_click_on_a_held_frame_finds_its_row_by_uid() {
    let mut p = Pane::new(6, 20);
    p.feed("r0\r\nr1\r\nr2\r\nr3");
    let h = p.hit(2, 0);
    p.feed("\x1b[1;1H\x1b[L");
    assert_ne!(h.frame_live_epoch, p.screen().live_epoch());
    p.press(h, Word).expect("a press");
    assert_eq!(p.text(), Some("r2".into()), "never r1");
    p.release();
}

/// Catches: accepting a `Live` place for a vanished uid.
#[test]
fn a_click_on_a_deleted_row_is_gone_never_another_row() {
    let mut p = Pane::new(6, 20);
    p.feed("r0\r\nr1\r\nr2\r\nr3");
    let h = p.hit(2, 0);
    p.feed("\x1b[3;1H\x1b[M");
    assert_eq!(p.press(h, Word), Err(SelectionError::Gone));
    assert_eq!(p.anchors(), 0);
}

#[test]
fn a_click_on_a_row_that_scrolled_into_history_keeps_its_text() {
    let mut p = Pane::new(3, 20);
    p.feed("r0\r\nr1");
    let h = p.hit(0, 0);
    p.feed("\r\nr2\r\nr3\r\nr4");
    p.feed("\x1b[1;1H\x1b[L");
    assert_ne!(h.frame_live_epoch, p.screen().live_epoch());
    p.press(h, Word).expect("a press");
    assert_eq!(p.text(), Some("r0".into()));
    p.release();
}

#[test]
fn a_click_on_a_frozen_row_survives_an_epoch_bump() {
    let mut p = Pane::history();
    let h = p.stored_hit(1, 0);
    p.rig.resize(5, 30).expect("a resize");
    p.press(h, Word).expect("a press");
    assert_eq!(p.text(), Some("B".into()));
    p.release();
}

#[test]
fn a_click_below_the_oldest_kept_line_is_gone() {
    let mut p = Pane::history();
    let h = p.stored_hit(0, 0);
    p.feed("\x1b[3J");
    assert_eq!(p.press(h, Char), Err(SelectionError::Gone));
}

#[test]
fn a_click_with_an_unchanged_epoch_is_never_refused_for_age() {
    let mut p = Pane::new(3, 20);
    p.feed("r0");
    let h = p.hit(0, 0);
    p.lines(5, "x");
    assert_eq!(h.frame_live_epoch, p.screen().live_epoch());
    p.press(h, Word).expect("a press");
    assert_eq!(p.text(), Some("r0".into()));
    p.release();
}

/// Catches: a drag that untracks and tracks (handle churn, a slot at risk) or moves the wrong end.
#[test]
fn a_char_drag_moves_only_the_free_end_and_keeps_the_handles() {
    let mut p = Pane::new(4, 20);
    p.feed("abcdefghij");
    p.press(p.hit(0, 2), Char).expect("a press");
    p.extend(p.hit(0, 8), Char).expect("a step");
    let handles: Vec<_> = p.sel.as_ref().expect("a selection").anchors().collect();
    assert_eq!(handles.len(), 4);
    for (col, want) in [(8, (2, 8)), (9, (2, 9)), (5, (2, 5))] {
        p.extend(p.hit(0, col), Char).expect("a step");
        let (a, b) = p.span().expect("a span");
        assert_eq!((a.off, b.off), want);
        let now: Vec<_> = p.sel.as_ref().expect("a selection").anchors().collect();
        assert_eq!(now, handles);
    }
    assert_eq!(p.anchors(), 4);
    p.release();
}

#[test]
fn a_drag_back_to_the_pressed_cell_selects_that_one_cell() {
    let mut p = Pane::new(4, 20);
    p.feed("abcdefghij");
    p.press(p.hit(0, 2), Char).expect("a press");
    p.extend(p.hit(0, 2), Char).expect("a step");
    let c = p.cell(0, 2);
    assert_eq!(p.span(), Some((c, c)));
    p.release();
}

#[test]
fn a_word_drag_selects_the_hull_of_the_origin_word_and_the_word_under_the_pointer() {
    let mut p = Pane::new(4, 20);
    p.feed("aa bb cc dd");
    p.press(p.hit(0, 4), Word).expect("a press");
    for (col, want) in [(4, (3, 4)), (10, (3, 10)), (0, (0, 4)), (4, (3, 4))] {
        p.extend(p.hit(0, col), Word).expect("a step");
        let (a, b) = p.span().expect("a span");
        assert_eq!((a.off, b.off), want, "col {col}");
    }
    p.release();
}

#[test]
fn a_line_drag_covers_both_lines() {
    let mut p = Pane::new(4, 20);
    p.feed("one two\r\nthree four");
    p.press(p.hit(0, 1), Line).expect("a press");
    p.extend(p.hit(1, 1), Line).expect("a step");
    let (a, b) = p.span().expect("a span");
    assert_ne!(a.line, b.line);
    let text = p.text().expect("text");
    assert!(
        text.contains("one two") && text.contains("three four"),
        "{text:?}"
    );
    p.release();
}

/// Catches: the `press` flag inverted (a blank cell under a drag step must not take the line).
#[test]
fn a_drag_step_on_a_blank_cell_takes_the_cell() {
    let mut p = Pane::new(4, 20);
    p.feed("ab cd");
    p.press(p.hit(0, 1), Word).expect("a press");
    p.extend(p.hit(0, 2), Word).expect("a step");
    let (a, b) = p.span().expect("a span");
    assert_eq!(
        (a.off, b.off),
        (0, 2),
        "the hull of the word and the blank cell"
    );
    p.release();
}

/// Catches: a step that re-tracks or reports `Moved` for the same range.
#[test]
fn an_equal_write_is_skipped() {
    let mut p = Pane::new(4, 20);
    p.feed("abcdefghij");
    p.press(p.hit(0, 2), Char).expect("a press");
    assert_eq!(p.extend(p.hit(0, 5), Char), Ok(Synced::Moved));
    let before: Vec<_> = p.sel.as_ref().expect("a selection").anchors().collect();
    assert_eq!(p.extend(p.hit(0, 5), Char), Ok(Synced::Unchanged));
    let after: Vec<_> = p.sel.as_ref().expect("a selection").anchors().collect();
    assert_eq!(before, after);
    p.release();
}

/// Catches: a unit cache that is missing or ignores the epochs.
#[test]
fn a_drag_inside_one_word_reads_the_line_once() {
    let mut p = Pane::new(4, 20);
    p.feed("hello world foo");
    p.press(p.hit(0, 1), Word).expect("a press");
    let reads = |p: &Pane| p.sel.as_ref().expect("a selection").unit_reads();
    assert_eq!(reads(&p), 1);
    for col in [0, 1, 2, 3, 4] {
        p.extend(p.hit(0, col), Word).expect("a step");
    }
    assert_eq!(reads(&p), 2);
    p.feed("\x1b[3;1H\x1b[L");
    p.extend(p.hit(0, 2), Word).expect("a step");
    assert_eq!(reads(&p), 3);
    p.release();
}

#[test]
fn shift_click_extends_from_the_origin_of_a_plain_click() {
    let mut p = Pane::new(4, 20);
    p.feed("abcdefghij");
    p.press(p.hit(0, 2), Char).expect("a press");
    p.extend(p.hit(0, 7), Char).expect("a step");
    let (a, b) = p.span().expect("a span");
    assert_eq!((a.off, b.off), (2, 7));
    assert_eq!(p.text(), Some("cdefgh".into()));
    p.release();
}

#[test]
fn an_extend_with_the_origin_gone_is_a_fresh_press() {
    let mut p = Pane::history();
    p.press(p.stored_hit(0, 0), Word).expect("a press");
    p.feed("\x1b[3J");
    assert_eq!(p.extend(p.hit(1, 0), Word), Ok(Synced::Moved));
    assert_eq!(p.text(), Some("3".into()));
    assert_eq!(p.anchors(), 4, "the old four were released, not leaked");
    p.release();
}

#[test]
fn a_step_that_resolves_to_gone_changes_nothing() {
    let mut p = Pane::new(6, 20);
    p.feed("r0\r\nr1\r\nr2\r\nr3");
    p.press(p.hit(0, 0), Word).expect("a press");
    let h = p.hit(2, 0);
    p.feed("\x1b[3;1H\x1b[M");
    let before = (p.span(), p.anchors());
    assert_eq!(p.extend(h, Char), Err(SelectionError::Gone));
    assert_eq!((p.span(), p.anchors()), before);
    p.release();
}

/// Catches: a drag step refused on its second end after the first end already moved.
#[test]
fn a_refused_step_moves_neither_end_nor_the_granularity() {
    let mut p = Pane::history();
    let pruned = p.stored(0, 0);
    p.budget_lines(1);
    p.feed("\r\nx");
    assert!(p.first_line() > pruned.line, "the stored line was pruned");
    p.feed("\x1b[1;1Haaa bbb ccc");
    p.press(p.hit(0, 9), Word).expect("a press");
    p.extend(p.hit(0, 1), Word)
        .expect("a step to an earlier word");
    let before = (p.span(), p.anchors());
    let stale = Hit::new(0, 0, None, pruned, p.screen().live_epoch());
    assert_eq!(p.extend(stale, Char), Err(SelectionError::AlreadyPruned));
    assert_eq!(
        (p.span(), p.anchors()),
        before,
        "the range did not half-move"
    );
    assert_eq!(p.sel.as_ref().map(Selection::granularity), Some(Word));
    p.release();
}

/// Pins: Shift+click after a word selection extends from the first cell of the word, as for a
/// plain click (`origin[0]` to the cell); a click before the word leaves its far half out.
#[test]
fn shift_click_after_a_word_selection_runs_from_the_first_cell_of_the_word() {
    let mut p = Pane::new(4, 20);
    p.feed("hello world");
    p.press(p.hit(0, 8), Word).expect("a press");
    p.extend(p.hit(0, 14), Char).expect("a step after the word");
    let (a, b) = p.span().expect("a span");
    assert_eq!((a.off, b.off), (6, 14), "from the word's first cell");
    p.extend(p.hit(0, 1), Char).expect("a step before the word");
    let (a, b) = p.span().expect("a span");
    assert_eq!(
        (a.off, b.off),
        (1, 6),
        "the far half of the word is not kept"
    );
    p.release();
}

/// Catches: a hit made on the other screen's frame resolving on this one (live epochs are per
/// screen and can be equal).
#[test]
fn a_hit_from_the_other_screens_frame_is_gone_on_press_and_on_drag() {
    let mut p = Pane::new(4, 20);
    p.feed("hello world");
    let own = p.hit(0, 2).on_screen(ScreenKey::Primary);
    let foreign = p.hit(0, 2).on_screen(ScreenKey::Alternate);
    assert_eq!(p.press(foreign, Word), Err(SelectionError::Gone));
    assert_eq!(p.anchors(), 0);
    p.press(own, Word).expect("a press on its own screen");
    let before = (p.span(), p.anchors());
    assert_eq!(p.extend(foreign, Char), Err(SelectionError::Gone));
    assert_eq!((p.span(), p.anchors()), before);
    p.release();
}
