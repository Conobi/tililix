//! Insert and delete: characters, lines, columns.

use crate::engine::coord::{sat_add, sat_sub};
use crate::engine::cursor;
use crate::engine::erase::{blank_spacer_head, release_head_above};
use crate::engine::pen;
use crate::engine::scroll::{end_soft_wraps, run_region, Ctx, ScrollCause};
use crate::storage::Grid;

/// Runs a grid operation on `row`, then restores the row's flags as libghostty leaves them: every flag
/// as before, except `wrap` cleared (and the next row's `wrap_continuation` with it) when `reset_wrap`.
pub(crate) fn keep_flags(grid: &mut Grid, row: u16, reset_wrap: bool, op: impl FnOnce(&mut Grid)) {
    let before = grid.row_flags(row);
    op(grid);
    grid.set_row_flags(row, before.with_wrap(before.wrap() && !reset_wrap));
    if reset_wrap && before.wrap() {
        let next = row.saturating_add(1);
        if next < grid.rows() {
            let flags = grid.row_flags(next);
            grid.set_row_flags(next, flags.with_wrap_continuation(false));
        }
    }
}

/// Cells from `col` to the right margin, inclusive: the most an insert or delete can move.
fn room_to_margin(col: u16, right: u16) -> u16 {
    sat_add(sat_sub(right, col), 1)
}

/// ICH, and IRM's gap: pending wrap is cleared first, then nothing happens outside the margins.
/// The row keeps its `wrap` flag, as libghostty's insert does (only the delete side ends the soft wrap).
pub(crate) fn insert_chars(cx: &mut Ctx<'_>, n: u16) {
    let (row, col) = {
        let c = &mut cx.term.screen_state_mut().cursor;
        c.pending_wrap = false;
        (c.row, c.col)
    };
    insert_at(cx, row, col, n);
}

/// The shift of ICH at `(row, col)`: nothing outside the margins, and at most the room up to the right margin.
pub(crate) fn insert_at(cx: &mut Ctx<'_>, row: u16, col: u16, n: u16) {
    let r = cx.term.region;
    if col < r.left || col > r.right {
        return;
    }
    let n = n.max(1).min(room_to_margin(col, r.right));
    let fill = pen::fill_of(&cx.term.screen_state().pen, cx.tables, false);
    keep_flags(cx.screen.grid_mut(), row, false, |g| {
        g.insert_cells(row, col, n, r.right, fill);
    });
}

/// DCH: outside the margins nothing happens and pending wrap stays; inside, it is cleared.
pub(crate) fn delete_chars(cx: &mut Ctx<'_>, n: u16) {
    let (row, col) = {
        let c = cx.term.screen_state().cursor;
        (c.row, c.col)
    };
    let r = cx.term.region;
    if col < r.left || col > r.right {
        return;
    }
    let n = n.max(1).min(room_to_margin(col, r.right));
    let fill = pen::fill_of(&cx.term.screen_state().pen, cx.tables, false);
    release_head_above(cx, row, col);
    release_head_above(cx, row, sat_add(col, n));
    if sat_add(r.right, 1) == cx.screen.grid().cols() {
        blank_spacer_head(cx, row, fill);
    }
    keep_flags(cx.screen.grid_mut(), row, true, |g| {
        g.delete_cells(row, col, n, r.right, fill);
    });
    cx.term.screen_state_mut().cursor.pending_wrap = false;
}

/// IL and DL at the cursor row, inside the scroll region. The cursor goes to the left margin.
fn lines(cx: &mut Ctx<'_>, n: u16, insert: bool) {
    let (row, col) = {
        let c = cx.term.screen_state().cursor;
        (c.row, c.col)
    };
    let Some(r) = cx.term.region.clamped(cx.screen.size()) else {
        return;
    };
    if row < r.top || row > r.bottom || col < r.left || col > r.right {
        return;
    }
    let n = n.max(1).min(sat_add(sat_sub(r.bottom, row), 1));
    let fill = pen::fill_of(&cx.term.screen_state().pen, cx.tables, false);
    let rows = i16::try_from(n).unwrap_or(i16::MAX);
    let (delta, cause) = if insert {
        (rows, ScrollCause::InsertLines)
    } else {
        (0i16.saturating_sub(rows), ScrollCause::DeleteLines)
    };
    run_region(cx, r, delta, cause, |screen, _| {
        if insert {
            screen.insert_lines(row, n, r, fill)
        } else {
            screen.delete_lines(row, n, r, fill)
        }
    });
    end_soft_wraps(cx, r, row);
    cursor::set(cx.term, row, r.left);
}

/// IL.
pub(crate) fn insert_lines(cx: &mut Ctx<'_>, n: u16) {
    lines(cx, n, true);
}

/// DL.
pub(crate) fn delete_lines(cx: &mut Ctx<'_>, n: u16) {
    lines(cx, n, false);
}

/// DECIC and DECDC at column `at` of every region row; the cursor must be inside the region.
pub(crate) fn columns(cx: &mut Ctx<'_>, n: u16, insert: bool, at: u16) {
    let (row, col) = {
        let c = cx.term.screen_state().cursor;
        (c.row, c.col)
    };
    let Some(r) = cx.term.region.clamped(cx.screen.size()) else {
        return;
    };
    let inside = |v: u16, lo: u16, hi: u16| v >= lo && v <= hi;
    if !inside(row, r.top, r.bottom)
        || !inside(col, r.left, r.right)
        || !inside(at, r.left, r.right)
    {
        return;
    }
    let n = n.max(1).min(room_to_margin(at, r.right));
    let fill = pen::fill_of(&cx.term.screen_state().pen, cx.tables, false);
    for y in r.top..=r.bottom {
        keep_flags(cx.screen.grid_mut(), y, !insert, |g| {
            if insert {
                g.insert_cells(y, at, n, r.right, fill);
            } else {
                g.delete_cells(y, at, n, r.right, fill);
            }
        });
    }
    cx.term.screen_state_mut().cursor.pending_wrap = false;
}

/// DECIC at the cursor column.
pub(crate) fn insert_columns(cx: &mut Ctx<'_>, n: u16) {
    let at = cx.term.screen_state().cursor.col;
    columns(cx, n, true, at);
}

/// DECDC at the cursor column.
pub(crate) fn delete_columns(cx: &mut Ctx<'_>, n: u16) {
    let at = cx.term.screen_state().cursor.col;
    columns(cx, n, false, at);
}
