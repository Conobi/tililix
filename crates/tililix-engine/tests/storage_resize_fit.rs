//! Which rows of the rebuilt content the new window shows.

use tililix_engine::storage::{choose_window, Window};

fn w(n: usize, h: usize, cursor: usize, old_below: usize, pull: bool) -> Window {
    choose_window(n, h, cursor, old_below, pull)
}

#[test]
fn content_that_fits_starts_at_the_top_and_keeps_every_row() {
    let r = w(3, 10, 2, 0, false);
    assert_eq!((r.start, r.keep, r.dropped, r.want_pull), (0, 3, 0, 0));
}

/// Catches: the cursor leaving the window when the grid shrinks (`start` not clamped to the cursor).
#[test]
fn the_cursor_row_is_always_inside_the_window() {
    for n in 1..=12 {
        for h in 1..=8 {
            for cursor in 0..n {
                for old_below in 0..=6 {
                    for pull in [false, true] {
                        let r = w(n, h, cursor, old_below, pull);
                        assert!(
                            r.start <= cursor && cursor < r.start + r.keep,
                            "{n} {h} {cursor} {old_below}"
                        );
                        assert!(r.keep <= h && r.start + r.keep <= n);
                        assert_eq!(
                            r.start + r.keep + r.dropped,
                            n,
                            "every row is above, shown or dropped"
                        );
                    }
                }
            }
        }
    }
}

/// Catches: `end_min` removed: the rows below the cursor squeezed out although they fit.
#[test]
fn rows_below_the_cursor_are_kept_while_they_fit() {
    let r = w(10, 6, 4, 3, false);
    assert_eq!(
        r.start + r.keep - 4 - 1,
        3,
        "three rows below the cursor survive"
    );
    assert_eq!(r.dropped, 2);
}

#[test]
fn growing_with_history_asks_for_the_missing_rows_above() {
    let r = w(4, 10, 3, 0, true);
    assert_eq!((r.start, r.want_pull), (0, 6));
    let none = w(4, 10, 3, 0, false);
    assert_eq!(none.want_pull, 0);
}

#[test]
fn with_content_scrolled_off_nothing_is_asked_from_history() {
    let r = w(30, 5, 29, 0, true);
    assert_eq!((r.start, r.want_pull), (25, 0));
}

#[test]
fn shrinking_below_the_cursor_drops_the_lowest_rows_and_counts_them() {
    let r = w(9, 4, 2, 6, false);
    assert_eq!((r.start, r.keep, r.dropped), (2, 4, 3));
}
