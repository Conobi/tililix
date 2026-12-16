//! Resize with eager reflow of the live grid, and the thaw/truncate steps around it.

use crate::storage::grid::Size;
use crate::storage::ids::LineId;
use crate::storage::screen::Screen;
use crate::storage::tables::Tables;

mod apply;
pub mod cells;
pub mod fit;
pub mod place;
mod pull;
mod reflow;
pub mod truncate;

pub use cells::cells_of_line;
pub use fit::{choose_window, Window};
pub use place::{place_cells, PlacedRow};
pub use truncate::{TruncateReport, TRUNCATE_MAX_BYTES, TRUNCATE_MAX_LINES};

/// Most rows a thawed open line may expand to; a longer one stays open.
pub const MAX_THAW_ROWS: usize = 32_768;

/// What follows the resize for a shell that redraws its prompt.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PromptRedraw {
    /// Nothing.
    None,
    /// The shell will redraw from this line: truncate the stored tail there (blank rows kept).
    Truncate(LineId),
}

/// Options of one resize.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ResizeOpts {
    /// Re-wrap the live rows on a width change (the primary screen); off cuts and pads.
    pub reflow: bool,
    /// When the grid grows taller, pull stored lines back into the new rows.
    pub pull_history: bool,
    /// The prompt-redraw step.
    pub prompt: PromptRedraw,
}

/// A cursor to move with the content: a live position.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CursorTrack {
    /// Row, 0 at the top.
    pub row: u16,
    /// Column.
    pub col: u16,
    /// The cursor waits past the last column.
    pub pending_wrap: bool,
}

/// What a resize did.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ResizeReport {
    /// The size now in force.
    pub size: Size,
    /// Rows moved from the top of the grid into history.
    pub rows_frozen: u32,
    /// Stored lines pulled back into the grid.
    pub lines_thawed: u32,
    /// Rows below the cursor that did not fit and were dropped.
    pub dropped_rows: u16,
    /// A thaw stopped before this line because its block is corrupt.
    pub pull_stopped_at: Option<LineId>,
    /// The tail epoch changed (stored lines retreated or were cut).
    pub tail_changed: bool,
}

/// Why a resize was refused; nothing changed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum ResizeError {
    /// The grid would exceed the cell cap (a zero side is raised to one, not refused).
    TooLarge,
}

impl Screen {
    /// Resizes the grid to `size`, moving the tracked cursors with their cells.
    ///
    /// Validates first (`Size::checked`): a refusal changes nothing. On a width change with
    /// `opts.reflow` the live rows are re-wrapped eagerly; rows that no longer fit above the
    /// window are frozen into history (the open prefix joins the line at the top), rows below the
    /// cursor that cannot fit are dropped and counted. With `opts.pull_history`, a taller grid
    /// pulls stored lines back (see `pull`). Allocation is bounded by the new grid and by the
    /// capped thaw (`MAX_THAW_ROWS`); a refused reserve skips the thaw, it never aborts.
    pub fn resize(
        &mut self,
        tables: &mut Tables,
        size: Size,
        opts: ResizeOpts,
        tracks: &mut [CursorTrack],
    ) -> Result<ResizeReport, ResizeError> {
        let size = Size::checked(size.rows, size.cols).map_err(|_| ResizeError::TooLarge)?;
        let mut report = ResizeReport {
            size,
            rows_frozen: 0,
            lines_thawed: 0,
            dropped_rows: 0,
            pull_stopped_at: None,
            tail_changed: false,
        };
        self.settle(tables);
        if size != self.size() {
            self.resize_grid(tables, size, opts, tracks, &mut report)?;
        }
        if let PromptRedraw::Truncate(from) = opts.prompt {
            let before = self.frozen().tail_epoch();
            self.truncate_tail(from, true);
            report.tail_changed |= self.frozen().tail_epoch() != before;
        }
        Ok(report)
    }
}
