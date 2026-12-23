//! Relative view moves (`Lines`, `Pages`, `Top`, `Bottom`) walk from the anchored line: they
//! equal a brute-force wrap of the text whether or not the row counts have arrived.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod history_support;
mod move_support;
use history_support::brute_rows::Model;
use move_support::*;
use proptest::prelude::*;
use tililix_engine::engine::ViewScroll;
use tililix_engine::storage::{
    HistoryBudget, Pos, ScreenKey, SealedRows, ViewTop, DEFAULT_CACHE_BYTES,
};

fn line_strategy() -> impl Strategy<Value = String> {
    (
        prop::collection::vec(0usize..10, 0..30),
        0usize..40,
        prop::bool::weighted(0.1),
    )
        .prop_map(|(parts, reps, long)| {
            if long {
                "m".repeat(100 + reps * 5)
            } else {
                text_of(&parts, reps)
            }
        })
}

fn history() -> impl Strategy<Value = (Vec<String>, usize, u16)> {
    (
        prop::collection::vec(line_strategy(), 3..40),
        1usize..6,
        prop::sample::select(vec![1u16, 2, 3, 5, 10, 40, 80]),
    )
}

fn moves() -> impl Strategy<Value = Vec<(bool, i32)>> {
    prop::collection::vec((any::<bool>(), -30i32..30), 1..12)
}

/// Runs `script` against the engine and the oracle; `counted` finishes the width scan first.
fn check(lines: &[String], seal: usize, width: u16, script: &[(bool, i32)], counted: bool) {
    let mut r = R::new(4, width, seal);
    r.feed_lines(lines);
    r.seal();
    if counted {
        r.count_everything(width);
    }
    let snap = r.snapshot();
    let m = Model::from_snapshot(&snap);
    if m.lines.is_empty() {
        return;
    }
    let last = i64::try_from(m.total(width)).expect("fits") - 1;
    r.e.scroll_view(ViewScroll::Top);
    let mut cur = Pos {
        line: snap.first_line(),
        off: 0,
    };
    assert_eq!(r.pos(), Some(cur), "Top is the first row");
    let mut cur_row = 0_i64;
    for &(pages, n) in script {
        let asked = if pages {
            i64::from(n) * 4
        } else {
            i64::from(n)
        };
        let rows = asked.clamp(-cur_row, last - cur_row);
        let by = match (rows == asked, pages) {
            (true, true) => ViewScroll::Pages(n),
            (true, false) => ViewScroll::Lines(n),
            _ => ViewScroll::Lines(i32::try_from(rows).expect("fits")),
        };
        let (want, moved) = m.walk(width, cur, rows);
        assert_eq!(moved, rows);
        let got = r.e.scroll_view_by(by);
        assert_eq!(got.rows_moved, moved, "{by:?} at width {width}");
        assert_eq!(r.pos(), Some(want), "{by:?} at width {width}");
        cur = want;
        cur_row += rows;
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    /// Catches: a relative move that differs from wrapping the text, or one that depends on
    /// which blocks have been counted.
    #[test]
    fn relative_moves_equal_brute_force_for_random_histories_widths_and_moves(
        (lines, seal, width) in history(),
        script in moves(),
    ) {
        check(&lines, seal, width, &script, false);
        check(&lines, seal, width, &script, true);
    }
}

fn wide_history(r: &mut R, n: usize) {
    let lines: Vec<String> = (0..n)
        .map(|i| format!("{i} \u{4e2d}\u{6587} {}", "w".repeat(60)))
        .collect();
    r.feed_lines(&lines);
    r.seal();
}

/// Catches: a move that waits for the width scan (the owner's journalctl run).
#[test]
fn a_relative_move_works_with_zero_exact_blocks() {
    let mut r = R::new(4, 20, 4);
    wide_history(&mut r, 300);
    let snap = r.snapshot();
    let mut cache = tililix_engine::storage::BlockCache::new(DEFAULT_CACHE_BYTES);
    assert!(
        !snap.sealed_rows(20, &mut cache).expect("rows").exact,
        "nothing has been counted"
    );
    let got = r.e.scroll_view_by(ViewScroll::Lines(-1));
    assert!(matches!(got.top, ViewTop::At(_)));
    assert_eq!(got.rows_moved, -1);
    assert_eq!(r.e.scroll_view_by(ViewScroll::Pages(-2)).rows_moved, -8);
    assert_eq!(r.e.scroll_view_by(ViewScroll::Lines(5)).rows_moved, 5);
}

#[test]
fn top_and_bottom_do_not_wait_for_counts() {
    let mut r = R::new(4, 20, 4);
    wide_history(&mut r, 300);
    assert!(matches!(r.e.scroll_view(ViewScroll::Top), ViewTop::At(_)));
    let first = r.snapshot().first_line();
    assert_eq!(
        r.pos(),
        Some(Pos {
            line: first,
            off: 0
        })
    );
    assert!(matches!(
        r.e.scroll_view(ViewScroll::Bottom),
        ViewTop::Follow
    ));
}

/// Catches: `Follow` starting anywhere but the row after the last pending row.
#[test]
fn follow_is_the_row_after_the_last_pending_row() {
    let mut r = R::new(4, 20, 1000);
    let lines: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
    r.feed_lines(&lines);
    let at = r.viewport();
    assert_eq!(at.offset, at.total - at.len);
    let up = r.e.scroll_view_by(ViewScroll::Lines(-1));
    assert_eq!(up.rows_moved, -1);
    let v = r.viewport();
    assert_eq!(v.offset, at.offset - 1, "one row above the live grid");
    assert_eq!(r.text().first().map(String::as_str), Some("line 26"));
    assert!(matches!(
        r.e.scroll_view(ViewScroll::Lines(1)),
        ViewTop::Follow
    ));
    assert!(matches!(
        r.e.scroll_view(ViewScroll::Lines(5)),
        ViewTop::Follow
    ));
}

#[test]
fn an_empty_history_moves_nothing() {
    let mut r = R::new(4, 20, 4);
    for by in [
        ViewScroll::Top,
        ViewScroll::Lines(-3),
        ViewScroll::Pages(-1),
    ] {
        let got = r.e.scroll_view_by(by);
        assert_eq!((got.top, got.rows_moved), (ViewTop::Follow, 0), "{by:?}");
    }
    assert!(matches!(
        r.e.scroll_view(ViewScroll::Bottom),
        ViewTop::Follow
    ));
}

/// Catches: a jump past a line taller than the screen, or a stall inside it.
#[test]
fn a_line_taller_than_the_screen_is_walked_row_by_row() {
    let mut r = R::new(4, 40, 3);
    let tall = "z".repeat(4000);
    r.feed_lines(&["head".to_owned(), tall, "tail".to_owned(), "t2".to_owned()]);
    r.feed_lines(&(0..40).map(|i| format!("pad {i}")).collect::<Vec<_>>());
    r.seal();
    let snap = r.snapshot();
    let m = Model::from_snapshot(&snap);
    r.e.scroll_view(ViewScroll::Top);
    let mut cur = Pos {
        line: snap.first_line(),
        off: 0,
    };
    for (by, rows) in [
        (ViewScroll::Lines(10), 10),
        (ViewScroll::Lines(-1), -1),
        (ViewScroll::Pages(-1), -4),
        (ViewScroll::Pages(5), 20),
        (ViewScroll::Lines(-15), -15),
    ] {
        let (want, _) = m.walk(40, cur, rows);
        assert_eq!(r.e.scroll_view_by(by).rows_moved, rows, "{by:?}");
        assert_eq!(r.pos(), Some(want), "{by:?}");
        cur = want;
    }
    assert_eq!(
        cur.line.get(),
        snap.first_line().get() + 1,
        "inside the tall line"
    );
}

/// Catches: a move that needs the sealed part, from a view in the unsealed tail; and an anchor
/// that does not stay on its line as output arrives.
#[test]
fn a_view_in_the_unsealed_tail_moves_by_the_tail_lines_and_keeps_its_text() {
    let mut r = R::new(4, 20, 1000);
    let lines: Vec<String> = (0..60).map(|i| format!("row {i:03}")).collect();
    r.feed_lines(&lines);
    r.e.maintain(NO_SCAN);
    let hs = r.e.screens().get(ScreenKey::Primary).history_state();
    assert_eq!(hs.sealed_end, hs.first_line, "nothing is sealed");
    assert_eq!(r.e.scroll_view_by(ViewScroll::Lines(-5)).rows_moved, -5);
    let before = r.pos().expect("anchored");
    r.viewport();
    let text = r.text();
    r.feed_lines(&lines);
    r.e.maintain(NO_SCAN);
    assert_eq!(r.pos(), Some(before), "the anchor is a line id");
    r.viewport();
    assert_eq!(r.text(), text, "the text did not change");
    assert_eq!(r.e.scroll_view_by(ViewScroll::Lines(-2)).rows_moved, -2);
}

/// Catches: an anchor that stays below a pruned first line.
#[test]
fn the_oldest_row_is_the_first_kept_line_when_the_line_cap_cuts_into_a_block() {
    let mut r = R::new(4, 20, 8);
    let lines: Vec<String> = (0..60).map(|i| format!("row {i:03}")).collect();
    r.feed_lines(&lines);
    r.e.screens_mut()
        .get_mut(ScreenKey::Primary)
        .set_history_budget(HistoryBudget::new(Some(21), 1 << 30, 1 << 20).expect("budget"));
    r.seal();
    let first =
        r.e.screens()
            .get(ScreenKey::Primary)
            .history_state()
            .first_line;
    r.e.scroll_view(ViewScroll::Top);
    assert_eq!(
        r.pos(),
        Some(Pos {
            line: first,
            off: 0
        })
    );
    assert_eq!(r.e.scroll_view_by(ViewScroll::Lines(-1)).rows_moved, 0);
    assert_eq!(r.e.scroll_view_by(ViewScroll::Lines(2)).rows_moved, 2);
    assert_eq!(
        r.pos().map(|p| p.line.get()),
        Some(first.get() + 2),
        "short lines: one row each"
    );
}

#[test]
fn the_largest_moves_saturate_instead_of_overflowing() {
    let mut r = R::new(4, 20, 4);
    wide_history(&mut r, 100);
    let down = r.e.scroll_view_by(ViewScroll::Pages(i32::MAX));
    assert_eq!((down.top, down.rows_moved), (ViewTop::Follow, 0));
    let up = r.e.scroll_view_by(ViewScroll::Lines(i32::MIN));
    assert!(up.rows_moved < -100, "{up:?}");
    let first = r.snapshot().first_line();
    assert_eq!(
        r.pos(),
        Some(Pos {
            line: first,
            off: 0
        })
    );
    let back = r.e.scroll_view_by(ViewScroll::Pages(i32::MAX));
    assert_eq!(
        (back.top, back.rows_moved),
        (ViewTop::Follow, -up.rows_moved)
    );
}

/// Catches: a stall or panic on a block that does not decode; it counts one row per line.
#[test]
fn a_block_that_does_not_decode_is_stepped_over_one_row_per_line() {
    let mut r = R::new(4, 20, 4);
    wide_history(&mut r, 60);
    r.e.scroll_view(ViewScroll::Bottom);
    r.e.screens_mut()
        .get_mut(ScreenKey::Primary)
        .frozen_mut()
        .debug_corrupt_block(3);
    let got = r.e.scroll_view_by(ViewScroll::Lines(-200));
    assert!(
        got.rows_moved < -50 && matches!(got.top, ViewTop::At(_)),
        "{got:?}"
    );
}
