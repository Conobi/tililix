//! `LineSource` for a history snapshot and for a screen's lines.

use std::ops::Range;

use super::index::advance_view;
use super::row_map::scan_counted;
use super::rows::state_of;
use super::screen_lines::ScreenLines;
use super::space::LineSpace;
use super::types::{
    LineBounds, LineCell, LineCellRel, LineRead, LineResume, LineWindow, LocateLimits, Located,
    ReadLimits, RowCount, RowRef, RowSpan, WidthProgress, WidthStep,
};
use super::{BlockCache, LineSource};
use crate::storage::block::WidthState;
use crate::storage::codec::BlockCodec;
use crate::storage::freeze::id_of;
use crate::storage::history::{BlockList, HistorySnapshot, ReadError};
use crate::storage::ids::{LineId, Pos};
use crate::sync::lock;

/// Scans the blocks of `list` that are not exact at `width`, oldest first, within `step`, keeping
/// the result in the block memos only: for a view the shared index cannot serve.
pub(crate) fn advance_blocks(
    list: &BlockList,
    codec: &dyn BlockCodec,
    cache: &mut BlockCache,
    width: u16,
    step: WidthStep,
) -> WidthProgress {
    let width = width.max(1);
    let (mut budget, mut scanned, mut done) = (step.max_scan_bytes, 0_usize, 0_usize);
    for e in list.iter() {
        let exact = match state_of(&e.block, width) {
            Some(WidthState::Exact { .. }) => true,
            _ if budget == 0 => false,
            _ => {
                let s = scan_counted(&e.block, codec, cache, width, budget);
                budget = budget.saturating_sub(s.scanned);
                scanned = scanned.saturating_add(s.scanned);
                matches!(s.state, WidthState::Exact { .. })
            }
        };
        done = done.saturating_add(usize::from(exact));
    }
    WidthProgress {
        blocks_done: done,
        blocks_total: list.len(),
        scanned_bytes: scanned,
    }
}

macro_rules! source_methods {
    ($t:ty) => {
        impl $t {
            /// The range of lines held.
            pub fn bounds(&self) -> LineBounds {
                self.bounds_impl()
            }

            /// See [`LineSource::read_lines`].
            pub fn read_lines(
                &self,
                first: Pos,
                limits: &ReadLimits,
                resume: LineResume,
                cache: &mut BlockCache,
                out: &mut String,
            ) -> Result<LineRead, ReadError> {
                self.run(|s| s.read_lines(first, limits, resume, cache, out))
            }

            /// See [`LineSource::read_cells`].
            pub fn read_cells(
                &self,
                first: Pos,
                last: Pos,
                limits: &ReadLimits,
                resume: LineResume,
                cache: &mut BlockCache,
                out: &mut String,
            ) -> Result<LineRead, ReadError> {
                self.run(|s| s.read_cells(first, last, limits, resume, cache, out))
            }

            /// See [`LineSource::locate`].
            pub fn locate(
                &self,
                width: u16,
                line: LineId,
                offsets: &[usize],
                limits: &LocateLimits,
                cache: &mut BlockCache,
                out: &mut Vec<LineCell>,
            ) -> Result<Located, ReadError> {
                self.run(|s| s.locate(width, line, offsets, limits, cache, out))
            }

            /// [`locate`](Self::locate) with rows counted from the first row of `line` (across
            /// the pieces that continue it); it never reads the row index, so it never answers
            /// `NotReady`. Offsets and resuming work as in `locate`.
            pub fn locate_in_line(
                &self,
                width: u16,
                line: LineId,
                offsets: &[usize],
                limits: &LocateLimits,
                cache: &mut BlockCache,
                out: &mut Vec<LineCellRel>,
            ) -> Result<Located, ReadError> {
                self.run(|s| s.locate_in_line(width, line, offsets, limits, cache, out))
            }

            /// See [`LineSource::rows_of_lines`].
            pub fn rows_of_lines(
                &self,
                width: u16,
                lines: Range<LineId>,
                cache: &mut BlockCache,
            ) -> Result<RowSpan, ReadError> {
                self.run(|s| s.rows_of_lines(width, lines, cache))
            }

            /// See [`LineSource::line_of_row`].
            pub fn line_of_row(
                &self,
                width: u16,
                row: u64,
                cache: &mut BlockCache,
            ) -> Result<Option<(LineId, u32)>, ReadError> {
                self.run(|s| s.line_of_row(width, row, cache))
            }

            /// See [`LineSource::total_rows`].
            pub fn total_rows(
                &self,
                width: u16,
                cache: &mut BlockCache,
            ) -> Result<RowCount, ReadError> {
                self.run(|s| s.total_rows(width, cache))
            }

            /// See [`LineSource::row_of`].
            pub fn row_of(
                &self,
                width: u16,
                pos: Pos,
                cache: &mut BlockCache,
            ) -> Result<RowRef, ReadError> {
                self.run(|s| s.row_of(width, pos, cache))
            }

            /// See [`LineSource::pos_at_row`].
            pub fn pos_at_row(
                &self,
                width: u16,
                row: u64,
                col: u16,
                cache: &mut BlockCache,
            ) -> Result<Option<Pos>, ReadError> {
                self.run(|s| s.pos_at_row(width, row, col, cache))
            }

            /// See [`LineSource::view_lines`].
            pub fn view_lines(
                &self,
                width: u16,
                top_row: u64,
                rows: u16,
                cache: &mut BlockCache,
                out: &mut Vec<LineWindow>,
            ) -> Result<(), ReadError> {
                self.run(|s| s.view_lines(width, top_row, rows, cache, out))
            }

            /// See [`LineSource::continues`].
            pub fn continues(&self, line: LineId) -> Result<bool, ReadError> {
                self.run(|s| s.continues(line.get()))
            }

            /// Cells of `line` as stored, read from resident data without decoding a block:
            /// a cheap size bound before any work on the line. `Ok(None)` outside the source.
            pub fn line_cells(&self, line: LineId) -> Result<Option<u32>, ReadError> {
                self.run(|s| Ok(s.resident_cells(line.get())))
            }
        }

        impl LineSource for $t {
            fn bounds(&self) -> LineBounds {
                <$t>::bounds(self)
            }
            fn read_lines(
                &self,
                first: Pos,
                limits: &ReadLimits,
                resume: LineResume,
                cache: &mut BlockCache,
                out: &mut String,
            ) -> Result<LineRead, ReadError> {
                <$t>::read_lines(self, first, limits, resume, cache, out)
            }
            fn read_cells(
                &self,
                first: Pos,
                last: Pos,
                limits: &ReadLimits,
                resume: LineResume,
                cache: &mut BlockCache,
                out: &mut String,
            ) -> Result<LineRead, ReadError> {
                <$t>::read_cells(self, first, last, limits, resume, cache, out)
            }
            fn locate(
                &self,
                width: u16,
                line: LineId,
                offsets: &[usize],
                limits: &LocateLimits,
                cache: &mut BlockCache,
                out: &mut Vec<LineCell>,
            ) -> Result<Located, ReadError> {
                <$t>::locate(self, width, line, offsets, limits, cache, out)
            }
            fn rows_of_lines(
                &self,
                width: u16,
                lines: Range<LineId>,
                cache: &mut BlockCache,
            ) -> Result<RowSpan, ReadError> {
                <$t>::rows_of_lines(self, width, lines, cache)
            }
            fn line_of_row(
                &self,
                width: u16,
                row: u64,
                cache: &mut BlockCache,
            ) -> Result<Option<(LineId, u32)>, ReadError> {
                <$t>::line_of_row(self, width, row, cache)
            }
            fn total_rows(
                &self,
                width: u16,
                cache: &mut BlockCache,
            ) -> Result<RowCount, ReadError> {
                <$t>::total_rows(self, width, cache)
            }
            fn row_of(
                &self,
                width: u16,
                pos: Pos,
                cache: &mut BlockCache,
            ) -> Result<RowRef, ReadError> {
                <$t>::row_of(self, width, pos, cache)
            }
            fn pos_at_row(
                &self,
                width: u16,
                row: u64,
                col: u16,
                cache: &mut BlockCache,
            ) -> Result<Option<Pos>, ReadError> {
                <$t>::pos_at_row(self, width, row, col, cache)
            }
            fn view_lines(
                &self,
                width: u16,
                top_row: u64,
                rows: u16,
                cache: &mut BlockCache,
                out: &mut Vec<LineWindow>,
            ) -> Result<(), ReadError> {
                <$t>::view_lines(self, width, top_row, rows, cache, out)
            }
            fn continues(&self, line: LineId) -> Result<bool, ReadError> {
                <$t>::continues(self, line)
            }
        }
    };
}

source_methods!(HistorySnapshot);
source_methods!(ScreenLines);

impl HistorySnapshot {
    pub(crate) fn run<R>(
        &self,
        f: impl FnOnce(&LineSpace<'_>) -> Result<R, ReadError>,
    ) -> Result<R, ReadError> {
        let view = self.view()?;
        let space = LineSpace {
            list: &view.list,
            first: view.first_line,
            sealed_end: view.sealed_end,
            mem_first: view.sealed_end,
            mem: &[],
            codec: &*self.0.codec,
            index: &view.index,
            view_id: view.id,
        };
        f(&space)
    }

    fn bounds_impl(&self) -> LineBounds {
        let (first, end) = (self.first_line(), self.sealed_end());
        LineBounds {
            first_line: first,
            sealed_end: end,
            end_line: end,
        }
    }

    /// Scans the blocks not yet exact at `width`, oldest first, spending at most `step` bytes
    /// of text; the host calls it from its maintenance timer until the blocks are done.
    pub fn advance_widths(&self, width: u16, step: WidthStep) -> WidthProgress {
        let Ok(view) = self.view() else {
            return WidthProgress {
                blocks_done: 0,
                blocks_total: 0,
                scanned_bytes: 0,
            };
        };
        let mut cache = lock(&self.0.cache);
        advance_view(&view, &*self.0.codec, &mut cache, width, step, false)
    }
}

impl ScreenLines {
    pub(crate) fn run<R>(
        &self,
        f: impl FnOnce(&LineSpace<'_>) -> Result<R, ReadError>,
    ) -> Result<R, ReadError> {
        f(&self.space())
    }

    fn bounds_impl(&self) -> LineBounds {
        let sp = self.space();
        LineBounds {
            first_line: id_of(sp.first),
            sealed_end: id_of(sp.sealed_end),
            end_line: id_of(sp.end()),
        }
    }

    /// Clusters around `at`: up to `radius` (at most 4096) on each side, a line break one
    /// `"\n"` cluster; returns the index of `at`'s own cluster in `out`.
    pub fn line_chars(
        &self,
        at: Pos,
        radius: u16,
        cache: &mut BlockCache,
        out: &mut Vec<String>,
    ) -> Result<usize, ReadError> {
        self.run(|s| s.line_chars(at, radius, cache, out))
    }
}
