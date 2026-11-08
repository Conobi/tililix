//! Canaries of the fork's rows-dropped rule, through the C API the selection
//! code uses: when scrollback drops the row of the selection's last cell in
//! reading order (a prune, or ED3) the selection is cleared; when it drops
//! only the first rows, the selection is clamped to the oldest row, column 0.

use crate::ffi;
use crate::Terminal;

const ROWS: usize = 5;
const COLS: usize = 20;
/// Small, so a few thousand lines reach the line limit and prune a page.
const SCROLLBACK: usize = 100;

/// A selection end as SCREEN `(column, row)`; row 0 is the oldest scrollback row.
type Cell = (u16, u32);

/// Installs the linear selection `start..=end` (either order).
fn select(term: &mut Terminal, start: Cell, end: Cell) {
    let handle = term.raw_handle();
    let at = |(x, y): Cell| {
        ffi::terminal_grid_ref(handle, ffi::GHOSTTY_POINT_TAG_SCREEN, x, y)
            .expect("cell on the screen")
    };
    let selection = ffi::GhosttySelection {
        start: at(start),
        end: at(end),
        rectangle: false,
    };
    assert!(
        ffi::terminal_set_selection(handle, Some(&selection)),
        "selection refused"
    );
}

/// The selection's `(start, end)` as installed (not reordered); `None` without one.
fn selection(term: &Terminal) -> Option<(Cell, Cell)> {
    let handle = term.raw_handle();
    let selection = ffi::terminal_selection(handle)?;
    let at = |grid_ref: &ffi::GhosttyGridRef| {
        let c = ffi::terminal_point_from_grid_ref(handle, grid_ref, ffi::GHOSTTY_POINT_TAG_SCREEN)
            .expect("selection end on the screen");
        (c.x, c.y)
    };
    Some((at(&selection.start), at(&selection.end)))
}

/// SCREEN row of the active area's last row.
fn bottom_row(term: &Terminal) -> u32 {
    u32::try_from(term.scrollback_rows()).expect("history fits u32") + ROWS as u32 - 1
}

/// Feeds one line at a time until the scrollback shrinks, i.e. libghostty
/// pruned a page; returns the lines fed. Bounded so a missing prune fails.
fn feed_until_pruned(term: &mut Terminal) -> u32 {
    for fed in 1..=100_000 {
        let before = term.scrollback_rows();
        term.feed(b"\r\n");
        if term.scrollback_rows() < before {
            return fed;
        }
    }
    panic!("no prune after 100 000 lines");
}

/// Prunes once, then feeds until the active area's last row is past the
/// first page, so the next prune (which drops exactly that page) keeps it.
/// The first prune reveals the page's row count.
fn feed_past_first_page(term: &mut Terminal) {
    let mut before = term.scrollback_rows();
    let mut page_rows = None;
    for _ in 0..100_000 {
        term.feed(b"\r\n");
        let now = term.scrollback_rows();
        match page_rows {
            None if now < before => page_rows = Some(before + 1 - now),
            Some(rows) if u64::from(bottom_row(term)) >= rows => return,
            _ => {}
        }
        before = now;
    }
    panic!("no second page after 100 000 lines");
}

/// History `A`, `B`, `C`, `1` (SCREEN rows 0-3) above the active rows `2`..`6` (4-8).
fn history_terminal() -> Terminal {
    let mut term = Terminal::new(ROWS, COLS, SCROLLBACK).expect("terminal");
    term.feed(b"A\r\nB\r\nC\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6");
    assert_eq!(term.scrollback_rows(), 4);
    term
}

/// A `cols`-wide terminal whose history is full-width rows up to its line
/// limit, one line short of the next prune: a narrower reflow or a lower
/// limit then has whole pages to drop, the oldest rows (0 and 1) among them.
fn full_history_terminal(cols: usize) -> Terminal {
    let mut term = Terminal::new(ROWS, cols, SCROLLBACK).expect("terminal");
    let line = [b"X".repeat(cols), b"\r\n".to_vec()].concat();
    let limit = SCROLLBACK + crate::terminal::scrollback_page_margin(cols);
    while term.scrollback_rows() < limit as u64 {
        term.feed(&line);
    }
    term
}

#[test]
fn a_prune_clamps_a_selection_that_loses_its_first_rows() {
    let mut term = Terminal::new(ROWS, COLS, SCROLLBACK).expect("terminal");
    feed_past_first_page(&mut term);
    let end = (7, bottom_row(&term));
    select(&mut term, (3, 0), end);
    let fed = feed_until_pruned(&mut term);
    assert_eq!(
        selection(&term),
        Some(((0, 0), (7, bottom_row(&term) - fed)))
    );
}

#[test]
fn a_prune_that_drops_every_selected_row_clears_the_selection() {
    let mut term = Terminal::new(ROWS, COLS, SCROLLBACK).expect("terminal");
    select(&mut term, (0, 0), (5, 1));
    feed_until_pruned(&mut term);
    assert_eq!(selection(&term), None);
}

/// The surviving bottom end sits at column 0, so after the prune both ends
/// share the oldest cell and only the dropped one may decide.
#[test]
fn a_prune_keeps_an_upward_selection_that_loses_its_top_rows() {
    let mut term = Terminal::new(ROWS, COLS, SCROLLBACK).expect("terminal");
    feed_past_first_page(&mut term);
    let anchor = (0, bottom_row(&term));
    select(&mut term, anchor, (4, 0));
    let fed = feed_until_pruned(&mut term);
    assert_eq!(
        selection(&term),
        Some(((0, bottom_row(&term) - fed), (0, 0)))
    );
}

#[test]
fn a_prune_that_drops_an_upward_selection_clears_it() {
    let mut term = Terminal::new(ROWS, COLS, SCROLLBACK).expect("terminal");
    select(&mut term, (5, 1), (0, 0));
    feed_until_pruned(&mut term);
    assert_eq!(selection(&term), None);
}

#[test]
fn a_prune_leaves_a_selection_outside_the_dropped_rows() {
    let mut term = Terminal::new(ROWS, COLS, SCROLLBACK).expect("terminal");
    feed_past_first_page(&mut term);
    let row = bottom_row(&term);
    select(&mut term, (0, row), (9, row));
    let fed = feed_until_pruned(&mut term);
    let row = bottom_row(&term) - fed;
    assert_eq!(selection(&term), Some(((0, row), (9, row))));
}

#[test]
fn clearing_the_scrollback_clears_a_selection_inside_it() {
    let mut term = history_terminal();
    select(&mut term, (0, 0), (0, 2));
    term.feed(b"\x1b[3J");
    assert_eq!(selection(&term), None);
}

#[test]
fn clearing_the_scrollback_clears_an_upward_selection_inside_it() {
    let mut term = history_terminal();
    select(&mut term, (0, 2), (0, 0));
    term.feed(b"\x1b[3J");
    assert_eq!(selection(&term), None);
}

#[test]
fn clearing_the_scrollback_clamps_a_selection_that_starts_in_it() {
    let mut term = history_terminal();
    select(&mut term, (0, 1), (0, 5));
    term.feed(b"\x1b[3J");
    assert_eq!(selection(&term), Some(((0, 0), (0, 1))));
}

#[test]
fn clearing_the_scrollback_keeps_an_upward_selection_that_ends_in_it() {
    let mut term = history_terminal();
    select(&mut term, (0, 5), (0, 1));
    term.feed(b"\x1b[3J");
    assert_eq!(selection(&term), Some(((0, 1), (0, 0))));
}

/// 80 → 10 columns turns each full row into eight; the reflowed history
/// passes the 10-column limit and its oldest page is pruned.
#[test]
fn a_narrowing_resize_that_prunes_the_selected_rows_clears_the_selection() {
    let mut term = full_history_terminal(80);
    select(&mut term, (0, 0), (5, 1));
    term.resize(ROWS, 10).expect("resize");
    assert_eq!(selection(&term), None);
}

#[test]
fn a_resize_without_scrollback_that_drops_the_selected_rows_clears_the_selection() {
    let mut term = Terminal::without_scrollback(ROWS, COLS).expect("terminal");
    term.feed(b"1\r\n2\r\n3\r\n4\r\n5");
    select(&mut term, (0, 0), (0, 1));
    term.resize(3, COLS).expect("resize");
    assert_eq!(selection(&term), None);
}

#[test]
fn lowering_the_line_limit_below_the_selected_rows_clears_the_selection() {
    let mut term = full_history_terminal(COLS);
    select(&mut term, (0, 0), (5, 1));
    ffi::terminal_set_scrollback_limits(term.raw_handle(), None, Some(0)).expect("line limit");
    assert_eq!(selection(&term), None);
}

#[test]
fn turning_the_scrollback_off_clears_a_selection_in_it() {
    let mut term = full_history_terminal(COLS);
    select(&mut term, (0, 0), (5, 1));
    ffi::terminal_set_scrollback_limits(term.raw_handle(), Some(0), None).expect("byte limit");
    assert_eq!(selection(&term), None);
}

#[test]
fn a_line_feed_without_scrollback_that_drops_the_selected_row_clears_the_selection() {
    let mut term = Terminal::without_scrollback(ROWS, COLS).expect("terminal");
    term.feed(b"1\r\n2\r\n3\r\n4\r\n5");
    select(&mut term, (0, 0), (3, 0));
    term.feed(b"\r\n");
    assert_eq!(selection(&term), None);
}

#[test]
fn a_line_feed_without_scrollback_clamps_a_selection_that_starts_on_the_dropped_row() {
    let mut term = Terminal::without_scrollback(ROWS, COLS).expect("terminal");
    term.feed(b"1\r\n2\r\n3\r\n4\r\n5");
    select(&mut term, (2, 0), (1, 1));
    term.feed(b"\r\n");
    assert_eq!(selection(&term), Some(((0, 0), (1, 0))));
}
