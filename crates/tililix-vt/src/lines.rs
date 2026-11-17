//! The fork's line index: history addressed by logical line (the text between
//! two line ends, soft wraps joined) instead of by screen row.
//!
//! Line ids start at a large constant and never go back, even when history is
//! pruned or erased, so a copy keyed by line survives resizes. Every call acts
//! on the primary screen, whichever screen is active, and every row is
//! absolute: the position in the list plus [`LineState::rows_pruned`]. Like the
//! row reader, the calls take no lock: the caller holds the terminal lock. They
//! read compressed history without restoring it, and each may advance the
//! index by a bounded number of pages (see [`LineState::index_ready`]).

use crate::ffi;
use crate::terminal::Terminal;
use crate::VtError;

/// The `start` row [`Terminal::lines_rows`] gives a line it cannot locate.
pub const ROW_PRUNED: u64 = ffi::GHOSTTY_ROW_PRUNED;

/// The most bytes one [`Terminal::read_lines`] call may ask for: the library
/// allocates its budget up front.
pub const MAX_READ_BYTES: usize = 1 << 26;

/// The library keeps this many edits; asking for more gains nothing.
pub const MAX_EDITS: usize = 16;

/// The line counters of the primary screen.
///
/// History lines are the lines that end above the active area; the line
/// crossing that boundary belongs to the tail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineState {
    /// Oldest line that starts in a live row; a line whose first rows were
    /// pruned is not counted.
    pub first_line: u64,
    /// One past the last complete history line the index reaches.
    pub end_line: u64,
    /// Rows removed from the top for good; the absolute row of row 0.
    pub rows_pruned: u64,
    /// Rows above the active area.
    pub history_rows: u64,
    /// Sequence of the newest edit.
    pub edit_seq: u64,
    /// An edit was lost before it was read: drop what was built from the lines
    /// and read them again. Cleared by [`Terminal::line_edits`] called with
    /// `since_seq == edit_seq`.
    pub edits_overflowed: bool,
    /// The index reaches the active area. After a flood it is false until a few
    /// calls caught up, and `end_line` is then the lines indexed so far.
    pub index_ready: bool,
}

/// One change to the lines of the history: `lines` lines from `first_line`
/// kept their ids but their text was cleared and may be redrawn. A real
/// line-count change is not an edit: it marks the log lost. `first_line == 0
/// && lines == 0` is the marker that stands for lost edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineEdit {
    /// Sequence number, from 1 and rising.
    pub seq: u64,
    /// Id of the first line rewritten.
    pub first_line: u64,
    /// Lines rewritten from `first_line`.
    pub lines: u64,
}

impl LineEdit {
    /// An all-zero edit, to size the buffer [`Terminal::line_edits`] fills.
    pub const EMPTY: Self = Self {
        seq: 0,
        first_line: 0,
        lines: 0,
    };
}

/// Where a byte of a line's text is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineCell {
    /// The row was lost to pruning.
    Pruned,
    At {
        /// Absolute row.
        row: u64,
        col: u32,
    },
}

impl LineCell {
    /// The cell as `(row, col)` counted from the first live row, the numbering
    /// of the viewport; `None` once pruned (or past what `usize` holds).
    pub fn on_screen(self, rows_pruned: u64) -> Option<(usize, usize)> {
        match self {
            Self::At { row, col } => Some((
                usize::try_from(row.checked_sub(rows_pruned)?).ok()?,
                usize::try_from(col).ok()?,
            )),
            Self::Pruned => None,
        }
    }

    fn from_raw(raw: ffi::GhosttyLineCell) -> Self {
        if raw.screen_row == ffi::GHOSTTY_ROW_PRUNED {
            Self::Pruned
        } else {
            Self::At {
                row: raw.screen_row,
                col: raw.col,
            }
        }
    }
}

/// Where [`Terminal::read_lines`] goes on inside a line it did not finish.
/// Opaque: pass back what a [`LineRead`] gave, or use the default to start a
/// line at its beginning.
#[derive(Debug, Clone, Copy, Default)]
pub struct LineResume(ffi::GhosttyLineResume);

/// What [`Terminal::read_lines`] did.
#[derive(Debug, Clone, Copy)]
pub struct LineRead {
    /// Lines written whole.
    pub lines: u64,
    /// Bytes appended.
    pub bytes: u64,
    /// Line to continue from, with `next`.
    pub next_line: u64,
    /// Where to go on inside `next_line`; the default at a line start.
    pub next: LineResume,
    /// Rows formatted by the call.
    pub rows_formatted: u64,
    /// No line follows `next_line`.
    pub reached_end: bool,
    /// The next call starts on a compressed page this one left undecoded and
    /// decodes it first (about a millisecond): a caller watching the clock
    /// starts it on a fresh budget. A call decodes one page at most, as its
    /// first action, and stops short when the next line needs another.
    pub page_boundary: bool,
}

/// Where [`Terminal::locate_bytes`] goes on after stopping short. Opaque; the
/// default starts at the line's beginning.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocateResume(ffi::GhosttyLocateResume);

/// What [`Terminal::locate_bytes`] achieved.
#[derive(Debug, Clone, Copy)]
pub struct Located {
    /// Leading offsets that got a cell (or [`LineCell::Pruned`]).
    pub located: usize,
    /// Every offset is answered or lies beyond the line's text. When false,
    /// call again with `next` and the offsets from `located` on.
    pub complete: bool,
    pub next: LocateResume,
}

fn read_failed(what: &'static str) -> impl Fn(i32) -> VtError {
    move |rc| VtError::ReadFailed(what, rc)
}

impl Terminal {
    /// The line counters of the primary screen.
    pub fn line_state(&self) -> Result<LineState, VtError> {
        let raw = ffi::terminal_data_line_state(
            self.raw_handle(),
            ffi::GhosttyTerminalLineState::init_sized(),
        )
        .map_err(read_failed("terminal_get(LINE_STATE)"))?;
        Ok(LineState {
            first_line: raw.first_line,
            end_line: raw.end_line,
            rows_pruned: raw.rows_pruned,
            history_rows: raw.history_rows,
            edit_seq: raw.edit_seq,
            edits_overflowed: raw.edits_overflowed,
            index_ready: raw.index_ready,
        })
    }

    /// Fills the front of `out` with the edits newer than `since_seq`, oldest
    /// first, and returns how many. At most [`MAX_EDITS`] are kept; if more
    /// were lost [`LineState::edits_overflowed`] is set.
    pub fn line_edits(&self, since_seq: u64, out: &mut [LineEdit]) -> Result<usize, VtError> {
        let mut raw = [ffi::GhosttyLineEdit {
            seq: 0,
            first_line: 0,
            lines: 0,
        }; MAX_EDITS];
        let cap = out.len().min(MAX_EDITS);
        let n = ffi::terminal_line_edits(self.raw_handle(), since_seq, &mut raw[..cap])
            .map_err(read_failed("terminal_line_edits"))?;
        for (dst, edit) in out.iter_mut().zip(&raw[..n]) {
            *dst = LineEdit {
                seq: edit.seq,
                first_line: edit.first_line,
                lines: edit.lines,
            };
        }
        Ok(n)
    }

    /// The line holding absolute `row`; rows of the tail get ids too. `None`
    /// when the row is pruned, past the end, or not indexed yet.
    pub fn row_line(&self, row: u64) -> Result<Option<u64>, VtError> {
        ffi::terminal_row_line(self.raw_handle(), row).map_err(read_failed("terminal_row_line"))
    }

    /// The lines of the first and last row of a view `len` rows tall, `offset`
    /// rows below the first live row (`rows_pruned` rows are gone). `None` for an empty
    /// view or while the index does not reach it.
    pub fn view_lines(&self, rows_pruned: u64, offset: u64, len: u64) -> Option<(u64, u64)> {
        let first_row = rows_pruned + offset;
        let first = self.row_line(first_row).ok()??;
        let last = self.row_line(first_row + len.checked_sub(1)?).ok()??;
        Some((first, last))
    }

    /// Writes the first absolute row of each of `sorted_lines` (ascending) into
    /// `out`, [`ROW_PRUNED`] for a line that cannot be located. One sweep, so
    /// cut a long list into slices to bound the time in one call. Errors when
    /// `out` and `sorted_lines` differ in length.
    pub fn lines_rows(&self, sorted_lines: &[u64], out: &mut [u64]) -> Result<(), VtError> {
        if out.len() != sorted_lines.len() {
            return Err(VtError::ReadFailed("terminal_lines_rows(len)", -2));
        }
        ffi::terminal_lines_rows(self.raw_handle(), sorted_lines, out)
            .map_err(read_failed("terminal_lines_rows"))
    }

    /// Appends lines from `first_line` to `out` as text: unwrapped, trailing
    /// spaces trimmed, a newline after every line. Stops after `max_lines`
    /// lines or `max_bytes` bytes at a line end; a line too long for the
    /// budget is written in pieces ending on row boundaries, and the next call
    /// takes `next_line` and `next` from the result (`resume` is `None` to
    /// start a line at its beginning). Errors when `max_bytes` exceeds
    /// [`MAX_READ_BYTES`]. Older lines than the oldest live one are
    /// skipped. On error `out` keeps its previous contents.
    pub fn read_lines(
        &self,
        first_line: u64,
        resume: Option<&LineResume>,
        max_lines: usize,
        max_bytes: usize,
        out: &mut Vec<u8>,
    ) -> Result<LineRead, VtError> {
        if max_bytes > MAX_READ_BYTES {
            return Err(VtError::ReadFailed("terminal_read_lines(max_bytes)", -2));
        }
        let raw = ffi::terminal_read_lines(
            self.raw_handle(),
            first_line,
            resume.map(|r| &r.0),
            max_lines,
            max_bytes,
            out,
        )
        .map_err(read_failed("terminal_read_lines"))?;
        Ok(LineRead {
            lines: raw.lines,
            bytes: raw.bytes,
            next_line: raw.next_line,
            next: LineResume(raw.next),
            rows_formatted: raw.rows_formatted,
            reached_end: raw.reached_end,
            page_boundary: raw.page_boundary,
        })
    }

    /// Finds where bytes of a line's text (the text [`Terminal::read_lines`]
    /// writes, without the newline) are on screen. `offsets` ascend, `out`
    /// holds at least as many cells, and the first [`Located::located`] get
    /// filled. Rows are formatted from `resume` until the largest offset is
    /// done or `max_rows` were formatted, so the cost follows the match's
    /// position, not the line's length. `None` when the line does not exist
    /// or is not indexed yet.
    pub fn locate_bytes(
        &self,
        line: u64,
        offsets: &[u64],
        resume: Option<&LocateResume>,
        max_rows: usize,
        out: &mut [LineCell],
    ) -> Result<Option<Located>, VtError> {
        if out.len() < offsets.len() {
            return Err(VtError::ReadFailed("terminal_locate_bytes(len)", -3));
        }
        let mut raw = vec![ffi::GhosttyLineCell::default(); offsets.len()];
        let result = ffi::terminal_locate_bytes(
            self.raw_handle(),
            line,
            offsets,
            resume.map(|r| &r.0),
            max_rows,
            &mut raw,
        )
        .map_err(read_failed("terminal_locate_bytes"))?;
        let Some(result) = result else {
            return Ok(None);
        };
        let located = result.located.min(offsets.len());
        for (dst, cell) in out.iter_mut().zip(&raw[..located]) {
            *dst = LineCell::from_raw(*cell);
        }
        Ok(Some(Located {
            located,
            complete: result.complete,
            next: LocateResume(result.next),
        }))
    }
}
