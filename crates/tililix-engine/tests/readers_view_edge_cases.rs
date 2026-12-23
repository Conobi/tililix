//! Edge cases of the view moves: history off, a clear with a view in history, a width change
//! with a view in the tail, and two widths in use.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod history_support;
mod move_support;
use history_support::brute_rows::Model;
use move_support::*;
use tililix_engine::engine::ViewScroll;
use tililix_engine::storage::{ScreenKey, Size, ViewTop};

fn numbered(n: usize) -> Vec<String> {
    (0..n)
        .map(|i| format!("line {i} \u{4e2d}\u{6587}"))
        .collect()
}

/// Catches: a move on a pane that keeps no history that scrolls, errors or reports rows.
#[test]
fn with_history_off_every_move_does_nothing() {
    let mut r = R::new(4, 20, 4);
    r.e.screens_mut()
        .get_mut(ScreenKey::Primary)
        .set_history(false);
    r.feed_lines(&numbered(30));
    r.seal();
    for by in [
        ViewScroll::Lines(-3),
        ViewScroll::Pages(-1),
        ViewScroll::Top,
        ViewScroll::ToRow(5),
        ViewScroll::Bottom,
    ] {
        let got = r.e.scroll_view_by(by);
        assert_eq!(got.rows_moved, 0, "{by:?}: {got:?}");
        assert!(matches!(got.top, ViewTop::Follow), "{by:?}");
    }
    let vp = r.viewport();
    assert_eq!((vp.offset, vp.total), (0, 4), "just the grid: {vp:?}");
}

/// Catches: a view that keeps pointing at lines a clear erased, or numbers from before it.
#[test]
fn a_clear_with_a_view_in_history_returns_to_follow_with_fresh_numbers() {
    let mut r = R::new(4, 20, 4);
    r.feed_lines(&numbered(60));
    r.seal();
    assert_eq!(r.e.scroll_view_by(ViewScroll::Lines(-10)).rows_moved, -10);
    assert!(matches!(r.e.view_top(), ViewTop::At(_)));
    r.e.feed(b"\x1b[3J", &mut r.fx);
    r.seal();
    r.viewport();
    assert!(
        matches!(r.e.view_top(), ViewTop::Follow),
        "the view left the erased history"
    );
    let vp = r.viewport();
    assert_eq!(vp.offset + vp.len, vp.total, "following: {vp:?}");
    let got = r.e.scroll_view_by(ViewScroll::Lines(-1));
    assert_eq!(got.rows_moved, 0, "nothing above after the clear: {got:?}");
}

/// Catches: a view in the tail whose later moves disagree with the oracle after a width change.
#[test]
fn moves_after_a_width_change_match_the_oracle_at_the_new_width() {
    let mut r = R::new(4, 20, 1000);
    r.feed_lines(&numbered(80));
    r.e.maintain(NO_SCAN);
    assert_eq!(r.e.scroll_view_by(ViewScroll::Lines(-12)).rows_moved, -12);
    let before = r.pos().expect("anchored");
    r.e.resize(Size { rows: 4, cols: 33 }, &mut r.fx)
        .expect("resize");
    r.cols = 33;
    r.seal();
    let at = r.pos().expect("the anchor survives the resize");
    assert_eq!(at.line, before.line, "the line the view hangs from");
    let snap = r.snapshot();
    let m = Model::from_snapshot(&snap);
    if !m.lines.is_empty() {
        let (want, _) = m.walk(33, at, -3);
        let got = r.e.scroll_view_by(ViewScroll::Lines(-3));
        assert_eq!(got.rows_moved, -3);
        assert_eq!(r.pos(), Some(want));
    }
}

/// Catches: a second width (a search pass) that disturbs the first width's counts, so the thumb
/// or the text of the view changes.
#[test]
fn counting_at_a_second_width_changes_neither_text_nor_numbers() {
    let mut r = R::new(4, 20, 4);
    r.feed_lines(&numbered(120));
    r.seal();
    assert_eq!(r.e.scroll_view_by(ViewScroll::Lines(-40)).rows_moved, -40);
    let (text, vp) = {
        let vp = r.viewport();
        (r.text(), vp)
    };
    r.count_everything(7);
    let again = r.viewport();
    assert_eq!(r.text(), text, "the text does not move");
    assert_eq!(
        (again.top, again.width, again.base),
        (vp.top, vp.width, vp.base)
    );
    assert_eq!(
        again.offset, vp.offset,
        "the first width's offset is not recomputed at the second"
    );
}
