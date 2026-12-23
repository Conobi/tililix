//! Limits, results and tokens of the line API.

use crate::storage::ids::LineId;

/// Largest `ReadLimits::max_bytes` a read accepts; above it the read is `BudgetTooLarge`.
pub const MAX_READ_BYTES: usize = 64 * 1024 * 1024;

/// How much a read may take and decode.
#[derive(Clone, Copy, Debug)]
pub struct ReadLimits {
    /// Lines a read completes at most.
    pub max_lines: usize,
    /// Bytes a read appends at most, newlines included.
    pub max_bytes: usize,
    /// Blocks the read may decode through its cache (hits are free); at least 1 is used.
    pub max_blocks_decoded: usize,
}

/// Where a partly read line goes on: a byte offset in the emitted text of that line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineResume {
    /// Byte offset in the emitted text; always a cluster boundary.
    pub byte: usize,
}

/// What a read gave back; the text is in the caller's buffer.
#[derive(Clone, Copy, Debug)]
pub struct LineRead {
    /// Lines read completely.
    pub lines: usize,
    /// Bytes appended.
    pub bytes: usize,
    /// First line not read completely.
    pub next_line: LineId,
    /// Where to resume inside `next_line`.
    pub next: LineResume,
    /// The read stopped on `max_blocks_decoded`: call again.
    pub decode_pending: bool,
}

/// Bounds of a locate call.
#[derive(Clone, Copy, Debug)]
pub struct LocateLimits {
    /// Scan work one call may spend; ASCII text is scanned eight bytes per unit.
    pub max_scan_bytes: usize,
}

/// Where a locate stopped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocateResume {
    /// The line.
    pub line: u64,
    /// The byte offset reached.
    pub byte: usize,
}

/// A locate call's result.
#[derive(Clone, Debug)]
pub struct Located {
    /// Offsets resolved (and pushed to the output).
    pub located: usize,
    /// All offsets were resolved.
    pub complete: bool,
    /// Where an incomplete call stopped: the piece it reached and that piece's first byte in the
    /// joined text. Resume at `next.line` with the remaining offsets minus `next.byte`.
    pub next: LocateResume,
}

/// A byte offset resolved to a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineCell {
    /// The line is below the kept history.
    Pruned,
    /// Row (relative to `first_line`), column, and whether the cluster was clipped at the edge.
    At {
        /// Row.
        row: u64,
        /// Column.
        col: u16,
        /// A wide cluster wider than the row, drawn clipped.
        clipped: bool,
    },
}

/// A byte offset resolved to a place inside its line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineCellRel {
    /// The line is below the kept history.
    Pruned,
    /// Row counted from the first row of the line asked about, across the pieces that continue
    /// it; the column; and whether the cluster was clipped at the edge.
    At {
        /// Row inside the line.
        row_in_line: u32,
        /// Column.
        col: u16,
        /// A wide cluster wider than the row, drawn clipped.
        clipped: bool,
    },
}

/// The rows a line range spans at a width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowSpan {
    /// Row of the first line's first row.
    pub first_row: u64,
    /// Rows the lines take.
    pub rows: u32,
}

impl RowSpan {
    /// The answer for a line outside the source's range.
    pub const PRUNED: RowSpan = RowSpan {
        first_row: 0,
        rows: 0,
    };
}

/// A row and a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowRef {
    /// Row, relative to `first_line`.
    pub row: u64,
    /// Column.
    pub col: u16,
}

/// A row count and whether it is final.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowCount {
    /// Rows known.
    pub rows: u64,
    /// Every block was scanned: the count is exact.
    pub exact: bool,
}

/// One line a view window touches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineWindow {
    /// The line.
    pub line: LineId,
    /// Cell offset of the window's first row of this line.
    pub first_off: u32,
    /// That row is the line's first.
    pub line_start: bool,
    /// The window's last row of this line is the line's last.
    pub line_end: bool,
}

/// What a `LineSource` holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineBounds {
    /// The oldest kept line.
    pub first_line: LineId,
    /// One past the last sealed line.
    pub sealed_end: LineId,
    /// One past the last readable line.
    pub end_line: LineId,
}

/// Progress of a width scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WidthProgress {
    /// Blocks whose row count is exact.
    pub blocks_done: usize,
    /// Blocks in the source.
    pub blocks_total: usize,
    /// Work this call spent.
    pub scanned_bytes: usize,
}

/// How much one width-scan call may do.
#[derive(Clone, Copy, Debug)]
pub struct WidthStep {
    /// Bytes of text one call may scan.
    pub max_scan_bytes: usize,
}
