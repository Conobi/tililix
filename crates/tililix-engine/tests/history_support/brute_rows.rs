//! The brute-force oracle of the row tests: the sealed lines of a snapshot as plain text, and
//! every row question answered by wrapping the text with `storage::wrap` and counting. No memo,
//! no index, no scan state, so nothing it says depends on what the engine has counted.

use tililix_engine::storage::block::LineFlags;
use tililix_engine::storage::wrap::Wrapped;
use tililix_engine::storage::{HistorySnapshot, LineId, Pos};
use tililix_engine::unicode::WidthMode;

/// One sealed line as stored.
#[derive(Clone, Debug)]
pub struct ModelLine {
    pub text: String,
    pub cells: u32,
    pub flags: LineFlags,
}

impl ModelLine {
    fn mode(&self) -> WidthMode {
        if self.flags.has(LineFlags::LEGACY_WIDTH) {
            WidthMode::Legacy
        } else {
            WidthMode::Grapheme
        }
    }

    /// First cell of every row at `width`; an empty line has one row, starting at cell 0.
    pub fn row_starts(&self, width: u16) -> Vec<u32> {
        let mut starts = vec![0_u32];
        let mut row = 0;
        for seg in Wrapped::new(&self.text, self.mode(), width.max(1)) {
            if seg.at.row != row {
                row = seg.at.row;
                starts.push(seg.cell);
            }
        }
        starts
    }

    pub fn rows(&self, width: u16) -> u64 {
        self.row_starts(width).len() as u64
    }
}

/// The sealed lines `first..first + lines.len()` of a history.
#[derive(Clone, Debug)]
pub struct Model {
    pub first: u64,
    pub lines: Vec<ModelLine>,
}

impl Model {
    /// Reads every sealed line of `snap` from `first_line` on.
    pub fn from_snapshot(snap: &HistorySnapshot) -> Model {
        let (first, end) = (snap.first_line().get(), snap.sealed_end().get());
        let lines = (first..end)
            .map(|raw| {
                let l = snap
                    .line(super::id_at(raw))
                    .expect("readable")
                    .expect("in range");
                ModelLine {
                    text: l.text,
                    cells: l.cells,
                    flags: l.flags,
                }
            })
            .collect();
        Model { first, lines }
    }

    fn index_of(&self, line: LineId) -> Option<usize> {
        usize::try_from(line.get().checked_sub(self.first)?)
            .ok()
            .filter(|&i| i < self.lines.len())
    }

    /// Rows above the first row of `line`.
    pub fn rows_before(&self, line: LineId, width: u16) -> u64 {
        let upto = self.index_of(line).unwrap_or(self.lines.len());
        self.lines[..upto].iter().map(|l| l.rows(width)).sum()
    }

    pub fn total(&self, width: u16) -> u64 {
        self.lines.iter().map(|l| l.rows(width)).sum()
    }

    /// The line holding `row` and the row's index inside it.
    pub fn line_at_row(&self, width: u16, row: u64) -> Option<(LineId, u32)> {
        let mut at = 0_u64;
        for (i, l) in self.lines.iter().enumerate() {
            let rows = l.rows(width);
            if row < at + rows {
                return Some((super::id_at(self.first + i as u64), (row - at) as u32));
            }
            at += rows;
        }
        None
    }

    /// The start of row `row`: its line and the first cell of that row.
    pub fn pos_at_row(&self, width: u16, row: u64) -> Option<Pos> {
        let (line, k) = self.line_at_row(width, row)?;
        let l = &self.lines[self.index_of(line)?];
        Some(Pos {
            line,
            off: l.row_starts(width)[k as usize],
        })
    }

    /// Row of `pos`; `pos.off` must be inside the line's cells (or 0 on an empty line).
    pub fn row_of_pos(&self, width: u16, pos: Pos) -> u64 {
        let l = &self.lines[self.index_of(pos.line).expect("a sealed line")];
        let starts = l.row_starts(width);
        let k = starts.partition_point(|&c| c <= pos.off) - 1;
        self.rows_before(pos.line, width) + k as u64
    }

    /// Moves `rows` rows (negative toward the oldest), stopping at the first and last row;
    /// returns the new row start and the rows really moved.
    pub fn walk(&self, width: u16, pos: Pos, rows: i64) -> (Pos, i64) {
        let from = self.row_of_pos(width, pos) as i64;
        let last = self.total(width) as i64 - 1;
        let to = from.saturating_add(rows).clamp(0, last.max(0));
        let at = self.pos_at_row(width, to as u64).unwrap_or(pos);
        (at, to - from)
    }
}
