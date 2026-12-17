//! Live line ids: `first_live_line`, the open prefix, `live_keys` and `pos_of_cell`.

use crate::storage::grid::{unwrapped_len, Row, RowFlags};
use crate::storage::ids::{LineId, Pos, RowKey};

/// Where the first live row sits in the line numbering: it is the cell `prefix_cells` of line `first`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct LiveLines {
    /// Line the top live row belongs to (before any orphan correction).
    pub(crate) first: LineId,
    /// Cells of that line already in the pending ring or history.
    pub(crate) prefix_cells: u32,
}

impl LiveLines {
    pub(crate) const START: LiveLines = LiveLines {
        first: LineId::ORIGIN,
        prefix_cells: 0,
    };

    /// A row left the top of the live grid for the pending ring: it extends the open line when it
    /// wraps, otherwise it ends it.
    pub(crate) fn leave(&mut self, row: &Row) {
        if self.prefix_cells > 0 && !row.flags().wrap_continuation() {
            self.first = self.first.saturating_add(1);
            self.prefix_cells = 0;
        }
        if row.flags().wrap() {
            self.prefix_cells = self.prefix_cells.saturating_add(row.unwrapped_cells());
        } else {
            self.first = self.first.saturating_add(1);
            self.prefix_cells = 0;
        }
    }

    /// The line and offset of the top live row, given its flags: a prefix whose continuation flag
    /// is gone belongs to a line that is closed, so the top row starts the next line.
    pub(crate) fn effective(self, top_row: RowFlags) -> (LineId, u32) {
        if self.prefix_cells > 0 && !top_row.wrap_continuation() {
            (self.first.saturating_add(1), 0)
        } else {
            (self.first, self.prefix_cells)
        }
    }
}

impl super::Screen {
    /// Writes the orphan correction of [`LiveLines::effective`] back: before rows start leaving
    /// (the top row is then the one that decides, as in `LiveLines::leave`) and when the freezer
    /// closes an orphaned line. Nowhere else, so a later flag on the top row is not lost.
    pub(crate) fn reconcile_lines(&mut self) {
        let (first, prefix_cells) = self.lines.effective(self.grid.row_flags(0));
        self.lines = LiveLines {
            first,
            prefix_cells,
        };
    }
}

impl super::Screen {
    /// The line the top live row belongs to. Computed from the top row's flags, so a continuation
    /// flag that appears or disappears there is followed; only a closed orphan (see
    /// `reconcile_lines`) is final.
    pub fn first_live_line(&self) -> LineId {
        self.lines.effective(self.grid.row_flags(0)).0
    }

    /// Visits every live row top to bottom with its key: the line it belongs to and its first
    /// cell's offset in that line. The top row continues the open prefix; a row that wraps adds its
    /// cells (a spacer head not counted), a hard row ends the line.
    fn walk_keys(&self, mut visit: impl FnMut(u16, RowKey) -> bool) {
        let top_flags = self.grid.row_flags(0);
        let (mut line, mut start) = self.lines.effective(top_flags);
        let mut prev_wrap = false;
        for row in 0..self.grid.rows() {
            let Some(live) = self.grid.live_row(row) else {
                return;
            };
            let wrap = live.flags.wrap();
            if prev_wrap && !live.flags.wrap_continuation() {
                // a wrap that its next row does not continue ends the line there
                line = line.saturating_add(1);
                start = 0;
            }
            prev_wrap = wrap;
            if !visit(row, RowKey { line, start }) {
                return;
            }
            if wrap {
                start = start.saturating_add(unwrapped_len(live.cells));
            } else {
                line = line.saturating_add(1);
                start = 0;
            }
        }
    }

    /// Fills `out` (cleared first) with one key per live row, top to bottom.
    pub fn live_keys(&self, out: &mut Vec<RowKey>) {
        out.clear();
        self.walk_keys(|_, key| {
            out.push(key);
            true
        });
    }

    /// The position of a live cell in the line numbering; `None` outside the grid.
    pub fn pos_of_cell(&self, row: u16, col: u16) -> Option<Pos> {
        if row >= self.grid.rows() || col >= self.grid.cols() {
            return None;
        }
        let mut found = None;
        self.walk_keys(|r, key| {
            if r == row {
                found = Some(Pos {
                    line: key.line,
                    off: key.start.saturating_add(u32::from(col)),
                });
                false
            } else {
                true
            }
        });
        found
    }
}
