//! History modes and the validated budget of one screen's scrollback.

/// Smallest `max_stored_bytes`: one block, the largest line and overhead, so the open tail itself is never pruned.
pub const MIN_STORED_BYTES: u64 = 2 << 20;
/// Smallest `max_line_bytes`: two maximal clusters, so a cut on a cluster boundary always exists.
pub const MIN_LINE_BYTES: u32 = 520;
/// Largest `max_line_bytes`: the 1 MiB line cap.
pub const MAX_LINE_BYTES: u32 = 1 << 20;
const DEFAULT_STORED_BYTES: u64 = 1 << 30;

/// Why a budget was refused; nothing is clamped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum BudgetError {
    /// `max_lines` was `Some(0)`.
    LinesZero,
    /// `max_stored_bytes` is below [`MIN_STORED_BYTES`].
    StoredBytesTooSmall,
    /// `max_line_bytes` is outside `MIN_LINE_BYTES..=MAX_LINE_BYTES`.
    LineBytesOutOfRange,
}

/// The limits of one screen's history. Built only through [`HistoryBudget::new`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HistoryBudget {
    max_lines: Option<u64>,
    max_stored_bytes: u64,
    max_line_bytes: u32,
}

impl HistoryBudget {
    /// Validates the three limits; `None` lines means unlimited lines under the byte cap.
    pub fn new(
        max_lines: Option<u64>,
        max_stored_bytes: u64,
        max_line_bytes: u32,
    ) -> Result<HistoryBudget, BudgetError> {
        if max_lines == Some(0) {
            return Err(BudgetError::LinesZero);
        }
        if max_stored_bytes < MIN_STORED_BYTES {
            return Err(BudgetError::StoredBytesTooSmall);
        }
        if !(MIN_LINE_BYTES..=MAX_LINE_BYTES).contains(&max_line_bytes) {
            return Err(BudgetError::LineBytesOutOfRange);
        }
        Ok(HistoryBudget {
            max_lines,
            max_stored_bytes,
            max_line_bytes,
        })
    }

    /// Lines kept at most, or `None` for no line limit.
    pub fn max_lines(&self) -> Option<u64> {
        self.max_lines
    }

    /// Bytes of sealed blocks kept at most.
    pub fn max_stored_bytes(&self) -> u64 {
        self.max_stored_bytes
    }

    /// Longest stored line text before it is cut into pieces.
    pub fn max_line_bytes(&self) -> u32 {
        self.max_line_bytes
    }
}

impl Default for HistoryBudget {
    fn default() -> HistoryBudget {
        HistoryBudget {
            max_lines: None,
            max_stored_bytes: DEFAULT_STORED_BYTES,
            max_line_bytes: MAX_LINE_BYTES,
        }
    }
}

/// Whether a screen keeps the rows that scroll off its top.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HistoryMode {
    /// Rows that leave the top are dropped.
    Off,
    /// Rows are frozen into history under this budget.
    On(HistoryBudget),
}
