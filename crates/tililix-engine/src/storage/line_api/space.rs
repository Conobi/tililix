//! `LineSpace`: the sealed blocks plus lines held in memory, read as one numbered sequence.
//! Every reading algorithm lives here once; `HistorySnapshot` and `ScreenLines` build a space
//! and call it.

use std::ops::Range;

use super::rows::{mode_of, rows_of_line, scan_block, state_of, RowIndex};
use super::types::{RowCount, RowSpan};
use super::BlockCache;
use crate::storage::block::{DecodedBlock, LineFlags, WidthState};
use crate::storage::codec::BlockCodec;
use crate::storage::freeze::id_of;
use crate::storage::history::{BlockList, Entry, ReadError};
use crate::storage::wrap::Wrapped;
use crate::sync::{lock, Arc, Mutex};
use crate::unicode::WidthMode;

/// Scan work a position query may spend finishing the width scan before it answers `NotReady`.
pub(crate) const INLINE_SCAN_BYTES: usize = 16 * 1024;

/// A line held in memory: the closed tail, the open line, pending and live rows.
#[derive(Clone, Debug)]
pub(crate) struct LineText {
    pub(crate) text: String,
    pub(crate) cells: u32,
    pub(crate) flags: LineFlags,
}

/// A line of a space, borrowed from memory or from a decoded block.
pub(crate) enum Got<'a> {
    Mem(&'a LineText),
    Block(Arc<DecodedBlock>, usize),
}

impl Got<'_> {
    /// The style runs of the line, resolved.
    pub(crate) fn runs(&self) -> Vec<crate::storage::block::StyledRun> {
        match self {
            Got::Mem(_) => Vec::new(),
            Got::Block(d, i) => d.line(*i).map_or_else(Vec::new, |l| l.styled_runs()),
        }
    }
    pub(crate) fn text(&self) -> &str {
        match self {
            Got::Mem(l) => &l.text,
            Got::Block(d, i) => d.line(*i).map_or("", |l| l.text),
        }
    }
    pub(crate) fn cells(&self) -> u32 {
        match self {
            Got::Mem(l) => l.cells,
            Got::Block(d, i) => d.line(*i).map_or(0, |l| l.cells),
        }
    }
    pub(crate) fn flags(&self) -> LineFlags {
        match self {
            Got::Mem(l) => l.flags,
            Got::Block(d, i) => d.line(*i).map_or(LineFlags::empty(), |l| l.flags),
        }
    }
    pub(crate) fn mode(&self) -> WidthMode {
        mode_of(self.flags())
    }
    /// Rows the line takes at `width`.
    pub(crate) fn rows(&self, width: u16) -> u32 {
        rows_of_line(self.text(), self.cells(), self.flags(), width)
    }
}

/// What a space read can say besides a line.
pub(crate) enum SpaceError {
    Read(ReadError),
    /// The decode budget is spent.
    DecodePending,
}

impl From<ReadError> for SpaceError {
    fn from(e: ReadError) -> SpaceError {
        SpaceError::Read(e)
    }
}

/// The sealed blocks `first..sealed_end` and the in-memory lines after them.
pub(crate) struct LineSpace<'a> {
    pub(crate) list: &'a BlockList,
    pub(crate) first: u64,
    pub(crate) sealed_end: u64,
    /// Id of `mem[0]`, at or after `sealed_end`; lines in between are not held. Row positions are
    /// exact only when `mem_first == sealed_end`.
    pub(crate) mem_first: u64,
    pub(crate) mem: &'a [LineText],
    pub(crate) codec: &'a dyn BlockCodec,
    pub(crate) index: &'a Mutex<Option<Arc<RowIndex>>>,
}

impl<'a> LineSpace<'a> {
    /// One past the last readable line.
    pub(crate) fn end(&self) -> u64 {
        self.mem_first
            .saturating_add(u64::try_from(self.mem.len()).unwrap_or(u64::MAX))
    }

    fn corrupt(e: &Entry) -> ReadError {
        ReadError::Corrupt {
            first_line: id_of(e.start),
            end_line: id_of(e.end()),
        }
    }

    /// Line `id`; `Ok(None)` outside `first..end`. Decodes through `cache` against `left`.
    pub(crate) fn line(
        &self,
        id: u64,
        cache: &mut BlockCache,
        left: &mut usize,
    ) -> Result<Option<Got<'a>>, SpaceError> {
        if id < self.first || id >= self.end() {
            return Ok(None);
        }
        if id >= self.sealed_end {
            let i = usize::try_from(id.saturating_sub(self.mem_first)).unwrap_or(usize::MAX);
            return Ok(if id < self.mem_first {
                None
            } else {
                self.mem.get(i).map(Got::Mem)
            });
        }
        let Some(entry) = self.list.find(id).and_then(|i| self.list.get(i)) else {
            return Ok(None);
        };
        let local = usize::try_from(id.saturating_sub(entry.start)).unwrap_or(usize::MAX);
        match cache.get_limited(&entry.block, self.codec, left) {
            Ok(Some(d)) if d.line(local).is_some() => Ok(Some(Got::Block(d, local))),
            Ok(Some(_)) | Err(_) => Err(SpaceError::Read(Self::corrupt(entry))),
            Ok(None) => Err(SpaceError::DecodePending),
        }
    }

    /// `line` with an unlimited decode budget.
    pub(crate) fn line_free(
        &self,
        id: u64,
        cache: &mut BlockCache,
    ) -> Result<Option<Got<'a>>, ReadError> {
        let mut left = usize::MAX;
        match self.line(id, cache, &mut left) {
            Ok(g) => Ok(g),
            Err(SpaceError::Read(e)) => Err(e),
            Err(SpaceError::DecodePending) => Err(ReadError::NotReady),
        }
    }

    /// Cells of line `id` from resident data (no decode); `None` outside the space.
    pub(crate) fn resident_cells(&self, id: u64) -> Option<u32> {
        if id < self.first || id >= self.end() {
            return None;
        }
        if id >= self.sealed_end {
            let i = usize::try_from(id.saturating_sub(self.mem_first)).ok()?;
            return self.mem.get(i).map(|l| l.cells);
        }
        let entry = self.list.find(id).and_then(|i| self.list.get(i))?;
        entry
            .block
            .cells(usize::try_from(id.saturating_sub(entry.start)).ok()?)
    }

    /// The `CONTINUES` flag of line `id`, from resident data for sealed lines.
    pub(crate) fn continues(&self, id: u64) -> Result<bool, ReadError> {
        if id < self.first || id >= self.end() {
            return Ok(false);
        }
        if id >= self.sealed_end {
            let i = usize::try_from(id.saturating_sub(self.mem_first)).unwrap_or(usize::MAX);
            return Ok(id >= self.mem_first
                && self
                    .mem
                    .get(i)
                    .is_some_and(|l| l.flags.has(LineFlags::CONTINUES)));
        }
        let Some(entry) = self.list.find(id).and_then(|i| self.list.get(i)) else {
            return Ok(false);
        };
        let local = usize::try_from(id.saturating_sub(entry.start)).unwrap_or(usize::MAX);
        Ok(entry
            .block
            .flags(local)
            .is_some_and(|f| f.has(LineFlags::CONTINUES)))
    }

    /// The row index at `width`, scanning inline for at most [`INLINE_SCAN_BYTES`] when `scan`;
    /// `NotReady` while a block is not exact.
    pub(crate) fn index(
        &self,
        width: u16,
        cache: &mut BlockCache,
        scan: bool,
    ) -> Result<Arc<RowIndex>, ReadError> {
        let width = width.max(1);
        let mut slot = lock(self.index);
        if let Some(ix) = slot.as_ref() {
            if ix.width == width && ix.ends.len() == self.list.len() {
                return Ok(Arc::clone(ix));
            }
        }
        let mut ends: Vec<u64> = Vec::new();
        ends.try_reserve_exact(self.list.len())
            .map_err(|_| ReadError::NotReady)?;
        let (mut total, mut inline) = (0_u64, if scan { INLINE_SCAN_BYTES } else { 0 });
        for e in self.list.iter() {
            let mut state = state_of(&e.block, width);
            if !matches!(state, Some(WidthState::Exact { .. })) && inline > 0 {
                let s = scan_block(&e.block, self.codec, cache, width, inline);
                inline = inline.saturating_sub(s.scanned);
                state = Some(s.state);
            }
            let Some(WidthState::Exact { rows }) = state else {
                return Err(ReadError::NotReady);
            };
            total = total.saturating_add(u64::from(rows));
            ends.push(total);
        }
        let mut base = 0_u64;
        if let Some(e) = self.list.first() {
            let hidden = usize::try_from(self.first.saturating_sub(e.start)).unwrap_or(0);
            if hidden > 0 {
                let d = cache
                    .get(&e.block, self.codec)
                    .map_err(|_| Self::corrupt(e))?;
                for i in 0..hidden {
                    base = base
                        .saturating_add(u64::from(d.line(i).map_or(1, |l| view_rows(&l, width))));
                }
            }
        }
        let ix = Arc::new(RowIndex { width, ends, base });
        *slot = Some(Arc::clone(&ix));
        Ok(ix)
    }

    /// Rows of the sealed part.
    fn sealed_rows(ix: &RowIndex) -> u64 {
        ix.ends.last().copied().unwrap_or(0).saturating_sub(ix.base)
    }

    /// Rows of the lines of `entry` before local line `k`, at `width`.
    fn rows_before(
        &self,
        entry: &Entry,
        k: usize,
        width: u16,
        cache: &mut BlockCache,
    ) -> Result<u64, ReadError> {
        let w = u32::from(width.max(1));
        let (mut rows, mut dec) = (0_u64, None);
        for i in 0..k {
            if entry.block.cells(i).unwrap_or(0) <= w {
                rows = rows.saturating_add(1);
                continue;
            }
            if dec.is_none() {
                dec = Some(
                    cache
                        .get(&entry.block, self.codec)
                        .map_err(|_| Self::corrupt(entry))?,
                );
            }
            let Some(d) = &dec else { break };
            let n = d.line(i).map_or(1, |l| view_rows(&l, width));
            rows = rows.saturating_add(u64::from(n));
        }
        Ok(rows)
    }

    /// Row (relative to `first`) of the first row of line `id`; the line must be in range.
    pub(crate) fn first_row_of(
        &self,
        id: u64,
        ix: &RowIndex,
        width: u16,
        cache: &mut BlockCache,
    ) -> Result<u64, ReadError> {
        if id < self.sealed_end {
            let Some(b) = self.list.find(id) else {
                return Ok(0);
            };
            let Some(entry) = self.list.get(b) else {
                return Ok(0);
            };
            let before = if b == 0 {
                0
            } else {
                ix.ends.get(b.saturating_sub(1)).copied().unwrap_or(0)
            };
            let k = usize::try_from(id.saturating_sub(entry.start)).unwrap_or(0);
            let inside = self.rows_before(entry, k, width, cache)?;
            return Ok(before.saturating_add(inside).saturating_sub(ix.base));
        }
        let mut row = Self::sealed_rows(ix);
        let upto = usize::try_from(id.saturating_sub(self.mem_first)).unwrap_or(usize::MAX);
        for l in self.mem.iter().take(upto) {
            row = row.saturating_add(u64::from(Got::Mem(l).rows(width)));
        }
        Ok(row)
    }

    /// Rows of the lines in `lines` at `width`.
    pub(crate) fn rows_of_lines(
        &self,
        width: u16,
        lines: Range<crate::storage::ids::LineId>,
        cache: &mut BlockCache,
    ) -> Result<RowSpan, ReadError> {
        let (from, to) = (lines.start.get(), lines.end.get().min(self.end()));
        if from < self.first || from >= self.end() || to <= from {
            return Ok(RowSpan::PRUNED);
        }
        let ix = self.index(width, cache, true)?;
        let first_row = self.first_row_of(from, &ix, width, cache)?;
        let mut rows = 0_u64;
        for id in from..to {
            let Some(g) = self.line_free(id, cache)? else {
                break;
            };
            rows = rows.saturating_add(u64::from(g.rows(width)));
        }
        Ok(RowSpan {
            first_row,
            rows: u32::try_from(rows).unwrap_or(u32::MAX),
        })
    }

    /// Rows in the whole space; inexact (a lower estimate) while a block is not scanned.
    pub(crate) fn total_rows(
        &self,
        width: u16,
        cache: &mut BlockCache,
    ) -> Result<RowCount, ReadError> {
        let mem: u64 = self
            .mem
            .iter()
            .map(|l| u64::from(Got::Mem(l).rows(width)))
            .sum();
        if let Ok(ix) = self.index(width, cache, false) {
            return Ok(RowCount {
                rows: Self::sealed_rows(&ix).saturating_add(mem),
                exact: true,
            });
        }
        let mut rows = mem;
        for e in self.list.iter() {
            rows = rows.saturating_add(match state_of(&e.block, width.max(1)) {
                Some(WidthState::Exact { rows }) => u64::from(rows),
                Some(WidthState::Partial { rows_so_far, .. }) => u64::from(rows_so_far),
                None => u64::try_from(e.block.line_count()).unwrap_or(0),
            });
        }
        Ok(RowCount { rows, exact: false })
    }
}

/// Rows of a decoded line at `width`.
fn view_rows(l: &crate::storage::block::LineView<'_>, width: u16) -> u32 {
    rows_of_line(l.text, l.cells, l.flags, width)
}

/// Where cell `off` of a line lands at `width`: row, column and whether it was clipped.
pub(crate) fn cell_place(g: &Got<'_>, width: u16, off: u32) -> (u32, u16, bool) {
    let w = u32::from(width.max(1));
    let cells = g.cells();
    if cells <= w {
        if off == cells && cells == w {
            // the end of a full row stays on it, one column past the last cell
            return (0, width.max(1), false);
        }
        let (r, c) = crate::storage::wrap::row_col_of(off, width);
        return (r, c, false);
    }
    let mut last = None;
    for seg in Wrapped::new(g.text(), g.mode(), width) {
        if off < seg.cell.saturating_add(u32::from(seg.cells)) {
            return (seg.at.row, seg.at.col, seg.at.clipped);
        }
        last = Some(seg);
    }
    // past the text: continue in narrow cells from the end of the last cluster
    let (mut row, mut col) = last.map_or((0, 0), |s| {
        (
            s.at.row,
            u32::from(s.at.col).saturating_add(u32::from(s.cells)),
        )
    });
    let extra = off.saturating_sub(cells);
    if extra == 0 {
        return (row, u16::try_from(col).unwrap_or(0), false);
    }
    if col >= w {
        row = row.saturating_add(1);
        col = 0;
    }
    let total = col.saturating_add(extra);
    row = row.saturating_add(total.checked_div(w).unwrap_or(0));
    col = total.checked_rem(w).unwrap_or(0);
    (row, u16::try_from(col).unwrap_or(0), false)
}

/// The first cell of every row of one wrapped line, built lazily and only as far as the
/// farthest cell asked about, so any number of `row_before` lookups on that line cost one walk
/// to the furthest of them plus a binary search each.
pub(crate) struct LineMap {
    line: LineText,
    /// First cell of each row walked so far.
    starts: Vec<u32>,
    /// Cells walked: every cluster that starts before this has been seen.
    covered: u32,
    cursor: crate::storage::wrap::WrapCursor,
    last_row: Option<u32>,
    /// Row and column after the last cluster; valid once `done`.
    end: (u32, u32),
    done: bool,
    width: u16,
}

impl LineMap {
    pub(crate) fn new(line: LineText, width: u16) -> LineMap {
        LineMap {
            line,
            starts: Vec::new(),
            covered: 0,
            cursor: crate::storage::wrap::WrapCursor::default(),
            last_row: None,
            end: (0, 0),
            done: false,
            width: width.max(1),
        }
    }

    /// Walks on until the cluster holding `off` is seen (or the line ends); `false` when the
    /// table cannot grow.
    fn extend_to(&mut self, off: u32) -> bool {
        if self.done || self.covered > off {
            return true;
        }
        let mode = mode_of(self.line.flags);
        let mut walk = Wrapped::resume(&self.line.text, mode, self.width, self.cursor);
        loop {
            let Some(seg) = walk.next() else {
                self.done = true;
                break;
            };
            if self.last_row != Some(seg.at.row) {
                if self.starts.try_reserve(1).is_err() {
                    return false;
                }
                self.starts.push(seg.cell);
                self.last_row = Some(seg.at.row);
            }
            self.end = (
                seg.at.row,
                u32::from(seg.at.col).saturating_add(u32::from(seg.cells)),
            );
            self.covered = seg.cell.saturating_add(u32::from(seg.cells));
            self.cursor = walk.cursor();
            if self.covered > off {
                break;
            }
        }
        true
    }

    /// Same answer as [`row_before`] on this line; `None` when the table cannot grow.
    pub(crate) fn row_before(&mut self, off: u32) -> Option<u32> {
        if !self.extend_to(off) {
            return None;
        }
        if off < self.line.cells {
            let at = self.starts.partition_point(|&c| c <= off);
            return Some(u32::try_from(at.saturating_sub(1)).unwrap_or(u32::MAX));
        }
        if !self.extend_to(u32::MAX) {
            return None;
        }
        let (mut row, mut col) = self.end;
        let w = u32::from(self.width);
        let extra = off.saturating_sub(self.line.cells);
        if extra == 0 {
            return Some(row);
        }
        if col >= w {
            row = row.saturating_add(1);
            col = 0;
        }
        Some(row.saturating_add(col.saturating_add(extra).checked_div(w).unwrap_or(0)))
    }
}

impl From<&crate::storage::freeze::FrozenLine> for LineText {
    fn from(l: &crate::storage::freeze::FrozenLine) -> LineText {
        LineText {
            text: l.text.clone(),
            cells: l.cells,
            flags: l.flags,
        }
    }
}

/// Rows `line` takes at `width`.
pub(crate) fn line_rows(line: &LineText, width: u16) -> u32 {
    Got::Mem(line).rows(width)
}

/// Rows of `line` above the row holding cell `off`, at `width`.
pub(crate) fn row_before(line: &LineText, width: u16, off: u32) -> u32 {
    cell_place(&Got::Mem(line), width, off).0
}
