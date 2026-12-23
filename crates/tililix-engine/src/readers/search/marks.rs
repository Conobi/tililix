//! Scrollbar-mark matches to frame cells in bounded, resumable steps.
//!
//! A search keeps its matches as byte ranges of lines. To draw highlights the host needs the cells
//! those bytes fall on in the frame it shows now. [`MarkResolver`] does that off the lock: sealed
//! lines are located through a [`HistorySnapshot`], unsealed ones from the frame's own rows.
//! Work per call is bounded by [`ResolveLimits`]; anything too costly degrades to whole-row runs,
//! never to a loop.

use crate::readers::frame::Frame;
use crate::readers::search::cells::{locate_joined_byte, SearchCells, SearchRun};
use crate::storage::{
    BlockCache, ClearEpoch, HistorySnapshot, LineCellRel, LineId, LocateLimits, ReadError,
    SealedRows, Wide,
};

/// Marks examined (not resolved) per step before it yields: a mark outside the frame costs O(1).
const SKIP_LIMIT: usize = 4096;
/// Continuation pieces followed to find the end of a long line.
const PIECE_LIMIT: u64 = 4096;

/// Matches of one line: byte ranges `(start, end)` (end exclusive) of that line's joined text.
#[derive(Clone, Debug)]
pub struct LineMarks {
    /// The line (its first piece when a size limit cut it).
    pub line: LineId,
    /// Match ranges in ascending order.
    pub matches: Vec<(u32, u32)>,
}

/// What one [`MarkResolver::step`] may spend.
#[derive(Clone, Copy, Debug)]
pub struct ResolveLimits {
    /// Marked lines resolved per step.
    pub step_lines: usize,
    /// Scan budget handed to one line's locate.
    pub step_scan_bytes: usize,
    /// Matches over the whole resolve that get exact cells; later ones get whole rows.
    pub cap_matches: usize,
    /// A line spanning more rows than this gets whole rows instead of a locate.
    pub locate_rows: usize,
}

impl ResolveLimits {
    /// The host's defaults.
    pub const DEFAULT: ResolveLimits = ResolveLimits {
        step_lines: 64,
        step_scan_bytes: 256 << 10,
        cap_matches: 256,
        locate_rows: 256,
    };
}

/// What a step ended with.
#[derive(Debug)]
pub enum ResolveStep {
    /// Call again.
    More,
    /// Every mark is resolved.
    Done(SearchCells),
    /// A clear, a prune or a new frame made this resolve obsolete: drop it.
    Stale,
}

/// Resolves marks to cells of one frame generation, a few lines per call.
pub struct MarkResolver {
    generation: u64,
    base: LineId,
    epoch: ClearEpoch,
    seen: u64,
    marks: Vec<LineMarks>,
    selected: Option<(LineId, u32)>,
    limits: ResolveLimits,
    next: usize,
    out: SearchCells,
    exact: usize,
    whole: Vec<bool>,
    /// Resident cells of the line being resolved (all its pieces): its size bound and its charge
    /// against the step's `step_scan_bytes`.
    line_cells: usize,
}

/// How resolving one line ended.
enum Line {
    Done,
    Stale,
}

impl MarkResolver {
    /// A resolver for `marks` (ascending by line) against the frame of `generation`.
    ///
    /// `base` is the frame's viewport base, which must equal the snapshot's first line at every
    /// step; `seen` is `epoch.current()` when the marks were read. `selected` is the line and
    /// start byte of the selected match.
    pub fn new(
        generation: u64,
        base: LineId,
        epoch: ClearEpoch,
        seen: u64,
        marks: Vec<LineMarks>,
        selected: Option<(LineId, u32)>,
        limits: ResolveLimits,
    ) -> MarkResolver {
        MarkResolver {
            generation,
            base,
            epoch,
            seen,
            marks,
            selected,
            limits,
            next: 0,
            out: SearchCells {
                generation,
                matches: Vec::new(),
                selected: Vec::new(),
            },
            exact: 0,
            whole: Vec::new(),
            line_cells: 0,
        }
    }

    fn cleared(&self) -> bool {
        self.epoch.current() != self.seen
    }

    /// Resolves up to `step_lines` marked lines.
    pub fn step(
        &mut self,
        frame: &Frame,
        hs: &HistorySnapshot,
        cache: &mut BlockCache,
    ) -> ResolveStep {
        if self.cleared()
            || hs.is_stale()
            || frame.generation() != self.generation
            || hs.first_line() != self.base
        {
            return ResolveStep::Stale;
        }
        let Some((first, last)) = frame.view_lines() else {
            return self.finish();
        };
        if self.whole.len() != frame.rows() {
            self.whole = vec![false; frame.rows()];
        }
        let (mut lines, mut skipped) = (0_usize, 0_usize);
        let mut budget = self.limits.step_scan_bytes;
        let start = self.next;
        while let Some(mark) = self.marks.get(self.next) {
            // Every mark examined, and every continuation piece walked to find a long line's
            // end, is charged here; each call still handles at least one mark.
            if skipped >= SKIP_LIMIT && self.next > start {
                return ResolveStep::More;
            }
            if mark.line > last {
                self.next = self.next.saturating_add(1);
                skipped = skipped.saturating_add(1);
                continue;
            }
            let (end, walked) = piece_end(hs, mark.line);
            skipped = skipped.saturating_add(1).saturating_add(walked);
            if end < first {
                self.next = self.next.saturating_add(1);
                continue;
            }
            if lines >= self.limits.step_lines.max(1) {
                return ResolveStep::More;
            }
            if self.cleared() {
                return ResolveStep::Stale;
            }
            // The step's work budget is in cells: a line is charged what it holds, read from
            // resident data before anything is decoded. The first line of a step always goes.
            let cost = match line_cells(hs, mark.line, end) {
                Ok(c) => c,
                Err(ReadError::Revoked) => return ResolveStep::Stale,
                Err(_) => 0,
            };
            if lines > 0 && cost > budget {
                return ResolveStep::More;
            }
            budget = budget.saturating_sub(cost);
            self.line_cells = cost;
            lines = lines.saturating_add(1);
            let line = mark.line;
            let matches = self
                .marks
                .get_mut(self.next)
                .map(|m| std::mem::take(&mut m.matches))
                .unwrap_or_default();
            let mark = LineMarks { line, matches };
            self.next = self.next.saturating_add(1);
            if matches!(self.resolve_line(frame, hs, cache, &mark, end), Line::Stale) {
                return ResolveStep::Stale;
            }
        }
        self.finish()
    }

    fn finish(&mut self) -> ResolveStep {
        if self.cleared() {
            return ResolveStep::Stale;
        }
        let out = std::mem::replace(
            &mut self.out,
            SearchCells {
                generation: self.generation,
                matches: Vec::new(),
                selected: Vec::new(),
            },
        );
        ResolveStep::Done(out)
    }

    /// Frame rows whose key names a piece of the line `line..=end`.
    fn rows_of(frame: &Frame, line: LineId, end: LineId) -> Vec<usize> {
        let mut rows = Vec::new();
        for r in 0..frame.rows() {
            if frame
                .row(r)
                .key()
                .is_some_and(|k| k.line >= line && k.line <= end)
                && rows.try_reserve(1).is_ok()
            {
                rows.push(r);
            }
        }
        rows
    }

    fn resolve_line(
        &mut self,
        frame: &Frame,
        hs: &HistorySnapshot,
        cache: &mut BlockCache,
        mark: &LineMarks,
        end: LineId,
    ) -> Line {
        let rows = Self::rows_of(frame, mark.line, end);
        if rows.is_empty() || mark.matches.is_empty() {
            return Line::Done;
        }
        // Only the matches that get exact cells are copied (sorted and deduplicated: the caller's
        // order is not trusted); the rest of a huge list is never touched.
        let room = self.limits.cap_matches.saturating_sub(self.exact);
        let take = mark.matches.len().min(room);
        let mut exact: Vec<(u32, u32)> = Vec::new();
        if exact.try_reserve(take).is_err() {
            return Line::Done;
        }
        exact.extend_from_slice(mark.matches.get(..take).unwrap_or_default());
        exact.sort_unstable();
        exact.dedup();
        if mark.matches.len() > take {
            self.whole_rows(frame, &rows);
        }
        if exact.is_empty() {
            return Line::Done;
        }
        self.exact = self.exact.saturating_add(exact.len());
        let width = u16::try_from(frame.cols()).unwrap_or(u16::MAX).max(1);
        let located = if mark.line < hs.sealed_end() {
            self.sealed_runs(frame, hs, cache, (mark, end), &rows, &exact, width)
        } else {
            Ok(None)
        };
        match located {
            Ok(Some(())) => Line::Done,
            Ok(None) => {
                if mark.line < hs.sealed_end() {
                    self.whole_rows(frame, &rows);
                } else {
                    self.tail_runs(frame, &rows, mark, &exact);
                }
                Line::Done
            }
            Err(ReadError::Revoked) => Line::Stale,
            Err(ReadError::Corrupt { .. }) => Line::Done,
            Err(_) => {
                self.whole_rows(frame, &rows);
                Line::Done
            }
        }
    }

    /// Exact runs of a sealed line; `Ok(None)` means "not sealed after all: use the frame rows".
    #[allow(clippy::too_many_arguments)]
    fn sealed_runs(
        &mut self,
        frame: &Frame,
        hs: &HistorySnapshot,
        cache: &mut BlockCache,
        (mark, end): (&LineMarks, LineId),
        rows: &[usize],
        exact: &[(u32, u32)],
        width: u16,
    ) -> Result<Option<()>, ReadError> {
        // Bound the work before doing it: the rows a line spans are at least its cells over the
        // width, and counting them would decode every piece (and scan an unbroken line whole).
        let floor = self
            .line_cells
            .checked_div(usize::from(width))
            .unwrap_or(usize::MAX);
        if floor > self.limits.locate_rows {
            return Err(ReadError::NotReady);
        }
        // Rows of the line's pieces, from the lines themselves: no count of the rest of the
        // history is needed, so a mark is placed whatever the width scan has reached.
        let mut line_rows = 0_usize;
        for raw in mark.line.get()..=end.get() {
            let rows = hs.line_rows(width, crate::storage::freeze::id_of(raw), cache)?;
            line_rows = line_rows.saturating_add(usize::try_from(rows).unwrap_or(usize::MAX));
            if line_rows > self.limits.locate_rows {
                return Err(ReadError::NotReady);
            }
        }
        let first_row = Self::first_row_in_line(frame, hs, cache, mark.line, rows, width)?;
        let mut offs: Vec<usize> = Vec::new();
        offs.try_reserve(exact.len().saturating_mul(2))
            .map_err(|_| ReadError::BudgetTooLarge)?;
        for &(s, e) in exact {
            offs.push(usize::try_from(s).unwrap_or(usize::MAX));
            offs.push(usize::try_from(e).unwrap_or(usize::MAX));
        }
        offs.sort_unstable();
        offs.dedup();
        let mut cells = Vec::new();
        let lim = LocateLimits {
            max_scan_bytes: self.limits.step_scan_bytes,
        };
        let r = match hs.locate_in_line(width, mark.line, &offs, &lim, cache, &mut cells) {
            Ok(r) => r,
            Err(ReadError::NotSealed { .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        if !r.complete {
            return Err(ReadError::NotReady);
        }
        let cell_of = |byte: u32| -> Option<(u64, usize)> {
            let i = offs.binary_search(&usize::try_from(byte).ok()?).ok()?;
            match cells.get(i)? {
                LineCellRel::At {
                    row_in_line, col, ..
                } => Some((u64::from(*row_in_line), usize::from(*col))),
                LineCellRel::Pruned => None,
            }
        };
        for &(s, e) in exact {
            let (Some((r0, c0)), Some((r1, c1))) = (cell_of(s), cell_of(e)) else {
                continue;
            };
            let shown = u64::try_from(rows.len()).unwrap_or(u64::MAX);
            let from = r0.max(first_row);
            let upto = r1.min(first_row.saturating_add(shown).saturating_sub(1));
            let mut row = from;
            while row <= upto {
                let at = usize::try_from(row.saturating_sub(first_row)).unwrap_or(usize::MAX);
                let Some(&fr) = rows.get(at) else { break };
                let cols = frame.row(fr).cells().len();
                let first_col = if row == r0 { c0 } else { 0 };
                let last_col = if row == r1 {
                    match c1.checked_sub(1) {
                        Some(c) => c,
                        None => {
                            row = row.saturating_add(1);
                            continue;
                        }
                    }
                } else {
                    cols.saturating_sub(1)
                };
                if first_col <= last_col {
                    self.push(
                        frame,
                        mark,
                        s,
                        fr,
                        first_col,
                        last_col.min(cols.saturating_sub(1)),
                    );
                }
                row = row.saturating_add(1);
            }
        }
        Ok(Some(()))
    }

    /// The row, counted from the first row of the line `line`, that the first of its frame rows
    /// `rows` shows.
    fn first_row_in_line(
        frame: &Frame,
        hs: &HistorySnapshot,
        cache: &mut BlockCache,
        line: LineId,
        rows: &[usize],
        width: u16,
    ) -> Result<u64, ReadError> {
        let key = rows
            .first()
            .and_then(|&r| frame.row(r).key())
            .ok_or(ReadError::NotReady)?;
        let mut before = 0_u64;
        for raw in line.get()..key.line.get() {
            let id = crate::storage::freeze::id_of(raw);
            before = before.saturating_add(u64::from(hs.line_rows(width, id, cache)?));
        }
        if key.start > 0 {
            let l = hs
                .line_cached(key.line, cache)?
                .ok_or(ReadError::NotReady)?;
            let text = crate::storage::line_api::LineText::from(&l);
            let inside = crate::storage::line_api::row_before(&text, width, key.start);
            before = before.saturating_add(u64::from(inside));
        }
        Ok(before)
    }

    /// Exact runs of an unsealed line from the frame's own rows; whole rows when the line starts
    /// above the frame (its first row's cells are then not the line's start).
    fn tail_runs(&mut self, frame: &Frame, rows: &[usize], mark: &LineMarks, exact: &[(u32, u32)]) {
        let starts_here = rows
            .first()
            .is_some_and(|&r| frame.row(r).key().is_some_and(|k| k.start == 0));
        if !starts_here {
            self.whole_rows(frame, rows);
            return;
        }
        let pairs: Vec<(&[crate::storage::Cell], bool)> = rows
            .iter()
            .map(|&r| (frame.row(r).cells(), frame.row(r).wraps()))
            .collect();
        let cluster_len = |i: usize, cell: &crate::storage::Cell| {
            let r = rows.get(i).copied().unwrap_or(0);
            u32::try_from(frame.cluster(r, cell).len()).unwrap_or(u32::MAX)
        };
        for &(s, e) in exact {
            if e <= s {
                continue;
            }
            let at = |b: u32| locate_joined_byte(&pairs, u64::from(b), &cluster_len);
            let (Some((i0, c0)), Some((i1, mut c1))) = (at(s), at(e.saturating_sub(1))) else {
                continue;
            };
            if let Some((cells, _)) = pairs.get(i1) {
                if cells
                    .get(c1.saturating_add(1))
                    .is_some_and(|c| c.wide() == Wide::SpacerTail)
                {
                    c1 = c1.saturating_add(1);
                }
            }
            for i in i0..=i1 {
                let (Some(&fr), Some((cells, _))) = (rows.get(i), pairs.get(i)) else {
                    continue;
                };
                let a = if i == i0 { c0 } else { 0 };
                let b = if i == i1 {
                    c1
                } else {
                    cells.len().saturating_sub(1)
                };
                self.push(frame, mark, s, fr, a, b);
            }
        }
    }

    /// A whole-row run for each of `rows` not already marked whole. A row holding any concealed
    /// cell (SGR 8) gets none: without locating the match, a run there could mark where hidden
    /// text matched, so the highlight is dropped instead.
    fn whole_rows(&mut self, frame: &Frame, rows: &[usize]) {
        for &r in rows {
            if self.whole.get(r).copied() != Some(false) {
                continue;
            }
            let last = frame.row(r).cells().len().saturating_sub(1);
            if (0..=last).any(|c| frame.concealed(r, c)) {
                continue;
            }
            if self.push_visible(frame, r, 0, last, false) {
                if let Some(w) = self.whole.get_mut(r) {
                    *w = true;
                }
            }
        }
    }

    /// Adds a match's run to the matches, and to the selected match's when `start` is its start.
    fn push(
        &mut self,
        frame: &Frame,
        mark: &LineMarks,
        start: u32,
        row: usize,
        first: usize,
        last: usize,
    ) {
        let selected = self.selected == Some((mark.line, start));
        self.push_visible(frame, row, first, last, selected);
    }

    /// Emits the runs of `first..=last` on `row` split around concealed cells (SGR 8, as
    /// `Frame::visible_search` does); true when any run was emitted.
    fn push_visible(
        &mut self,
        frame: &Frame,
        row: usize,
        first: usize,
        last: usize,
        selected: bool,
    ) -> bool {
        if row >= frame.rows() {
            return false;
        }
        let (mut start, mut any) = (None, false);
        for col in first..=last {
            if frame.concealed(row, col) {
                if let Some(f) = start.take() {
                    self.emit(row, f, col.saturating_sub(1), selected);
                    any = true;
                }
            } else if start.is_none() {
                start = Some(col);
            }
        }
        if let Some(f) = start {
            self.emit(row, f, last, selected);
            any = true;
        }
        any
    }

    fn emit(&mut self, row: usize, first: usize, last: usize, selected: bool) {
        let run = SearchRun { row, first, last };
        push_run(&mut self.out.matches, run);
        if selected {
            push_run(&mut self.out.selected, run);
        }
    }
}

fn push_run(v: &mut Vec<SearchRun>, run: SearchRun) {
    if v.try_reserve(1).is_ok() {
        v.push(run);
    }
}

/// Resident cells of the line `line..=end` (a long line's pieces), without decoding anything.
fn line_cells(hs: &HistorySnapshot, line: LineId, end: LineId) -> Result<usize, ReadError> {
    let (mut total, mut at) = (0_usize, line);
    while at <= end {
        let cells = hs.line_cells(at)?.unwrap_or(0);
        total = total.saturating_add(usize::try_from(cells).unwrap_or(usize::MAX));
        at = at.saturating_add(1);
    }
    Ok(total)
}

/// The last stored piece of the line starting at `line` (itself when it does not continue), and
/// how many pieces were walked to find it.
fn piece_end(hs: &HistorySnapshot, line: LineId) -> (LineId, usize) {
    let (mut end, mut walked) = (line, 0_usize);
    for _ in 0..PIECE_LIMIT {
        if end >= hs.sealed_end() || !hs.continues(end).unwrap_or(false) {
            break;
        }
        end = end.saturating_add(1);
        walked = walked.saturating_add(1);
    }
    (end, walked)
}
