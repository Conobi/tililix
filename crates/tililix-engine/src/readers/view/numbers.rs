//! The scrollbar numbers: where the window sits in the whole history, and whether that is exact.

use super::tail::{TailCount, TAIL_STEP_LINES};
use crate::readers::frame::Frame;
use crate::storage::{
    HistorySnapshot, LineId, Pos, ReadError, Screen, SealedRows, ViewTop, ROWS_ABOVE_CAP,
};

/// What the scrollbar shows. `base` is the first kept line the numbers count from: a number is
/// meaningful only against the same `base`.
///
/// While `exact` is false `total` and `offset` come from estimates that counting corrects later;
/// the text a frame shows never depends on them. Equal `top`, `width` and `base` mean the same
/// text, whatever `total` and `offset` say.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Viewport {
    /// Rows of the whole history and the grid; a lower bound while `exact` is false.
    pub total: u64,
    /// Rows above the window's first row.
    pub offset: u64,
    /// Rows in the window.
    pub len: u64,
    /// `total` and `offset` are exact at this width.
    pub exact: bool,
    /// The oldest kept line when the numbers were computed.
    pub base: LineId,
    /// The width the rows were counted at.
    pub width: u16,
    /// The anchor's resolved place; `None` when the view follows the live rows.
    pub top: Option<Pos>,
}

impl Viewport {
    /// Both views show the same text: an anchored view with equal `top`, `width` and `base`, or
    /// identical numbers (a live view's text moves with them). A correction of the estimates
    /// (`total`, `offset`, `exact`) alone never changes the text of an anchored view.
    pub fn shows_same_text(&self, other: &Viewport) -> bool {
        match (self.top, other.top) {
            (Some(a), Some(b)) => a == b && self.width == other.width && self.base == other.base,
            (None, None) => self == other,
            _ => false,
        }
    }

    /// What a frame that never captured reports.
    pub const EMPTY: Viewport = Viewport {
        total: 0,
        offset: 0,
        len: 0,
        exact: true,
        base: LineId::ORIGIN,
        width: 0,
        top: None,
    };
}

/// Everything the numbers depend on; equal keys give equal numbers once the width scan is done.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct NumbersKey {
    first_line: u64,
    frozen_end: u64,
    sealed_end: u64,
    tail_epoch: u64,
    clear_epoch: u64,
    pending: u32,
    open_cells: u32,
    rows: u16,
    cols: u16,
    window: u16,
    top: Option<Pos>,
    live_epoch: u64,
}

/// What `begin` read under the lock for `finish_numbers` to complete off it.
pub(in crate::readers) struct Work {
    snapshot: Option<HistorySnapshot>,
    first_line: LineId,
    width: u16,
    window: u64,
    grid_rows: u64,
    pending: u64,
    open_rows: u64,
    tail_rows: u64,
    tail_complete: bool,
    tail_capped: bool,
    top: Option<Pos>,
    sealed_end: u64,
    rows_above: Option<u32>,
    top_live: u16,
}

/// The viewport numbers of a frame.
#[derive(Default)]
pub(crate) struct NumbersState {
    tail: TailCount,
    key: Option<NumbersKey>,
    /// The last result came from the no-history shortcut for `(rows, cols, window)`.
    quick: Option<(u16, u16, u16)>,
    last: Option<Viewport>,
    last_top_line: Option<u64>,
    pub(in crate::readers) work: Option<Work>,
    reads: u64,
}

pub(crate) fn live_row_of(screen: &Screen, pos: Pos) -> u16 {
    let mut keys = Vec::new();
    screen.live_keys(&mut keys);
    let at = keys.partition_point(|k| (k.line.get(), k.start) <= (pos.line.get(), pos.off));
    match at.checked_sub(1).and_then(|i| keys.get(i)) {
        Some(k) if k.line == pos.line => u16::try_from(at.saturating_sub(1)).unwrap_or(0),
        _ => 0,
    }
}

impl Frame {
    /// The scrollbar numbers of the last capture.
    pub fn viewport(&self) -> Viewport {
        self.view.numbers.last.unwrap_or(Viewport::EMPTY)
    }

    /// History reads the numbers have made (tests and gates).
    #[doc(hidden)]
    pub fn numbers_reads(&self) -> u64 {
        self.view.numbers.reads
    }

    /// Under the lock: reads the cheap facts the numbers need, advances the tail counter by a
    /// step and takes a snapshot only when the numbers key moved or the last result was not exact.
    #[inline]
    pub(in crate::readers) fn numbers_in(
        &mut self,
        screen: &mut Screen,
        window: u16,
        top: ViewTop,
        top_pos: Option<Pos>,
    ) {
        // The common idle case, an empty history under an unchanged grid, answers from three loads.
        let f = screen.frozen();
        if top_pos.is_none()
            && f.frozen_end() == f.first_line()
            && f.open_cells() == 0
            && screen.pending_len() == 0
        {
            let size = screen.size();
            let n = &mut self.view.numbers;
            if n.quick == Some((size.rows, size.cols, window)) && n.last.is_some() {
                n.work = None;
                return;
            }
        }
        self.numbers_slow(screen, window, top, top_pos);
    }

    #[inline(never)]
    fn numbers_slow(
        &mut self,
        screen: &mut Screen,
        window: u16,
        top: ViewTop,
        top_pos: Option<Pos>,
    ) {
        let size = screen.size();
        let (pending, open_cells) = (screen.pending_len(), screen.frozen().open_cells());
        let n = &mut self.view.numbers;
        n.work = None;
        let f = screen.frozen();
        if f.frozen_end() == f.first_line() && pending == 0 && open_cells == 0 && top_pos.is_none()
        {
            let q = (size.rows, size.cols, window);
            if n.quick == Some(q) && n.last.is_some() {
                return;
            }
            n.quick = Some(q);
            n.key = None;
            n.work = Some(Work {
                snapshot: None,
                first_line: f.first_line(),
                width: size.cols,
                window: u64::from(window),
                grid_rows: u64::from(size.rows),
                pending: 0,
                open_rows: 0,
                tail_rows: 0,
                tail_complete: true,
                tail_capped: false,
                top: None,
                sealed_end: f.sealed_end().get(),
                rows_above: None,
                top_live: 0,
            });
            return;
        }
        n.quick = None;
        let hs = screen.history_state();
        let unsealed_top = top_pos.is_some_and(|p| p.line.get() >= hs.sealed_end.get());
        let key = NumbersKey {
            first_line: hs.first_line.get(),
            frozen_end: hs.frozen_end.get(),
            sealed_end: hs.sealed_end.get(),
            tail_epoch: hs.tail_epoch,
            clear_epoch: hs.clear_epoch,
            pending: u32::try_from(pending).unwrap_or(u32::MAX),
            open_cells,
            rows: size.rows,
            cols: size.cols,
            window,
            top: top_pos,
            live_epoch: if unsealed_top { screen.live_epoch() } else { 0 },
        };
        let settled = n.key == Some(key) && n.tail.is_complete() && n.last.is_some_and(|v| v.exact);
        if settled {
            return;
        }
        n.tail.advance(screen.frozen(), size.cols, TAIL_STEP_LINES);
        n.key = Some(key);
        let rows_above = match (top, top_pos) {
            (ViewTop::At(a), Some(_)) if unsealed_top => screen.rows_above_live(a),
            _ => None,
        };
        let top_live = match (rows_above, top_pos) {
            (Some(0), Some(p)) => live_row_of(screen, p),
            _ => 0,
        };
        let snapshot = (hs.first_line < hs.sealed_end).then(|| screen.history());
        let width = size.cols.max(1);
        let cols = u64::from(width);
        let n = &mut self.view.numbers;
        n.work = Some(Work {
            snapshot,
            first_line: hs.first_line,
            width,
            window: u64::from(window),
            grid_rows: u64::from(size.rows),
            pending: u64::try_from(pending).unwrap_or(u64::MAX),
            open_rows: u64::from(open_cells).div_ceil(cols),
            tail_rows: n
                .tail
                .rows()
                .saturating_add(hs.frozen_end.get().saturating_sub(n.tail.counted_end())),
            tail_complete: n.tail.is_complete(),
            tail_capped: n.tail.is_capped(),
            top: top_pos,
            sealed_end: hs.sealed_end.get(),
            rows_above,
            top_live,
        });
    }

    /// After the lock: reads the sealed counts, finishes the numbers and drops the snapshot.
    #[inline(never)]
    pub(in crate::readers) fn finish_numbers(&mut self) {
        let Some(w) = self.view.numbers.work.take() else {
            return;
        };
        let mut report = self.report;
        let kept = self.view.numbers.last;
        let mut retry = !w.tail_complete && !w.tail_capped;
        let mut exact = w.tail_complete;
        let mut failed = false;
        let mut sealed_rows = 0_u64;
        if let Some(snap) = &w.snapshot {
            self.view.numbers.reads = self.view.numbers.reads.saturating_add(1);
            match snap.sealed_rows(w.width, &mut self.view.cache) {
                Ok(rc) => {
                    sealed_rows = rc.rows;
                    if !rc.exact {
                        exact = false;
                        retry = true;
                    }
                }
                Err(e) => {
                    failed = true;
                    exact = false;
                    retry = retry || matches!(e, ReadError::NotReady | ReadError::Revoked);
                }
            }
        }
        let below = w
            .tail_rows
            .saturating_add(w.open_rows)
            .saturating_add(w.pending)
            .saturating_add(w.grid_rows);
        let mut total = sealed_rows.saturating_add(below).max(w.window);
        let base = w.first_line;
        let mut offset = total.saturating_sub(w.window);
        if let Some(top) = w.top {
            // The numbers last shown, else one row per line above: a lower bound that is never
            // the top of the history for a view far below it.
            let lines_above = top.line.get().saturating_sub(base.get());
            if top.line.get() < w.sealed_end {
                let read = w
                    .snapshot
                    .as_ref()
                    .map(|s| s.row_of_pos(w.width, top, &mut self.view.cache));
                match read {
                    Some(Ok(r)) => offset = r.rows,
                    _ => {
                        exact = false;
                        retry = true;
                        offset = kept
                            .filter(|v| v.base == base)
                            .map_or(lines_above, |v| v.offset);
                    }
                }
            } else {
                match w.rows_above {
                    Some(up) if up < ROWS_ABOVE_CAP => {
                        let from_bottom = u64::from(up)
                            .saturating_add(w.grid_rows)
                            .saturating_sub(u64::from(w.top_live));
                        offset = total.saturating_sub(from_bottom);
                    }
                    _ => {
                        // Far above the live rows: the counted tail up to the line, the rest of
                        // the line unknown.
                        exact = false;
                        offset = match self.view.numbers.tail.rows_before(top.line.get()) {
                            Some(before) => sealed_rows.saturating_add(before),
                            None => kept
                                .filter(|v| v.base == base)
                                .map_or(lines_above, |v| v.offset),
                        };
                    }
                }
            }
            total = total.max(offset.saturating_add(w.window));
        }
        if failed {
            if let Some(v) = kept.filter(|v| v.base == base) {
                (total, offset) = (v.total, v.offset);
            }
        }
        let viewport = Viewport {
            total,
            offset: offset.min(total),
            len: w.window,
            exact,
            base,
            width: w.width,
            top: w.top,
        };
        report.viewport_changed = Some(viewport) != kept;
        report.needs_retry |= retry;
        self.report = report;
        let n = &mut self.view.numbers;
        n.last_top_line = w.top.map(|p| p.line.get());
        n.last = Some(viewport);
    }
}
