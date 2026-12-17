//! Erase: ED, EL and ECH.

use crate::engine::clear;
use crate::engine::edit::keep_flags;
use crate::engine::pen;
use crate::engine::scroll::{Ctx, DisplayErase};
use crate::engine::state::ProtectedMode;
use crate::parser::{EraseDisplay, EraseLine, EraseOp};
use crate::storage::{Content, Fill, RowPrompt, ScreenKey, Wide};
use core::ops::Range;

/// The blank fill, unprotected-only when protection applies: ISO mode always, DEC mode when `selective`.
fn fill(cx: &mut Ctx<'_>, selective: bool) -> Fill {
    let respect = respects_protection(cx, selective);
    pen::fill_of(&cx.term.screen_state().pen, cx.tables, respect)
}

fn respects_protection(cx: &Ctx<'_>, selective: bool) -> bool {
    cx.term.screen_state().protected_mode == ProtectedMode::Iso || selective
}

/// Erases whole rows. A protected erase keeps every row's flags (wrap, continuation, prompt mark), as
/// libghostty does; an unprotected one resets them with the cells.
fn erase_whole_rows(cx: &mut Ctx<'_>, rows: Range<u16>, selective: bool) {
    let protect = respects_protection(cx, selective);
    let fill = fill(cx, selective);
    let grid = cx.screen.grid_mut();
    let saved: Vec<_> = if protect {
        rows.clone().map(|y| grid.row_flags(y)).collect()
    } else {
        Vec::new()
    };
    grid.erase_rows(rows.clone(), fill);
    for (y, flags) in rows.zip(saved) {
        grid.set_row_flags(y, flags);
    }
}

/// Erases `cols` of `row`; the wrap flags end as libghostty leaves them (see `keep_flags`).
///
/// Ending a soft wrap also blanks the spacer head at the row's last column, protected or not, because
/// nothing is left to stand in for. A selective erase would otherwise leave it behind.
fn erase_span(cx: &mut Ctx<'_>, row: u16, cols: Range<u16>, fill: Fill, reset_wrap: bool) {
    if reset_wrap {
        blank_spacer_head(cx, row, fill);
    }
    keep_flags(cx.screen.grid_mut(), row, reset_wrap, |g| {
        g.erase_cells(row, cols, fill);
    });
}

/// A cell boundary at column `x` of `row`, as libghostty splits it before ECH and DCH: when `x` is 0 or 1 of a
/// row that continues the one above and starts with a wide cell, the spacer head ending the row above no longer
/// stands in for anything, so it becomes a narrow blank (the row above keeps its `wrap`).
pub(crate) fn release_head_above(cx: &mut Ctx<'_>, row: u16, x: u16) {
    let grid = cx.screen.grid_mut();
    let last = grid.cols().saturating_sub(1);
    if row == 0 || x > 1 || !grid.row_flags(row).wrap_continuation() {
        return;
    }
    let above = row.saturating_sub(1);
    let head =
        grid.cell(row, 0).wide() == Wide::Wide && grid.cell(above, last).wide() == Wide::SpacerHead;
    if head {
        keep_flags(grid, above, false, |g| {
            g.erase_cells(above, last..last.saturating_add(1), Fill::BLANK)
        });
    }
}

/// Blanks the spacer head ending a soft-wrapped `row`, whatever its protection.
pub(crate) fn blank_spacer_head(cx: &mut Ctx<'_>, row: u16, fill: Fill) {
    let grid = cx.screen.grid_mut();
    let last = grid.cols().saturating_sub(1);
    let head = grid.row_flags(row).wrap()
        && grid
            .row_cells(row)
            .get(usize::from(last))
            .is_some_and(|c| c.wide() == Wide::SpacerHead);
    if head {
        let blank = Fill::background(fill.style);
        keep_flags(grid, row, false, |g| {
            g.erase_cells(row, last..last.saturating_add(1), blank)
        });
    }
}

fn erase_line(cx: &mut Ctx<'_>, mode: EraseLine, selective: bool) {
    let (row, col, pending) = {
        let c = cx.term.screen_state().cursor;
        (c.row, c.col, c.pending_wrap)
    };
    let cols = cx.term.size.cols;
    let fill = fill(cx, selective);
    match mode {
        EraseLine::Right => erase_span(cx, row, col..cols, fill, true),
        EraseLine::RightUnlessPendingWrap if !pending => {
            erase_span(cx, row, col..cols, fill, true);
        }
        EraseLine::RightUnlessPendingWrap => {}
        EraseLine::Left => erase_span(cx, row, 0..col.saturating_add(1).min(cols), fill, false),
        EraseLine::All => erase_span(cx, row, 0..cols, fill, true),
    }
    cx.term.screen_state_mut().cursor.pending_wrap = false;
}

/// ECH: honours ISO protection only, and always resets the row's wrap.
fn erase_chars(cx: &mut Ctx<'_>, n: u16) {
    let (row, col) = {
        let c = cx.term.screen_state().cursor;
        (c.row, c.col)
    };
    let end = col.saturating_add(n.max(1)).min(cx.term.size.cols);
    let fill = fill(cx, false);
    release_head_above(cx, row, col);
    release_head_above(cx, row, end);
    erase_span(cx, row, col..end, fill, true);
    cx.term.screen_state_mut().cursor.pending_wrap = false;
}

/// Whether the screen shows a shell prompt at the bottom: the first marked row from the bottom is a
/// prompt, every mark-less blank row on the way is skipped, and mark-less text means a program owns the screen.
fn at_prompt(cx: &Ctx<'_>) -> bool {
    if cx.screen.key() != ScreenKey::Primary || !cx.term.state(ScreenKey::Primary).prompt_seen {
        return false;
    }
    let grid = cx.screen.grid();
    for row in (0..grid.rows()).rev() {
        match grid.row_flags(row).semantic_prompt() {
            RowPrompt::Prompt | RowPrompt::Continuation => return true,
            RowPrompt::None => {
                let used = usize::from(grid.row_extent(row));
                if grid
                    .row_cells(row)
                    .iter()
                    .take(used)
                    .any(|c| c.content() != Content::EMPTY)
                {
                    return false;
                }
            }
        }
    }
    false
}

fn erase_display(cx: &mut Ctx<'_>, mode: EraseDisplay, selective: bool) {
    let rows = cx.term.size.rows;
    let row = cx.term.screen_state().cursor.row;
    match mode {
        EraseDisplay::Below => {
            erase_line(cx, EraseLine::Right, selective);
            erase_whole_rows(cx, row.saturating_add(1)..rows, selective);
        }
        EraseDisplay::Above => {
            erase_line(cx, EraseLine::Left, selective);
            erase_whole_rows(cx, 0..row, selective);
        }
        EraseDisplay::All => {
            let scrolled = at_prompt(cx);
            if scrolled {
                clear::scroll_clear(cx.term, cx.screen, &*cx.tables);
            }
            erase_whole_rows(cx, 0..rows, selective);
            cx.term.screen_state_mut().cursor.pending_wrap = false;
            let kind = if scrolled {
                DisplayErase::ScrollClear
            } else {
                DisplayErase::Screen
            };
            cx.hook.display_erased(cx.screen, kind);
        }
        EraseDisplay::ScrollThenClear => {
            clear::scroll_clear(cx.term, cx.screen, &*cx.tables);
            cx.hook.display_erased(cx.screen, DisplayErase::ScrollClear);
        }
        EraseDisplay::Scrollback => cx.screen.erase_scrollback(),
    }
}

/// ED, EL and ECH.
pub(crate) fn erase(cx: &mut Ctx<'_>, op: EraseOp) {
    debug_assert!(cx.screen.key() == cx.term.active);
    match op {
        EraseOp::Line { mode, selective } => erase_line(cx, mode, selective),
        EraseOp::Chars(n) => erase_chars(cx, n),
        EraseOp::Display { mode, selective } => erase_display(cx, mode, selective),
    }
}
