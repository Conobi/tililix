//! The renderer's cell grid: engine cells resolved to `ResolvedCell`s, kept across frames by
//! following `Frame::row_plan`, so a one-line scroll resolves one row.

use tililix_engine::readers::frame::{Frame, RowPlan};
use tililix_engine::storage::ScreenKey;

use super::resolve::resolve_cell;
use super::{ResolvedCell, COMPAT_FRAME_MAX_CELLS};

/// What a cached row was resolved against; any change re-resolves every row.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    colours_gen: u64,
    table_epoch: u64,
    screen: ScreenKey,
    rows: usize,
    cols: usize,
}

/// `rows x cols` resolved cells. Not `Clone`: one per pane, updated once after every capture.
#[derive(Default)]
pub struct ResolvedGrid {
    rows: Vec<Vec<ResolvedCell>>,
    spare: Vec<Vec<ResolvedCell>>,
    key: Option<Key>,
    seen: u64,
    resolved: u32,
    moved: u32,
}

impl ResolvedGrid {
    /// Rows held; 0 until the first update and for a frame over the compat cap.
    pub fn rows(&self) -> usize {
        self.rows.len()
    }

    /// Columns of every row.
    pub fn cols(&self) -> usize {
        self.rows.first().map_or(0, Vec::len)
    }

    /// Row `r`; empty past the end.
    pub fn row(&self, r: usize) -> &[ResolvedCell] {
        self.rows.get(r).map_or(&[], Vec::as_slice)
    }

    /// The cell at (row, col); panics like a slice index.
    pub fn cell(&self, r: usize, c: usize) -> &ResolvedCell {
        &self.rows[r][c]
    }

    /// Rows resolved by the last `update`.
    pub fn last_resolved(&self) -> u32 {
        self.resolved
    }

    /// Rows relocated, not resolved, by the last `update`.
    pub fn last_moved(&self) -> u32 {
        self.moved
    }

    /// Drops every row and buffer: a hidden pane keeps no text.
    pub fn release(&mut self) {
        *self = ResolvedGrid::default();
    }

    /// Brings the grid to `frame`'s last capture and returns the rows it resolved. Call once
    /// after every `Pending::complete`: the plan describes the step from the previous capture.
    pub fn update(&mut self, frame: &Frame) -> u32 {
        let (rows, cols) = frame.size();
        self.resolved = 0;
        self.moved = 0;
        if rows.saturating_mul(cols) > COMPAT_FRAME_MAX_CELLS {
            self.release();
            return 0;
        }
        let key = Key {
            colours_gen: frame.colours().colours_gen,
            table_epoch: frame.table_epoch(),
            screen: frame.screen_key(),
            rows,
            cols,
        };
        let full = self.key != Some(key) || frame.last_report().full || self.rows.len() != rows;
        let mut old = std::mem::take(&mut self.rows);
        let mut next: Vec<Vec<ResolvedCell>> = Vec::with_capacity(rows);
        for r in 0..rows {
            let plan = frame.row_plan().get(r);
            let reused = if full {
                None
            } else {
                match plan {
                    Some(RowPlan::Keep) if frame.row_generation(r) <= self.seen => {
                        old.get_mut(r).map(std::mem::take)
                    }
                    Some(RowPlan::Move { from }) => {
                        old.get_mut(usize::from(*from)).map(std::mem::take)
                    }
                    _ => None,
                }
                .filter(|row| row.len() == cols)
            };
            match reused {
                Some(row) => {
                    if matches!(plan, Some(RowPlan::Move { .. })) {
                        self.moved += 1;
                    }
                    next.push(row);
                }
                None => {
                    let mut row = self.spare.pop().unwrap_or_default();
                    resolve_row(frame, r, &mut row);
                    self.resolved += 1;
                    next.push(row);
                }
            }
        }
        for row in old.drain(..) {
            if row.capacity() != 0 && self.spare.len() < rows {
                self.spare.push(row);
            }
        }
        self.rows = next;
        self.key = Some(key);
        self.seen = frame.generation();
        self.resolved
    }
}

/// Resolves frame row `r` into `out`, padded to the frame's width.
fn resolve_row(frame: &Frame, r: usize, out: &mut Vec<ResolvedCell>) {
    out.clear();
    let colours = frame.colours();
    let mut memo = None;
    for cell in frame.row(r).cells() {
        let id = cell.style();
        let style = match memo {
            Some((m, s)) if m == id => s,
            _ => {
                let s = frame.style(r, id);
                memo = Some((id, s));
                s
            }
        };
        out.push(resolve_cell(cell, &style, frame.cluster(r, cell), colours));
    }
    out.resize_with(frame.cols(), ResolvedCell::default);
}
