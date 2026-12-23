//! The reading API of stored and live lines: bounded, resumable reads of text, row counts at a
//! width that finish across calls, and the per-reader block cache that keeps a full scan from
//! decoding a block per line. Rows are numbered from the first row of `first_line` at the
//! width asked.

mod cache;
mod index;
mod locate;
mod read;
mod row_map;
mod rows;
mod screen_lines;
mod source;
mod space;
mod types;

use std::ops::Range;

pub use cache::{BlockCache, DEFAULT_CACHE_BYTES, MIN_CACHE_BYTES};
pub(crate) use index::advance_view;
pub use index::RowIndex;
pub(crate) use locate::offset_at_row;
pub use row_map::{
    scan_block_calls, state_of_calls, BlockSpan, RowGuess, Rows, SealedRows, REFINE_MAX_BYTES,
};
pub(crate) use rows::{mode_of, rows_of_line};
pub use screen_lines::ScreenLines;
pub(crate) use space::{
    cell_place as cell_place_of, line_rows, row_before, Got, LineMap, LineSpace, LineText,
};
pub use types::{
    LineBounds, LineCell, LineCellRel, LineRead, LineResume, LineWindow, LocateLimits,
    LocateResume, Located, ReadLimits, RowCount, RowRef, RowSpan, WidthProgress, WidthStep,
    MAX_READ_BYTES,
};

use crate::storage::history::ReadError;
use crate::storage::ids::{LineId, Pos};

/// Reads of stored and live lines at one instant, over a snapshot or a screen's lines.
pub trait LineSource {
    /// The range of lines the source holds.
    fn bounds(&self) -> LineBounds;
    /// Appends lines from `first` as text, a newline after each; stops at a limit and says where
    /// to resume. Trailing spaces are trimmed and a Kitty placeholder is one space.
    fn read_lines(
        &self,
        first: Pos,
        limits: &ReadLimits,
        resume: LineResume,
        cache: &mut BlockCache,
        out: &mut String,
    ) -> Result<LineRead, ReadError>;
    /// Appends the text from `first` to `last`, both inclusive, widened to whole clusters;
    /// newlines go between lines only.
    fn read_cells(
        &self,
        first: Pos,
        last: Pos,
        limits: &ReadLimits,
        resume: LineResume,
        cache: &mut BlockCache,
        out: &mut String,
    ) -> Result<LineRead, ReadError>;
    /// Resolves ascending byte offsets of `line`'s emitted text to rows and columns at `width`.
    /// Offsets index the joined text of `line` and the stored lines that continue it.
    fn locate(
        &self,
        width: u16,
        line: LineId,
        offsets: &[usize],
        limits: &LocateLimits,
        cache: &mut BlockCache,
        out: &mut Vec<LineCell>,
    ) -> Result<Located, ReadError>;
    /// The rows the lines in `lines` span at `width`.
    fn rows_of_lines(
        &self,
        width: u16,
        lines: Range<LineId>,
        cache: &mut BlockCache,
    ) -> Result<RowSpan, ReadError>;
    /// The line holding `row` and the row's index inside it.
    fn line_of_row(
        &self,
        width: u16,
        row: u64,
        cache: &mut BlockCache,
    ) -> Result<Option<(LineId, u32)>, ReadError>;
    /// Rows in the source; inexact while a block is unscanned.
    fn total_rows(&self, width: u16, cache: &mut BlockCache) -> Result<RowCount, ReadError>;
    /// Row and column of `pos`.
    fn row_of(&self, width: u16, pos: Pos, cache: &mut BlockCache) -> Result<RowRef, ReadError>;
    /// The position at `row`, `col`.
    fn pos_at_row(
        &self,
        width: u16,
        row: u64,
        col: u16,
        cache: &mut BlockCache,
    ) -> Result<Option<Pos>, ReadError>;
    /// The lines a window of `rows` rows from `top_row` touches.
    fn view_lines(
        &self,
        width: u16,
        top_row: u64,
        rows: u16,
        cache: &mut BlockCache,
        out: &mut Vec<LineWindow>,
    ) -> Result<(), ReadError>;
    /// Whether the next stored line continues `line` (a piece the size limit cut).
    fn continues(&self, line: LineId) -> Result<bool, ReadError>;
}
