//! Rows of the closed lines that are not sealed yet, counted a few at a time and kept per line.

use std::collections::VecDeque;

use crate::storage::freeze::id_of;
use crate::storage::line_api::{line_rows, LineText};
use crate::storage::Frozen;

/// Lines of the tail the counter keeps a row count for; past it the total is an estimate.
pub const TAIL_LINES_MAX: usize = 262_144;

/// Lines one `advance` counts at most.
pub const TAIL_STEP_LINES: usize = 2_048;

/// Cells of lines one `advance` may measure by decoding their text.
pub const TAIL_STEP_CELLS: u64 = 1 << 20;

/// What one `advance` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TailStep {
    /// Lines newly counted.
    pub lines_counted: usize,
    /// Cells of text decoded to count them.
    pub cells_spent: u64,
}

/// The row count of every closed line between the sealed end and the frozen end, at one width.
/// It extends a step at a time under the lock and drops the lines a seal took out of the tail.
#[derive(Default, Debug)]
pub struct TailCount {
    width: u16,
    tail_epoch: u64,
    clear_epoch: u64,
    from: u64,
    counts: VecDeque<u32>,
    sum: u64,
    capped: bool,
    complete: bool,
}

impl TailCount {
    /// Under the lock. Resets on a width, tail-epoch or clear-epoch change, drops the lines a
    /// seal moved out of the tail, then counts up to `step_lines` more lines (and
    /// [`TAIL_STEP_CELLS`] of decoded text).
    pub fn advance(&mut self, f: &Frozen, width: u16, step_lines: usize) -> TailStep {
        let mut step = TailStep::default();
        let (sealed, end) = (f.sealed_end().get(), f.frozen_end().get());
        if self.width != width
            || self.tail_epoch != f.tail_epoch()
            || self.clear_epoch != f.clear_epoch()
        {
            self.width = width;
            self.tail_epoch = f.tail_epoch();
            self.clear_epoch = f.clear_epoch();
            self.counts.clear();
            self.sum = 0;
            self.from = sealed;
        }
        while self.from < sealed {
            if let Some(n) = self.counts.pop_front() {
                self.sum = self.sum.saturating_sub(u64::from(n));
                self.from = self.from.saturating_add(1);
            } else {
                self.from = sealed;
            }
        }
        let have = u64::try_from(self.counts.len()).unwrap_or(u64::MAX);
        let room = u64::try_from(step_lines).unwrap_or(u64::MAX);
        let cap = u64::try_from(TAIL_LINES_MAX).unwrap_or(u64::MAX);
        let stop = end
            .min(self.from.saturating_add(have).saturating_add(room))
            .min(self.from.saturating_add(cap));
        let mut next = self.from.saturating_add(have);
        while next < stop && step.cells_spent <= TAIL_STEP_CELLS {
            if self.counts.try_reserve(1).is_err() {
                break;
            }
            let id = id_of(next);
            let rows = match f.line_cells(id) {
                Some(cells) if cells <= u32::from(width) => 1,
                Some(cells) => {
                    step.cells_spent = step.cells_spent.saturating_add(u64::from(cells));
                    match f.line(id) {
                        Some(Ok(l)) => line_rows(&LineText::from(&l), width),
                        _ => 1,
                    }
                }
                None => 1,
            };
            self.push(rows);
            step.lines_counted = step.lines_counted.saturating_add(1);
            next = next.saturating_add(1);
        }
        let have = u64::try_from(self.counts.len()).unwrap_or(u64::MAX);
        self.capped = end.saturating_sub(self.from) > cap;
        self.complete = self.from.saturating_add(have) == end && !self.capped;
        step
    }

    fn push(&mut self, rows: u32) {
        self.counts.push_back(rows);
        self.sum = self.sum.saturating_add(u64::from(rows));
    }

    /// Rows of the counted lines.
    pub fn rows(&self) -> u64 {
        self.sum
    }

    /// Rows of the counted lines before closed line `raw`; `None` when that line is not counted.
    /// Walks from the newest line: a view near the bottom costs a few steps.
    pub fn rows_before(&self, raw: u64) -> Option<u64> {
        let i = usize::try_from(raw.checked_sub(self.from)?).ok()?;
        if i >= self.counts.len() {
            return None;
        }
        let after: u64 = self
            .counts
            .iter()
            .skip(i)
            .rev()
            .map(|&n| u64::from(n))
            .sum();
        Some(self.sum.saturating_sub(after))
    }

    /// The counted line holding tail row `row` (rows counted from the sealed end) and the row's
    /// index inside it. Walks from the newest line.
    pub fn line_at_row(&self, row: u64) -> Option<(u64, u32)> {
        let mut end = self.sum;
        for (i, &n) in self.counts.iter().enumerate().rev() {
            let start = end.saturating_sub(u64::from(n));
            if row >= start && row < end {
                let line = self.from.saturating_add(u64::try_from(i).ok()?);
                return Some((line, u32::try_from(row.saturating_sub(start)).ok()?));
            }
            if row >= end {
                return None;
            }
            end = start;
        }
        None
    }

    /// One past the last counted line; the lines from here to the frozen end are not counted yet
    /// and take at least one row each.
    pub fn counted_end(&self) -> u64 {
        let have = u64::try_from(self.counts.len()).unwrap_or(u64::MAX);
        self.from.saturating_add(have)
    }

    /// Every closed unsealed line is counted.
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    /// There are more unsealed lines than the counter will ever hold: the total stays an estimate.
    pub fn is_capped(&self) -> bool {
        self.capped
    }

    /// The width the counts are for.
    pub fn width(&self) -> u16 {
        self.width
    }

    /// Bytes the counter holds.
    pub fn capacity_bytes(&self) -> usize {
        self.counts.capacity().saturating_mul(4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_counters_saturate_instead_of_wrapping() {
        let mut t = TailCount {
            sum: u64::MAX - 1,
            ..TailCount::default()
        };
        t.push(5);
        assert_eq!(t.rows(), u64::MAX);
        t.counts.push_back(u32::MAX);
        t.sum = 3;
        t.sum = t.sum.saturating_sub(u64::from(u32::MAX));
        assert_eq!(t.rows(), 0);
    }

    #[test]
    fn rows_and_lines_map_to_each_other_from_the_newest_end() {
        let mut t = TailCount {
            from: 10,
            ..TailCount::default()
        };
        for rows in [1, 3, 1, 2] {
            t.push(rows);
        }
        // Lines 10..14 hold rows 0 | 1 2 3 | 4 | 5 6.
        let expect = [
            (10, 0),
            (11, 0),
            (11, 1),
            (11, 2),
            (12, 0),
            (13, 0),
            (13, 1),
        ];
        for (row, want) in expect.iter().enumerate() {
            assert_eq!(t.line_at_row(row as u64), Some(*want));
        }
        assert_eq!(t.line_at_row(7), None);
        let before: Vec<_> = (10..15).map(|l| t.rows_before(l)).collect();
        assert_eq!(before, [Some(0), Some(1), Some(4), Some(5), None]);
        assert_eq!(t.rows_before(9), None);
    }
}
