//! ED 22: scroll the screen's content into the history, as libghostty's `scrollClear` does.

use super::state::Term;
use crate::storage::{Cell, Fill, Region, Screen, ScrollReport, Tables};

/// What `scroll_clear` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScrollClear {
    /// Content rows scrolled off the screen (zero on a blank screen).
    pub(crate) pushed: u16,
    /// Of those, the rows that reached the history (zero on a screen without history).
    pub(crate) into_history: u16,
}

/// Rows up to and including the last one holding any non-empty cell (a styled blank counts).
fn content_rows(screen: &Screen) -> u16 {
    let rows = screen.size().rows;
    (0..rows)
        .rev()
        .find(|row| {
            screen
                .grid()
                .row_cells(*row)
                .iter()
                .any(|c| *c != Cell::EMPTY)
        })
        .map_or(0, |last| last.saturating_add(1))
}

/// Scrolls `rows` full-width rows off the top; the width freeze runs inside `scroll_up`.
fn push_rows(screen: &mut Screen, tables: &Tables, rows: u16) -> ScrollReport {
    let size = screen.size();
    screen.scroll_up(tables, Region::full(size), rows, Fill::BLANK)
}

/// Pushes the content rows into the history, blanks the screen and moves the cursor with its
/// content: a cursor at or below the pushed rows keeps its column and loses that many rows, any
/// other cursor goes home. Pending wrap is always cleared. On a screen without history the rows
/// are discarded, which is what libghostty's alternate screen does. Cost: one scan of at most
/// `rows x cols` cells and one scroll.
pub(crate) fn scroll_clear(term: &mut Term, screen: &mut Screen, tables: &Tables) -> ScrollClear {
    let pushed = content_rows(screen);
    let into_history = if pushed > 0 {
        push_rows(screen, tables, pushed).into_history
    } else {
        0
    };
    let c = &mut term.state_mut(screen.key()).cursor;
    c.pending_wrap = false;
    if pushed > 0 {
        if c.row >= pushed {
            c.row = c.row.saturating_sub(pushed);
        } else {
            c.row = 0;
            c.col = 0;
        }
    }
    ScrollClear {
        pushed,
        into_history,
    }
}
