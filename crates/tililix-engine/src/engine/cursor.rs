//! Cursor motion: integer kernels first, then the `Term` handlers that call them.
//! The cursor moves only through `set`, which clamps and clears pending wrap.

use super::charset::CharsetState;
use super::coord::{clamp, limit_of, sat_add, sat_sub};
use super::modes::Mode;
use super::state::{CursorView, SavedCursor, Term};
use crate::parser::{CursorOp, CursorStyleOp};
use crate::storage::{LinkId, Screen, ScreenKey, Style};

/// Whether a row ended in a soft wrap (the previous row's flag drives reverse wrap).
pub(crate) trait RowWraps {
    fn wraps(&self, row: u16) -> bool;
}

impl RowWraps for Screen {
    fn wraps(&self, row: u16) -> bool {
        self.grid().row_flags(row).wrap()
    }
}

/// CUU: `n` rows up, stopping at `top` from inside the region and at row 0 from above it.
#[must_use]
pub(crate) const fn cuu(row: u16, top: u16, n: u16) -> u16 {
    let stop = if row >= top { top } else { 0 };
    let moved = sat_sub(row, n);
    if moved < stop {
        stop
    } else {
        moved
    }
}

/// CUD: `n` rows down, stopping at `bottom` from inside the region and at the last row below it.
#[must_use]
pub(crate) const fn cud(row: u16, bottom: u16, n: u16, rows: u16) -> u16 {
    let stop = if row <= bottom {
        bottom
    } else {
        sat_sub(rows, 1)
    };
    let moved = sat_add(row, n);
    if moved > stop {
        stop
    } else {
        moved
    }
}

/// CUF: `n` columns right, stopping at `right` from inside the margins and at the last column outside.
#[must_use]
pub(crate) const fn cuf(col: u16, right: u16, n: u16, cols: u16) -> u16 {
    let stop = limit_of(col, right, cols);
    let moved = sat_add(col, n);
    if moved > stop {
        stop
    } else {
        moved
    }
}

/// CUB without wrap: `n` columns left, stopping at `left` from inside the margins and at 0 left of them.
#[must_use]
pub(crate) const fn cub(col: u16, left: u16, n: u16, _cols: u16) -> u16 {
    let stop = if col >= left { left } else { 0 };
    let moved = sat_sub(col, n);
    if moved < stop {
        stop
    } else {
        moved
    }
}

/// Column CR goes to: the left margin in origin mode or from inside the margins, else column 0.
#[must_use]
pub(crate) const fn cr_col(col: u16, left: u16, origin: bool) -> u16 {
    if origin || col >= left {
        left
    } else {
        0
    }
}

/// Upper bound of any repeat count: a count above the grid's cell count cannot change the result.
#[must_use]
pub(crate) fn repeat_cap(count: u16, rows: u16, cols: u16) -> u16 {
    let cells = u32::from(rows).saturating_mul(u32::from(cols));
    u16::try_from(cells).map_or(count, |c| count.min(c))
}

/// The one entry that moves the cursor: clamp into the grid, clear pending wrap.
pub(crate) fn set(term: &mut Term, row: u16, col: u16) {
    let (row, col) = super::coord::clamp_cursor(row, col, term.size);
    let c = &mut term.screen_state_mut().cursor;
    c.row = row;
    c.col = col;
    c.pending_wrap = false;
}

/// CR.
pub(crate) fn carriage_return(term: &mut Term) {
    let row = term.screen_state().cursor.row;
    let col = cr_col(
        term.screen_state().cursor.col,
        term.region.left,
        term.modes.get(Mode::Origin),
    );
    set(term, row, col);
}

/// CUP semantics: 1-based `row`/`col` (0 counts as 1), origin-relative, clamped into the region
/// in origin mode and into the grid otherwise.
pub(crate) fn set_pos_1based(term: &mut Term, row: u16, col: u16) {
    let (row_off, row_max, col_off, col_max) = if term.modes.get(Mode::Origin) {
        (
            term.region.top,
            term.region.bottom,
            term.region.left,
            term.region.right,
        )
    } else {
        (0, sat_sub(term.size.rows, 1), 0, sat_sub(term.size.cols, 1))
    };
    let r = clamp(sat_add(row_off, sat_sub(row.max(1), 1)), row_off, row_max);
    let c = clamp(sat_add(col_off, sat_sub(col.max(1), 1)), col_off, col_max);
    set(term, r, c);
}

fn origin_row(term: &Term) -> u16 {
    let row = term.screen_state().cursor.row;
    if term.modes.get(Mode::Origin) {
        sat_sub(row, term.region.top)
    } else {
        row
    }
}

fn origin_col(term: &Term) -> u16 {
    let col = term.screen_state().cursor.col;
    if term.modes.get(Mode::Origin) {
        sat_sub(col, term.region.left)
    } else {
        col
    }
}

/// Applies a motion op. Index-family ops (`Index`, `NextLineEsc`, `ReverseIndex`, `BackIndex`,
/// `ForwardIndex`) are handled by `take_step` and ignored here.
pub(crate) fn apply_move(term: &mut Term, wraps: &impl RowWraps, op: CursorOp) {
    let (row, col) = {
        let c = term.screen_state().cursor;
        (c.row, c.col)
    };
    let r = term.region;
    let size = term.size;
    match op {
        CursorOp::Up(n) => set(term, cuu(row, r.top, n), col),
        CursorOp::Down(n) => set(term, cud(row, r.bottom, n, size.rows), col),
        CursorOp::Forward(n) => set(term, row, cuf(col, r.right, n, size.cols)),
        CursorOp::Back(n) => back(term, wraps, n),
        CursorOp::NextLine(n) => {
            let down = cud(row, r.bottom, n, size.rows);
            set(term, down, cr_col(col, r.left, false));
        }
        CursorOp::PrevLine(n) => {
            let up = cuu(row, r.top, n);
            set(term, up, cr_col(col, r.left, false));
        }
        CursorOp::Column(c) => {
            let rel = origin_row(term);
            set_pos_1based(term, sat_add(rel, 1), c);
        }
        CursorOp::ColumnRel(n) => {
            let rel = origin_col(term);
            let row_rel = origin_row(term);
            set_pos_1based(term, sat_add(row_rel, 1), sat_add(sat_add(rel, n), 1));
        }
        CursorOp::Row(r1) => {
            let rel = origin_col(term);
            set_pos_1based(term, r1, sat_add(rel, 1));
        }
        CursorOp::RowRel(n) => {
            let rel = origin_col(term);
            let row_rel = origin_row(term);
            set_pos_1based(term, sat_add(sat_add(row_rel, n), 1), sat_add(rel, 1));
        }
        CursorOp::Position { row, col } => set_pos_1based(term, row, col),
        CursorOp::Index
        | CursorOp::NextLineEsc
        | CursorOp::ReverseIndex
        | CursorOp::BackIndex
        | CursorOp::ForwardIndex => {}
    }
}

/// Position after moving `count` cells back through a band of `rows x width` cells that wraps from its
/// top-left cell to its bottom-right one (mode 1045). Costs O(1) however large `count` is.
fn cycle_back(
    row: u16,
    col: u16,
    top: u16,
    left: u16,
    width: u16,
    rows_in: u16,
    count: u16,
) -> (u16, u16) {
    let w = u64::from(width).max(1);
    let band = w.saturating_mul(u64::from(rows_in).max(1));
    let lin = u64::from(sat_sub(row, top))
        .saturating_mul(w)
        .saturating_add(u64::from(sat_sub(col, left)));
    let back_by = u64::from(count).checked_rem(band).unwrap_or(0);
    let lin = lin
        .saturating_add(band)
        .saturating_sub(back_by)
        .checked_rem(band)
        .unwrap_or(0);
    let row = u16::try_from(lin.checked_div(w).unwrap_or(0)).unwrap_or(0);
    let col = u16::try_from(lin.checked_rem(w).unwrap_or(0)).unwrap_or(0);
    (sat_add(top, row), sat_add(left, col))
}

/// CUB and BS: plain stop at the left limit, or the reverse-wrap walk of modes 45 and 1045.
///
/// The walk follows libghostty step for step, so a cursor outside the margins behaves as it does there.
/// Rows stepped through are at most `rows`; once mode 1045 is inside its band the rest is one
/// modular step, so a hostile count costs no more than a small one.
fn back(term: &mut Term, wraps: &impl RowWraps, n: u16) {
    let (mut row, mut col, pending) = {
        let c = term.screen_state().cursor;
        (c.row, c.col, c.pending_wrap)
    };
    let wrap_mode = term.modes.get(Mode::Wraparound)
        && (term.modes.get(Mode::ReverseWrap) || term.modes.get(Mode::ReverseWrapExtended));
    if !wrap_mode {
        set(term, row, cub(col, term.region.left, n, term.size.cols));
        return;
    }
    let extended = term.modes.get(Mode::ReverseWrapExtended);
    let r = term.region;
    let left = if col >= r.left { r.left } else { 0 };
    let (top, bottom, right) = (r.top, r.bottom, r.right);
    let mut count = sat_sub(n, u16::from(pending));
    if count > 0 && col == left && !extended && row <= top {
        set(term, top, left);
        return;
    }
    while count > 0 {
        if extended && (left..=right).contains(&col) && (top..=bottom).contains(&row) {
            let width = sat_add(sat_sub(right, left), 1);
            let rows_in = sat_add(sat_sub(bottom, top), 1);
            (row, col) = cycle_back(row, col, top, left, width, rows_in, count);
            break;
        }
        let amount = count.min(sat_sub(col, left));
        col = sat_sub(col, amount);
        count = sat_sub(count, amount);
        if count == 0 {
            break;
        }
        if row == top {
            if !extended {
                break;
            }
            (row, col) = (bottom, right);
        } else if row == 0 || (!extended && !wraps.wraps(sat_sub(row, 1))) {
            break;
        } else {
            (row, col) = (sat_sub(row, 1), right);
        }
        count = sat_sub(count, 1);
    }
    set(term, row, col);
}

/// Clears pending wrap on both screens when the cursor is no longer on the right limit
/// (the margins moved under it).
pub(crate) fn revalidate_pending_wrap(term: &mut Term) {
    let right = term.region.right;
    let cols = term.size.cols;
    for key in [ScreenKey::Primary, ScreenKey::Alternate] {
        let c = &mut term.state_mut(key).cursor;
        if c.pending_wrap && c.col != limit_of(c.col, right, cols) {
            c.pending_wrap = false;
        }
    }
}

/// DECSC: remembers cursor, pending wrap, style (never the link), protection, origin and charsets.
pub(crate) fn save(term: &mut Term) {
    let origin = term.modes.get(Mode::Origin);
    let st = term.screen_state_mut();
    let mut style: Style = st.pen.style.style();
    style.link = LinkId::NONE;
    st.saved = Some(SavedCursor {
        cursor: st.cursor,
        style,
        protected: st.pen.protected,
        origin,
        charsets: st.charsets,
    });
}

/// DECRC. With nothing saved: home, default pen, protection off, origin off, default charsets.
/// The pen's hyperlink is neither restored nor closed; pending wrap survives only on the limit.
pub(crate) fn restore(term: &mut Term) {
    let saved = term.screen_state().saved;
    let defaults = SavedCursor {
        cursor: super::state::Cursor::default(),
        style: Style::default(),
        protected: false,
        origin: false,
        charsets: CharsetState::default(),
    };
    let s = saved.unwrap_or(defaults);
    term.modes.set(Mode::Origin, s.origin);
    let (row, col) = super::coord::clamp_cursor(s.cursor.row, s.cursor.col, term.size);
    let st = term.screen_state_mut();
    st.cursor.row = row;
    st.cursor.col = col;
    st.cursor.pending_wrap = s.cursor.pending_wrap;
    st.pen.style.set(|style| *style = s.style);
    st.pen.protected = s.protected;
    st.charsets = s.charsets;
    revalidate_pending_wrap(term);
}

/// The index-family operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IndexKind {
    /// IND.
    Index,
    /// NEL's vertical half (the caller then runs CR).
    NextLine,
    /// RI.
    Reverse,
    /// DECBI.
    BackIndex,
    /// DECFI.
    ForwardIndex,
}

/// What the caller still has to do after the cursor part of an index operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IndexStep {
    /// The cursor moved (or the operation is complete).
    Moved,
    /// The cursor was at the bottom margin: scroll the region up by one line.
    ScrollUp,
    /// The cursor was at the top margin: scroll the region down by one line.
    ScrollDown,
    /// DECBI at the left margin: insert one column at the left margin.
    InsertColumn,
    /// DECFI at the right margin: delete one column at the left margin.
    DeleteColumn,
    /// Nothing to do (an edge outside the scrolling band).
    Stay,
}

/// Performs the cursor half of an index operation and says what the caller must scroll.
///
/// Pending wrap is cleared first, except by a reverse index that scrolls (libghostty restores it).
pub(crate) fn take_step(term: &mut Term, kind: IndexKind) -> IndexStep {
    let (row, col) = {
        let c = term.screen_state().cursor;
        (c.row, c.col)
    };
    let r = term.region;
    let inside_cols = col >= r.left && col <= r.right;
    match kind {
        IndexKind::Index | IndexKind::NextLine => {
            term.screen_state_mut().cursor.pending_wrap = false;
            if row == r.bottom {
                return if inside_cols {
                    IndexStep::ScrollUp
                } else {
                    IndexStep::Stay
                };
            }
            if row.saturating_add(1) < term.size.rows {
                set(term, row.saturating_add(1), col);
                return IndexStep::Moved;
            }
            IndexStep::Stay
        }
        IndexKind::Reverse => {
            if row == r.top && inside_cols {
                return IndexStep::ScrollDown;
            }
            set(term, cuu(row, r.top, 1), col);
            IndexStep::Moved
        }
        IndexKind::BackIndex => {
            term.screen_state_mut().cursor.pending_wrap = false;
            if col == r.left {
                return IndexStep::InsertColumn;
            }
            if col > 0 {
                set(term, row, col.saturating_sub(1));
                return IndexStep::Moved;
            }
            IndexStep::Stay
        }
        IndexKind::ForwardIndex => {
            term.screen_state_mut().cursor.pending_wrap = false;
            if col == r.right {
                return IndexStep::DeleteColumn;
            }
            if col.saturating_add(1) < term.size.cols {
                set(term, row, col.saturating_add(1));
                return IndexStep::Moved;
            }
            IndexStep::Stay
        }
    }
}

/// DECSCUSR: shape now, blink through mode 12 (0 means the host default, blinking unless the host fixed it).
pub(crate) fn apply_cursor_style(term: &mut Term, op: CursorStyleOp) {
    match op {
        CursorStyleOp::Default => term.reset_cursor_style(),
        CursorStyleOp::Set { shape, blink } => {
            term.cursor_style.shape = shape;
            term.cursor_style.is_default = false;
            term.modes.set(Mode::CursorBlinking, blink);
        }
    }
}

/// The cursor the renderer draws, for the active screen. The one assembly of `CursorView`: position
/// and pending wrap from the screen state, shape from DECSCUSR, visibility from mode 25, blinking
/// from mode 12 and the colour from `Colours::cursor`.
#[must_use]
pub(crate) fn view(term: &Term) -> CursorView {
    let c = term.screen_state().cursor;
    CursorView {
        row: c.row,
        col: c.col,
        pending_wrap: c.pending_wrap,
        shape: term.cursor_style.shape,
        visible: term.modes.get(Mode::CursorVisible),
        blinking: term.modes.get(Mode::CursorBlinking),
        colour: term.colours.cursor,
    }
}
