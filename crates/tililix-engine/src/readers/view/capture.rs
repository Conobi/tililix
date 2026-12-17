//! The viewport half of a capture: `begin_view` plans the window under the lock, `complete_view`
//! fills it from history off the lock.

use super::{FrameRows, ViewKey};
use crate::readers::frame::{CaptureReport, CursorCell, Frame, RowKind, RowPlan};
use crate::storage::{AnchorState, HeldRow, ReadError, RowKey, Screen, ViewTop, UNSEEN};

impl ViewKey {
    /// The key of a capture of `window` rows from `top`, read from `screen`.
    pub(crate) fn of(screen: &Screen, top: ViewTop, window: u16) -> ViewKey {
        let hs = screen.history_state();
        let top = match top {
            ViewTop::Follow => None,
            ViewTop::At(a) => match screen.anchor_pos(a) {
                AnchorState::At(p) | AnchorState::Clamped(p) => Some(p),
                AnchorState::Dropped(_) => None,
            },
        };
        ViewKey {
            top,
            window,
            width: screen.size().cols,
            first_line: hs.first_line.get(),
            sealed_end: hs.sealed_end.get(),
            tail_epoch: hs.tail_epoch,
            clear_epoch: hs.clear_epoch,
            layout_gen: screen.layout_gen(),
            screen: screen.key(),
        }
    }
}

impl Frame {
    /// The lock-held half of a viewport capture: plans the window, or skips planning when no
    /// row of it can differ from the last fill.
    #[inline(never)]
    pub(in crate::readers) fn begin_view(
        &mut self,
        screen: &mut Screen,
        top: ViewTop,
        window: u16,
        full: bool,
        report: &mut CaptureReport,
    ) {
        let key = ViewKey::of(screen, top, window);
        self.view.window = window;
        self.view.top_pos = key.top;
        self.view.rows_match = self.view.rows_key == Some(key);
        self.view.cursor_uid = screen
            .grid()
            .live_row(self.view.cursor.row)
            .map(|row| row.uid);
        if !full && self.view.sealed_only && self.view.key == Some(key) {
            self.view.plan = None;
            report.rows_kept = u32::try_from(self.rows.len()).unwrap_or(u32::MAX);
            return;
        }
        self.view.held.clear();
        let seen = if full { UNSEEN } else { self.seen };
        if !full {
            let rows = self.rows.iter();
            for row in rows {
                if let (RowKind::Live, Some(uid)) = (row.kind, row.uid) {
                    if self.view.held.try_reserve(1).is_ok() {
                        self.view.held.push(HeldRow {
                            uid,
                            stamp: self.seen,
                        });
                    }
                }
            }
        }
        self.view.plan = Some(screen.plan_view(top, window, &self.view.held, seen));
        self.view.key = Some(key);
    }

    /// The part of `complete` that reads history: fills the planned window, installs the rows
    /// and handles a failed read (the window is always whole, see `ViewPlan::fill`).
    #[inline(never)]
    pub(in crate::readers) fn complete_view(&mut self) {
        let Some(plan) = self.view.plan.take() else {
            return;
        };
        let (cols, window) = (self.cols, usize::from(self.view.window));
        let old = std::mem::take(&mut self.rows);
        let locals = std::mem::take(&mut self.view.locals);
        let mut sink = FrameRows::with_locals(old, cols, window, locals);
        let done = plan.fill(&mut self.view.cache, &mut sink);
        let done = match self.view.fault.take() {
            Some(error) => done.and(Err(error)),
            None => done,
        };
        let built = sink.finish(window);
        let counts = built.counts;
        self.rows = built.rows;
        self.plan = built.plan;
        self.view.locals = built.locals;
        self.pool = built.spare;
        self.pool.clear();
        let stamp = self.generation.saturating_add(1);
        let mut changed = self.report.changed || self.report.full;
        for (row, step) in self.rows.iter_mut().zip(self.plan.iter()) {
            if *step != RowPlan::Keep {
                row.stamp = stamp;
                changed = true;
            }
        }
        self.ids.clear();
        if self.ids.try_reserve(self.rows.len()).is_ok() {
            self.ids.extend(self.rows.iter().map(|r| r.id()));
        }
        let cursor = self.place_cursor();
        if cursor != self.cursor_cell {
            self.cursor_cell = cursor;
            changed = true;
        }
        let r = &mut self.report;
        r.rows_copied = counts.copied;
        r.rows_moved = counts.moved;
        r.rows_kept = counts.kept;
        r.cells_copied = counts.cells_copied;
        r.frozen_rows_filled = counts.frozen;
        r.corrupt_rows = counts.corrupt;
        r.frozen_styles_degraded = self.view.locals.degraded_styles();
        r.frozen_clusters_degraded = self.view.locals.degraded_clusters();
        r.frozen_links_degraded = self.view.locals.degraded_links();
        let sealed_end = self.view.key.map_or(0, |k| k.sealed_end);
        self.view.rows_key = if done.is_ok() { self.view.key } else { None };
        self.view.sealed_only = done.is_ok()
            && !self.rows.is_empty()
            && self.rows.iter().all(|row| match row.kind {
                RowKind::Frozen => row.key.is_some_and(|k: RowKey| k.line.get() < sealed_end),
                RowKind::Corrupt => true,
                _ => false,
            });
        match done {
            Ok(()) => {}
            Err(ReadError::Revoked) => {
                self.view.cache.clear();
                self.view.key = None;
                r.needs_retry = true;
            }
            Err(ReadError::NotReady | ReadError::NotSealed { .. }) => {
                self.view.key = None;
                r.needs_retry = true;
            }
            Err(_) => {
                self.view.key = None;
                r.fill_failures = r.fill_failures.saturating_add(1);
            }
        }
        r.changed = changed;
        if changed {
            self.generation = stamp;
        }
    }

    /// The cursor's place in the window: the row that shows its live row, if any.
    fn place_cursor(&self) -> Option<CursorCell> {
        let uid = self.view.cursor_uid?;
        let cur = &self.view.cursor;
        let at = self
            .rows
            .iter()
            .position(|r| r.kind == RowKind::Live && r.uid == Some(uid))?;
        let col = usize::from(cur.col);
        (col < self.cols).then_some(CursorCell {
            row: at,
            col,
            shape: cur.shape,
            visible: cur.visible,
            blinking: cur.blinking,
            pending_wrap: cur.pending_wrap,
        })
    }
}
