//! Scrolling: the per-action context, the graphics seam, the index family, SU and SD.

use crate::engine::cursor::{self, IndexKind, IndexStep};
use crate::engine::edit;
use crate::engine::modes::Mode;
use crate::engine::pen;
use crate::engine::state::Term;
use crate::parser::ScrollOp;
use crate::storage::{Region, RowPrompt, Screen, ScreenKey, ScrollReport, Semantic, Size, Tables};

/// Everything one action handler needs; built once per action by the caller.
pub(crate) struct Ctx<'a> {
    pub(crate) term: &'a mut Term,
    pub(crate) screen: &'a mut Screen,
    pub(crate) tables: &'a mut Tables,
    pub(crate) hook: &'a mut dyn GraphicsHook,
}

/// Which operation moves the rows of a region; image placements follow only some of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScrollCause {
    Index,
    ReverseIndex,
    ScrollUp,
    ScrollDown,
    InsertLines,
    DeleteLines,
}

/// A region about to move by `delta` rows (negative: content moves up).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RegionScroll {
    pub(crate) region: Region,
    pub(crate) delta: i16,
    pub(crate) cause: ScrollCause,
}

/// What a display erase did, for image storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DisplayErase {
    /// Rows erased in place.
    Screen,
    /// Rows pushed into history first, then erased.
    ScrollClear,
}

/// The seam the Kitty graphics code implements; every method defaults to nothing.
pub(crate) trait GraphicsHook {
    /// Called before a scroll of less than the whole screen.
    fn before_region_scroll(&mut self, _screen: &mut Screen, _scroll: &RegionScroll) {}
    /// Called after that scroll with storage's report.
    fn after_region_scroll(&mut self, _screen: &mut Screen, _report: &ScrollReport) {}
    /// Called after ED 2 or ED 22 erased the display.
    fn display_erased(&mut self, _screen: &mut Screen, _erase: DisplayErase) {}
    /// The alternate screen was left: its graphics are freed (cells stay). Default: nothing to free.
    fn alternate_released(&mut self, _screen: &mut Screen) {}
    /// A screen stopped being the active one: its unfinished chunked transfer is abandoned, since a
    /// continuation can only arrive on the screen that is active. Default: nothing to abandon.
    fn screen_left(&mut self, _key: ScreenKey) {}
    /// The facade's graphics owner, when this hook is one: the APC stream arm reaches it through here.
    fn graphics(&mut self) -> Option<&mut crate::engine::facade::Graphics> {
        None
    }
}

/// No graphics: the default seam.
pub(crate) struct NoGraphics;

impl GraphicsHook for NoGraphics {}

/// The whole screen scrolling is the history path; any smaller region is a margin scroll.
fn is_margin_scroll(region: Region, size: Size) -> bool {
    !(region.top == 0 && region.bottom >= size.rows.saturating_sub(1) && region.is_full_width(size))
}

/// Whether a scroll up of `region` takes libghostty's scrollback path: full width, anchored at row 0, and
/// either on the primary screen or covering the whole screen.
fn rotates_into_history(cx: &Ctx<'_>, region: Region) -> bool {
    let size = cx.screen.size();
    region.top == 0
        && region.is_full_width(size)
        && (cx.screen.key() == ScreenKey::Primary || region.bottom >= size.rows.saturating_sub(1))
}

/// Runs a row-moving storage call and reports it to the hook when it is a margin scroll.
pub(super) fn run_region(
    cx: &mut Ctx<'_>,
    region: Region,
    delta: i16,
    cause: ScrollCause,
    op: impl FnOnce(&mut Screen, &Tables) -> ScrollReport,
) {
    let margin = is_margin_scroll(region, cx.screen.size());
    if margin {
        cx.hook.before_region_scroll(
            cx.screen,
            &RegionScroll {
                region,
                delta,
                cause,
            },
        );
    }
    let report = op(cx.screen, &*cx.tables);
    if margin {
        cx.hook.after_region_scroll(cx.screen, &report);
    }
}

/// Ends the soft wraps of `from..=region.bottom` after a full-width in-place row shift, as libghostty does:
/// every row that took part loses `wrap` and `wrap_continuation`. Partial-width regions keep their flags.
pub(super) fn end_soft_wraps(cx: &mut Ctx<'_>, region: Region, from: u16) {
    if !region.is_full_width(cx.screen.size()) {
        return;
    }
    let grid = cx.screen.grid_mut();
    for y in from..=region.bottom.min(grid.rows().saturating_sub(1)) {
        let flags = grid.row_flags(y);
        grid.set_row_flags(y, flags.with_wrap(false).with_wrap_continuation(false));
    }
}

/// Moves the scroll region by `n` rows (clamped to its height); new rows take the pen background.
fn scroll_region(cx: &mut Ctx<'_>, n: u16, up: bool, cause: ScrollCause) {
    let Some(region) = cx.term.region.clamped(cx.screen.size()) else {
        return;
    };
    let n = n.max(1).min(region.height());
    let fill = pen::fill_of(&cx.term.screen_state().pen, cx.tables, false);
    let rows = i16::try_from(n).unwrap_or(i16::MAX);
    let delta = if up { 0i16.saturating_sub(rows) } else { rows };
    run_region(cx, region, delta, cause, |screen, tables| {
        if up {
            screen.scroll_up(tables, region, n, fill)
        } else {
            screen.scroll_down(region, n, fill)
        }
    });
    // libghostty moves the rows of an index at the bottom margin with their flags and clears the flags
    // of every other in-place shift; a scroll up that feeds history (a full-width region at row 0 of the
    // primary screen, or of the whole alternate screen) rotates its rows with their flags as well.
    let rotated = cause == ScrollCause::Index || (up && rotates_into_history(cx, region));
    if !rotated {
        end_soft_wraps(cx, region, region.top);
    }
}

/// SU and SD: the cursor and the pending wrap stay where they are.
pub(crate) fn scroll(cx: &mut Ctx<'_>, op: ScrollOp) {
    debug_assert!(cx.screen.key() == cx.term.active);
    match op {
        ScrollOp::Up(n) => scroll_region(cx, n, true, ScrollCause::ScrollUp),
        ScrollOp::Down(n) => scroll_region(cx, n, false, ScrollCause::ScrollDown),
    }
}

/// The cursor half of an index operation, then the scroll or column shift it asks for. No bookkeeping.
pub(crate) fn index_step(cx: &mut Ctx<'_>, kind: IndexKind) {
    let left = cx.term.region.left;
    match cursor::take_step(cx.term, kind) {
        IndexStep::ScrollUp => scroll_region(cx, 1, true, ScrollCause::Index),
        IndexStep::ScrollDown => scroll_region(cx, 1, false, ScrollCause::ReverseIndex),
        IndexStep::InsertColumn => edit::columns(cx, 1, true, left),
        IndexStep::DeleteColumn => edit::columns(cx, 1, false, left),
        IndexStep::Moved | IndexStep::Stay => {}
    }
}

/// Marks `row` as a continuation line of a multi-line prompt.
pub(crate) fn mark_continuation(screen: &mut Screen, row: u16) {
    let grid = screen.grid_mut();
    let flags = grid
        .row_flags(row)
        .with_semantic_prompt(RowPrompt::Continuation);
    grid.set_row_flags(row, flags);
}

/// libghostty's index epilogue, run on every path: a marked pen either ends its mark (clear-to-end-of-line)
/// or continues it on the row the cursor is now on.
fn prompt_bookkeeping(cx: &mut Ctx<'_>) {
    let st = cx.term.screen_state_mut();
    if matches!(st.pen.semantic, Semantic::Output | Semantic::None) {
        return;
    }
    if st.pen.semantic_clear_eol {
        st.pen.semantic = Semantic::Output;
        st.pen.semantic_clear_eol = false;
        return;
    }
    let row = st.cursor.row;
    mark_continuation(cx.screen, row);
}

/// IND.
pub(crate) fn index(cx: &mut Ctx<'_>) {
    debug_assert!(cx.screen.key() == cx.term.active);
    index_step(cx, IndexKind::Index);
    prompt_bookkeeping(cx);
}

/// NEL: index, then carriage return.
pub(crate) fn next_line(cx: &mut Ctx<'_>) {
    index_step(cx, IndexKind::NextLine);
    prompt_bookkeeping(cx);
    cursor::carriage_return(cx.term);
}

/// LF, VT and FF: index, plus a carriage return under LNM.
pub(crate) fn linefeed(cx: &mut Ctx<'_>) {
    index(cx);
    if cx.term.modes.get(Mode::Linefeed) {
        cursor::carriage_return(cx.term);
    }
}

/// RI.
pub(crate) fn reverse_index(cx: &mut Ctx<'_>) {
    index_step(cx, IndexKind::Reverse);
}

/// DECBI.
pub(crate) fn back_index(cx: &mut Ctx<'_>) {
    index_step(cx, IndexKind::BackIndex);
}

/// DECFI.
pub(crate) fn forward_index(cx: &mut Ctx<'_>) {
    index_step(cx, IndexKind::ForwardIndex);
}
