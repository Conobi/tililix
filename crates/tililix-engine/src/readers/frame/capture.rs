//! `Frame::begin`, the part of a capture that runs under the terminal lock, and the end of the
//! two-phase protocol.

use super::plan::{plan_rows, NO_UID};
use super::{
    CaptureError, CaptureReport, CursorCell, CursorView, Frame, FrameInputs, FrameRow, Pending,
    RowKind, RowPlan, SideState, State, ViewRequest,
};
use crate::storage::{Cell, Gen, LiveRow, RowFlags, RowUid, Screen, Tables};
use crate::sync::Arc;

/// Refuses a window before anything is allocated or touched.
pub(super) fn check_window(
    rows: usize,
    cols: usize,
    window_rows: u16,
    cap: usize,
) -> Result<(), CaptureError> {
    if rows == 0 || cols == 0 || window_rows == 0 {
        return Err(CaptureError::ZeroWindow);
    }
    match rows.checked_mul(cols) {
        Some(cells) if cells <= cap => Ok(()),
        _ => Err(CaptureError::TooLarge {
            rows: u16::try_from(rows).unwrap_or(u16::MAX),
            cols: u16::try_from(cols).unwrap_or(u16::MAX),
        }),
    }
}

/// Room for `total` items in all, or `NoMemory`; a refusal leaves the vector as it was.
pub(super) fn reserve<T>(vec: &mut Vec<T>, total: usize) -> Result<(), CaptureError> {
    vec.try_reserve_exact(total.saturating_sub(vec.len()))
        .map_err(|_| CaptureError::NoMemory)
}

fn cursor_cell(cursor: &CursorView, rows: usize, cols: usize) -> Option<CursorCell> {
    let (row, col) = (usize::from(cursor.row), usize::from(cursor.col));
    (row < rows && col < cols).then_some(CursorCell {
        row,
        col,
        shape: cursor.shape,
        visible: cursor.visible,
        blinking: cursor.blinking,
        pending_wrap: cursor.pending_wrap,
    })
}

impl FrameRow {
    /// Becomes a copy of `live` (blank if there is none) and returns the cells copied.
    fn fill_live(&mut self, live: Option<LiveRow<'_>>, cols: usize) -> usize {
        self.cells.clear();
        let Some(live) = live else {
            self.cells.resize(cols, Cell::EMPTY);
            self.uid = None;
            self.flags = RowFlags::EMPTY;
            self.kind = RowKind::Blank;
            return 0;
        };
        let source = live.cells.get(..cols).unwrap_or(live.cells);
        self.cells.extend_from_slice(source);
        self.cells.resize(cols, Cell::EMPTY);
        self.uid = Some(live.uid);
        self.flags = live.flags;
        self.kind = RowKind::Live;
        source.len()
    }
}

impl Frame {
    /// Under the terminal lock. Copies the rows that changed since this frame's last capture,
    /// relocates the rows a scroll moved, refreshes keys, side state and the table snapshot.
    /// Bounded: a memcpy of the changed rows and O(rows) bookkeeping; nothing allocates once the
    /// frame has captured a window of this size. Every refusal comes before the frame is touched.
    pub fn begin(
        &mut self,
        inputs: FrameInputs<'_>,
        req: ViewRequest,
    ) -> Result<Pending<'_>, CaptureError> {
        let screen = &mut *inputs.screen;
        let tables = &mut *inputs.tables;
        let side = inputs.side;
        let size = screen.size();
        let (rows, cols) = (usize::from(size.rows), usize::from(size.cols));
        check_window(rows, cols, req.window_rows, self.cap)?;
        let new_seen = screen.begin_capture();
        let full = self.needs_full(screen, rows, cols, new_seen);
        if full {
            self.prepare_full(rows, cols)?;
        }
        // Only `complete` clears this, so a dropped, forgotten or unwound `Pending` leaves the
        // frame incomplete and the next capture full.
        self.state = State::Incomplete;
        let mut report = CaptureReport {
            full,
            ..CaptureReport::default()
        };
        self.gather(screen, rows);
        self.permute(screen, full, cols, &mut report);
        let stamp = self.generation.saturating_add(1);
        let mut changed = self.stamp_rows(stamp, &mut report);
        changed |= self.take_side(&side, rows, cols);
        self.take_tables(tables, &mut report);
        if changed {
            self.generation = stamp;
        }
        report.changed = changed;
        self.seen = new_seen;
        self.screen_key = screen.key();
        self.layout_gen = screen.layout_gen();
        self.live_epoch = screen.live_epoch();
        self.cols = cols;
        self.report = report;
        self.capture_graphics(&inputs);
        Ok(Pending { frame: self })
    }

    /// Seam for the Kitty draw list: a no-op until graphics placements are resolved
    /// here, under the same lock hold as the rows. `begin` calls it once, last.
    fn capture_graphics(&mut self, _inputs: &FrameInputs<'_>) {}

    /// Whether this capture must rebuild every row: nothing valid is held, the window changed,
    /// the rows come from another screen or layout (both screens count uids from 1), or the clock
    /// did not advance past this frame's last capture (the frame is being fed a younger engine).
    fn needs_full(&self, screen: &Screen, rows: usize, cols: usize, new_seen: Gen) -> bool {
        self.state != State::Valid
            || self.rows.len() != rows
            || self.cols != cols
            || screen.key() != self.screen_key
            || screen.layout_gen() != self.layout_gen
            || new_seen.0 <= self.seen.0
    }

    /// Reserves everything a full capture of `rows` x `cols` needs, before any state changes, and
    /// leaves every row object in the shell pool.
    fn prepare_full(&mut self, rows: usize, cols: usize) -> Result<(), CaptureError> {
        reserve(&mut self.scratch, rows)?;
        reserve(&mut self.plan, rows)?;
        reserve(&mut self.held, rows)?;
        reserve(&mut self.live, rows)?;
        reserve(&mut self.used, rows)?;
        reserve(&mut self.keys, rows)?;
        reserve(&mut self.ids, rows)?;
        reserve(&mut self.rows, rows)?;
        if self.cols == cols && self.rows.len() == rows {
            reserve(&mut self.pool, rows)?;
            self.pool.clear();
            self.pool.append(&mut self.rows);
        } else {
            let mut fresh: Vec<FrameRow> = Vec::new();
            fresh
                .try_reserve_exact(rows)
                .map_err(|_| CaptureError::NoMemory)?;
            for _ in 0..rows {
                let mut shell = FrameRow::EMPTY;
                shell
                    .cells
                    .try_reserve_exact(cols)
                    .map_err(|_| CaptureError::NoMemory)?;
                fresh.push(shell);
            }
            self.rows.clear();
            self.pool = fresh;
        }
        Ok(())
    }

    /// The engine's rows as `(uid, changed_at)`, their keys, and the uids the frame holds.
    fn gather(&mut self, screen: &Screen, rows: usize) {
        self.live.clear();
        for r in 0..rows {
            let live = u16::try_from(r)
                .ok()
                .and_then(|r| screen.grid().live_row(r));
            self.live
                .push(live.map_or((NO_UID, u64::MAX), |l| (l.uid.get(), l.changed_at)));
        }
        screen.live_keys(&mut self.keys);
        self.held.clear();
        for row in &self.rows {
            self.held.push(row.uid.map_or(NO_UID, RowUid::get));
        }
    }

    /// Builds the new row order: kept and moved row objects first, then shells filled from the grid.
    fn permute(&mut self, screen: &Screen, full: bool, cols: usize, report: &mut CaptureReport) {
        self.plan.clear();
        if full {
            self.plan.resize(self.live.len(), RowPlan::Copy);
            self.used.clear();
        } else {
            let _comparisons = plan_rows(
                &self.held,
                &self.live,
                self.seen.0,
                &mut self.used,
                &mut self.plan,
            );
        }
        self.scratch.clear();
        for (i, step) in self.plan.iter().enumerate() {
            let source = match *step {
                RowPlan::Keep => Some(i),
                RowPlan::Move { from } => Some(usize::from(from)),
                RowPlan::Copy => None,
            };
            let row = source
                .and_then(|j| self.rows.get_mut(j))
                .map(std::mem::take)
                .unwrap_or_default();
            self.scratch.push(row);
        }
        for (j, row) in self.rows.drain(..).enumerate() {
            if self.used.get(j) != Some(&true) {
                self.pool.push(row);
            }
        }
        std::mem::swap(&mut self.rows, &mut self.scratch);
        for (i, step) in self.plan.iter().enumerate() {
            match *step {
                RowPlan::Keep => report.rows_kept = report.rows_kept.saturating_add(1),
                RowPlan::Move { .. } => report.rows_moved = report.rows_moved.saturating_add(1),
                RowPlan::Copy => {
                    let mut shell = self.pool.pop().unwrap_or_default();
                    let live = u16::try_from(i)
                        .ok()
                        .and_then(|r| screen.grid().live_row(r));
                    let copied = shell.fill_live(live, cols);
                    report.rows_copied = report.rows_copied.saturating_add(1);
                    report.cells_copied = report
                        .cells_copied
                        .saturating_add(u64::try_from(copied).unwrap_or(u64::MAX));
                    if let Some(slot) = self.rows.get_mut(i) {
                        *slot = shell;
                    }
                }
            }
        }
        debug_assert!(self.pool.is_empty(), "every shell is a copy target");
    }

    /// Writes each row's key; stamps every row whose content, key or identity at its index changed.
    fn stamp_rows(&mut self, stamp: u64, report: &mut CaptureReport) -> bool {
        let mut changed = report.full;
        for (i, step) in self.plan.iter().enumerate() {
            let Some(row) = self.rows.get_mut(i) else {
                continue;
            };
            let key = self.keys.get(i).copied();
            let differs = match step {
                RowPlan::Keep => row.key != key,
                RowPlan::Move { .. } | RowPlan::Copy => true,
            };
            row.key = key;
            if differs {
                row.stamp = stamp;
                changed = true;
            }
        }
        self.ids.clear();
        for row in &self.rows {
            self.ids.push(row.id());
        }
        changed
    }

    /// Copies the side state; returns whether anything a reader draws differs from the last
    /// capture. The colours are copied only when their generation moved.
    fn take_side(&mut self, side: &SideState<'_>, rows: usize, cols: usize) -> bool {
        let cursor = cursor_cell(&side.cursor, rows, cols);
        let mut changed =
            cursor != self.cursor_cell || side.modes != self.modes || side.cell_px != self.cell_px;
        self.cursor_cell = cursor;
        self.modes = side.modes;
        self.cell_px = side.cell_px;
        if self.colours_gen != Some(side.colours.colours_gen) {
            self.colours = Arc::new(side.colours.clone());
            self.colours_gen = Some(side.colours.colours_gen);
            changed = true;
        }
        changed
    }

    /// Retakes the table snapshot only when the tables' version moved since this frame took its last one.
    fn take_tables(&mut self, tables: &mut Tables, report: &mut CaptureReport) {
        let current = self.snapshot.as_ref().map(|snapshot| snapshot.version());
        if current != Some(tables.version()) {
            self.snapshot = Some(tables.snapshot());
            report.table_snapshot_taken = true;
        }
        self.table_epoch = tables.epoch();
    }
}

impl Pending<'_> {
    /// Ends the capture after the lock is released; the frame is readable and the next `begin`
    /// may be incremental.
    pub fn complete(self) -> CaptureReport {
        self.frame.state = State::Valid;
        self.frame.report
    }
}
