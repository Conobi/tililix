//! Tab stops: a bit set sized to the columns, the targets of HT, CHT and CBT, and their handlers.

use super::cursor::set;
use super::modes::Mode;
use super::state::Term;
use crate::parser::TabStopOp;

/// Stops of one terminal, one bit per column.
///
/// Invariant: `words.len() == ceil(cols / 64)`; a column at or past `cols` has no stop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabStops {
    words: Vec<u64>,
    cols: u16,
}

const fn bit(col: u16) -> u64 {
    1u64.wrapping_shl((col % 64) as u32)
}

fn word_of(col: u16) -> usize {
    usize::from(col) / 64
}

/// Whether `col` has a stop in `words`, a set sized for `cols` columns.
#[must_use]
pub(crate) fn bit_at(words: &[u64], cols: u16, col: u16) -> bool {
    col < cols && words.get(word_of(col)).is_some_and(|w| w & bit(col) != 0)
}

/// The first stop in `(from, limit]`, the limit clamped to the last column.
#[must_use]
pub(crate) fn scan_next(words: &[u64], cols: u16, from: u16, limit: u16) -> Option<u16> {
    let end = limit.min(cols.saturating_sub(1));
    let mut col = from;
    while col < end {
        col = col.saturating_add(1);
        if bit_at(words, cols, col) {
            return Some(col);
        }
    }
    None
}

/// The last stop in `[floor, from)`.
#[must_use]
pub(crate) fn scan_prev(words: &[u64], cols: u16, from: u16, floor: u16) -> Option<u16> {
    let mut col = from;
    while col > floor {
        col = col.saturating_sub(1);
        if bit_at(words, cols, col) {
            return Some(col);
        }
    }
    None
}

#[allow(dead_code)] // read by tests and the harness rig only
impl TabStops {
    /// Default stops (every 8 columns) for a terminal `cols` wide.
    #[must_use]
    pub(crate) fn new(cols: u16) -> Self {
        let mut stops = TabStops {
            words: vec![0; usize::from(cols).div_ceil(64)],
            cols,
        };
        stops.reset_default();
        stops
    }

    /// Columns the set is sized for.
    #[must_use]
    pub(crate) const fn cols(&self) -> u16 {
        self.cols
    }

    /// Words backing the set.
    #[must_use]
    pub(crate) fn word_count(&self) -> usize {
        self.words.len()
    }

    /// Whether `col` has a stop.
    #[must_use]
    pub(crate) fn get(&self, col: u16) -> bool {
        bit_at(&self.words, self.cols, col)
    }

    /// Sets a stop; a column outside the grid is ignored.
    pub(crate) fn set(&mut self, col: u16) {
        if col < self.cols {
            if let Some(w) = self.words.get_mut(word_of(col)) {
                *w |= bit(col);
            }
        }
    }

    /// Clears one stop.
    pub(crate) fn clear(&mut self, col: u16) {
        if let Some(w) = self.words.get_mut(word_of(col)) {
            *w &= !bit(col);
        }
    }

    /// Clears every stop (TBC 3).
    pub(crate) fn clear_all(&mut self) {
        self.words.iter_mut().for_each(|w| *w = 0);
    }

    /// Clears, then sets a stop every 8 columns while `col < cols - 1` (libghostty `reset(8)`).
    pub(crate) fn reset_default(&mut self) {
        self.clear_all();
        let end = self.cols.saturating_sub(1);
        for col in (8..end).step_by(8) {
            self.set(col);
        }
    }

    /// Resizes to `cols`, keeping existing stops and giving new columns the default stops.
    pub(crate) fn resize(&mut self, cols: u16) {
        let old = self.cols;
        let mut next = TabStops::new(cols);
        for col in 0..old.min(cols) {
            if self.get(col) {
                next.set(col);
            } else {
                next.clear(col);
            }
        }
        *self = next;
    }

    /// The first stop in `(from, limit]`, the limit clamped to the last column.
    #[must_use]
    pub(crate) fn next(&self, from: u16, limit: u16) -> Option<u16> {
        scan_next(&self.words, self.cols, from, limit)
    }

    /// The last stop in `[floor, from)`.
    #[must_use]
    pub(crate) fn prev(&self, from: u16, floor: u16) -> Option<u16> {
        scan_prev(&self.words, self.cols, from, floor)
    }
}

/// Column after `n` forward tabs from `x`: stops on stops, then at `right`; no move at or past `right`.
///
/// Each step scans from the previous stop, so the cost is O(cols + n), not O(cols x n).
#[must_use]
pub(crate) fn ht_target(stops: &TabStops, x: u16, right: u16, n: u16) -> u16 {
    let mut x = x;
    for _ in 0..n {
        if x >= right {
            break;
        }
        x = stops.next(x, right).unwrap_or(right);
    }
    x
}

/// Column after `n` backward tabs from `x`: stops on stops, then at `left_limit`; no move at or before it.
#[must_use]
pub(crate) fn cbt_target(stops: &TabStops, x: u16, left_limit: u16, n: u16) -> u16 {
    let mut x = x;
    for _ in 0..n {
        if x <= left_limit {
            break;
        }
        x = stops.prev(x, left_limit).unwrap_or(left_limit);
    }
    x
}

/// HT and CHT: `n` stops right; pending wrap clears only when the cursor moved (libghostty).
pub(crate) fn ht(term: &mut Term, n: u16) {
    let (row, col) = {
        let c = term.screen_state().cursor;
        (c.row, c.col)
    };
    let to = ht_target(&term.tabs, col, term.region.right, n);
    if to != col {
        set(term, row, to);
    }
}

/// CBT: `n` stops left, down to the left margin in origin mode and column 0 otherwise.
pub(crate) fn cbt(term: &mut Term, n: u16) {
    let (row, col) = {
        let c = term.screen_state().cursor;
        (c.row, c.col)
    };
    let limit = if term.modes.get(Mode::Origin) {
        term.region.left
    } else {
        0
    };
    let to = cbt_target(&term.tabs, col, limit, n);
    if to != col {
        set(term, row, to);
    }
}

/// HTS, TBC 0, TBC 3 and DECST8C.
pub(crate) fn apply_tab_stop_op(term: &mut Term, op: TabStopOp) {
    let col = term.screen_state().cursor.col;
    match op {
        TabStopOp::SetHere => term.tabs.set(col),
        TabStopOp::ClearHere => term.tabs.clear(col),
        TabStopOp::ClearAll => term.tabs.clear_all(),
        TabStopOp::ResetDefault => term.tabs.reset_default(),
    }
}
