//! The fork's scrollback canaries as engine cases, and the resize cases: a selection made with
//! real gestures, the terminal changed with real bytes or resizes, then `sync`.

mod selection_support;
use selection_support::*;
use tililix_engine::readers::selection::{
    Granularity::{Char, Word},
    Synced,
};
use tililix_engine::storage::Pos;

/// A `Char` press at `from`, then a drag step to `to` (both hits read before `p` is borrowed).
macro_rules! pair {
    ($p:ident, $from:expr, $to:expr) => {{
        let (from, to) = ($from, $to);
        $p.press(from, Char).expect("a press");
        $p.extend(to, Char).expect("a step");
    }};
}

/// A clamp moved the anchor too, not only the selection's copy of its position: a second `sync`
/// finds nothing left to clamp.
fn settled(p: &mut Pane) {
    let span = p.span();
    assert_eq!(
        p.sync(),
        Synced::Unchanged,
        "a clamp leaves nothing to clamp again"
    );
    assert_eq!(p.span(), span);
}

fn oldest(p: &Pane) -> Pos {
    Pos {
        line: p.first_line(),
        off: 0,
    }
}

/// The history terminal with a line limit of six and 5 more lines, with a selection between the
/// oldest stored line and the last live row (`upward`: pressed on the later one); returns the
/// position of that last live row.
fn limited(upward: bool) -> (Pane, Pos) {
    let mut p = Pane::history();
    p.budget_lines(6);
    let end = p.cell(4, 0);
    if upward {
        pair!(p, p.hit(4, 0), p.stored_hit(0, 0));
    } else {
        p.press(p.stored_hit(0, 0), Word).expect("a press");
        p.extend(p.hit(4, 0), Word).expect("a step");
    }
    p.lines(5, "x");
    p.settle();
    (p, end)
}

#[test]
fn a_prune_clamps_a_selection_that_loses_its_first_rows() {
    let (mut p, end) = limited(false);
    assert_eq!(p.sync(), Synced::Clamped);
    assert_eq!(p.span(), Some((oldest(&p), end)));
    settled(&mut p);
    assert_eq!(p.anchors(), 2);
    p.release();
}

#[test]
fn a_prune_that_drops_every_selected_row_clears_the_selection() {
    let mut p = Pane::history();
    p.budget_lines(5);
    pair!(p, p.stored_hit(0, 0), p.stored_hit(1, 0));
    p.lines(20, "x");
    p.settle();
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.anchors(), 0);
}

#[test]
fn a_prune_keeps_an_upward_selection_that_loses_its_top_rows() {
    let (mut p, end) = limited(true);
    assert_eq!(p.sync(), Synced::Clamped);
    assert_eq!(p.span(), Some((oldest(&p), end)));
    settled(&mut p);
    assert_eq!(
        p.anchors(),
        4,
        "the pressed cell survived, so the origin stays"
    );
    p.release();
}

#[test]
fn a_prune_that_drops_an_upward_selection_clears_it() {
    let mut p = Pane::history();
    p.budget_lines(5);
    pair!(p, p.stored_hit(1, 0), p.stored_hit(0, 0));
    p.lines(20, "x");
    p.settle();
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.anchors(), 0);
}

#[test]
fn a_prune_leaves_a_selection_outside_the_dropped_rows() {
    let mut p = Pane::history();
    pair!(p, p.hit(3, 0), p.hit(4, 0));
    let before = p.span();
    p.budget_lines(6);
    p.lines(5, "x");
    p.settle();
    // The cells scrolled into history, above the new floor; stored lines keep their ids.
    assert_eq!(p.sync(), Synced::Unchanged);
    assert_eq!(p.span(), before);
    assert_eq!(p.anchors(), 4);
    p.release();
}

#[test]
fn clearing_the_scrollback_clears_a_selection_inside_it() {
    let mut p = Pane::history();
    pair!(p, p.stored_hit(0, 0), p.stored_hit(2, 0));
    p.feed("\x1b[3J");
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.anchors(), 0);
}

#[test]
fn clearing_the_scrollback_clears_an_upward_selection_inside_it() {
    let mut p = Pane::history();
    pair!(p, p.stored_hit(2, 0), p.stored_hit(0, 0));
    p.feed("\x1b[3J");
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.anchors(), 0);
}

#[test]
fn clearing_the_scrollback_clamps_a_selection_that_starts_in_it() {
    let mut p = Pane::history();
    pair!(p, p.stored_hit(1, 0), p.hit(1, 0));
    p.feed("\x1b[3J");
    assert_eq!(p.sync(), Synced::Clamped);
    assert_eq!(p.span(), Some((p.cell(0, 0), p.cell(1, 0))));
    settled(&mut p);
    assert_eq!(p.anchors(), 2);
    p.release();
}

#[test]
fn clearing_the_scrollback_keeps_an_upward_selection_that_ends_in_it() {
    let mut p = Pane::history();
    pair!(p, p.hit(1, 0), p.stored_hit(1, 0));
    p.feed("\x1b[3J");
    assert_eq!(p.sync(), Synced::Clamped);
    assert_eq!(p.span(), Some((p.cell(0, 0), p.cell(1, 0))));
    settled(&mut p);
    assert_eq!(
        p.anchors(),
        4,
        "the pressed cell survived, so the origin stays"
    );
    p.release();
}

/// Catches: a resize that clears or moves a selection in history (the opposite of the fork).
#[test]
fn a_narrowing_resize_keeps_the_selected_text() {
    for pull in [true, false] {
        let mut p = Pane::new(5, 80);
        p.lines(30, &"X".repeat(80));
        p.settle();
        pair!(p, p.stored_hit(0, 0), p.stored_hit(1, 5));
        let (span, text) = (p.span(), p.text());
        assert!(text.is_some(), "the selection reads");
        p.rig.set_pull_history(pull);
        p.rig.resize(5, 10).expect("a resize");
        assert_eq!(p.sync(), Synced::Unchanged, "pull {pull}");
        assert_eq!((p.span(), p.text()), (span, text), "pull {pull}");
        assert_eq!(p.anchors(), 4);
        p.release();
    }
}

#[test]
fn a_resize_without_scrollback_that_drops_the_selected_rows_clears_the_selection() {
    let mut p = Pane::new(5, 20);
    p.rig.set_history(false);
    p.feed("1\r\n2\r\n3\r\n4\r\n5");
    pair!(p, p.hit(0, 0), p.hit(1, 0));
    p.rig.resize(3, 20).expect("a resize");
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.anchors(), 0);
}

#[test]
fn lowering_the_line_limit_below_the_selected_rows_clears_the_selection() {
    let mut p = Pane::history();
    pair!(p, p.stored_hit(0, 0), p.stored_hit(1, 0));
    p.budget_lines(2);
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.anchors(), 0);
}

#[test]
fn turning_the_scrollback_off_clears_a_selection_in_it() {
    let mut p = Pane::history();
    pair!(p, p.stored_hit(0, 0), p.stored_hit(1, 0));
    p.rig.set_history(false);
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.anchors(), 0);
}

#[test]
fn a_line_feed_without_scrollback_that_drops_the_selected_row_clears_the_selection() {
    let mut p = Pane::new(5, 20);
    p.rig.set_history(false);
    p.feed("1\r\n2\r\n3\r\n4\r\n5");
    pair!(p, p.hit(0, 0), p.hit(0, 3));
    p.feed("\r\n");
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.anchors(), 0);
}

/// Catches: mixed-epoch ordering (the survivor renumbers).
#[test]
fn a_line_feed_without_scrollback_clamps_a_selection_that_starts_on_the_dropped_row() {
    let mut p = Pane::new(5, 20);
    p.rig.set_history(false);
    p.feed("1\r\n2\r\n3\r\n4\r\n5");
    pair!(p, p.hit(0, 2), p.hit(1, 1));
    p.feed("\r\n");
    assert_eq!(p.sync(), Synced::Clamped);
    assert_eq!(p.span(), Some((p.cell(0, 0), p.cell(0, 1))));
    settled(&mut p);
    assert_eq!(p.anchors(), 2);
    p.release();
}

#[test]
fn a_widening_resize_keeps_the_selected_text() {
    for pull in [true, false] {
        let mut p = Pane::new(5, 80);
        p.lines(30, &"X".repeat(80));
        p.settle();
        pair!(p, p.stored_hit(0, 0), p.stored_hit(1, 5));
        let (span, text) = (p.span(), p.text());
        assert!(text.is_some(), "the selection reads");
        p.rig.set_pull_history(pull);
        p.rig.resize(5, 120).expect("a resize");
        assert_eq!(p.sync(), Synced::Unchanged, "pull {pull}");
        assert_eq!((p.span(), p.text()), (span, text), "pull {pull}");
        p.release();
    }
}

#[test]
fn a_resize_without_reflow_keeps_the_ends_on_their_rows() {
    let mut p = Pane::new(5, 20);
    p.feed("\x1b[?1049h");
    p.feed("alt one\r\nalt two");
    pair!(p, p.hit(0, 2), p.hit(1, 4));
    p.rig.resize(5, 10).expect("a resize");
    assert!(matches!(p.sync(), Synced::Unchanged | Synced::Moved));
    assert_eq!(p.span(), Some((p.cell(0, 2), p.cell(1, 4))));
    p.rig.resize(5, 3).expect("a resize");
    assert!(matches!(p.sync(), Synced::Unchanged | Synced::Moved));
    assert_eq!(p.span().expect("a span").1, p.cell(1, 2));
    assert_eq!(p.anchors(), 4);
    p.release();
}
