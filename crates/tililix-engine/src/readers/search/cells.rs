//! Matches to frame cells, and the byte columns that tie a row's cells to the line text.

use crate::readers::frame::{Frame, RowKind};
use crate::storage::{Cell, Pos, Wide};

/// The Kitty placeholder scalar: the text of such a cell is one space.
const PLACEHOLDER: char = '\u{10EEEE}';

/// Cells of one match on one row; both columns inclusive.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SearchRun {
    /// Frame row.
    pub row: usize,
    /// First column.
    pub first: usize,
    /// Last column.
    pub last: usize,
}

/// The visible runs of a search, for one frame generation.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SearchCells {
    /// The frame generation the runs were built for.
    pub generation: u64,
    /// Every match in reading order, the selected one included.
    pub matches: Vec<SearchRun>,
    /// The runs of the selected match.
    pub selected: Vec<SearchRun>,
}

/// Bytes the cell writes into the line text: spacers none, a blank or placeholder one, any
/// other cell the length of its text. `cluster_len` gives the text length of a cluster cell
/// (the frame owns the cluster text).
fn cell_bytes(cell: &Cell, cluster_len: &dyn Fn(&Cell) -> u32) -> u32 {
    if matches!(cell.wide(), Wide::SpacerTail | Wide::SpacerHead) {
        return 0;
    }
    match (cell.scalar(), cell.cluster_index()) {
        (Some(PLACEHOLDER), _) => 1,
        (Some(ch), _) => u32::try_from(ch.len_utf8()).unwrap_or(4),
        (None, Some(_)) => cluster_len(cell),
        (None, None) => 1,
    }
}

fn is_blank(cell: &Cell) -> bool {
    cell.cluster_index().is_none() && matches!(cell.scalar(), None | Some(' '))
}

/// Fills `out[c]` with the byte offset of column `c` from the start of the row's text in the
/// line text (the offset of a spacer is the next cell's). A non-wrapping row is trimmed: the
/// offsets of its trailing blanks are the row's text length.
pub fn row_byte_columns(
    cells: &[Cell],
    wraps: bool,
    cluster_len: &dyn Fn(&Cell) -> u32,
    out: &mut Vec<u32>,
) {
    out.clear();
    let mut at = 0_u32;
    let mut text_len = 0_u32;
    for cell in cells {
        out.push(at);
        at = at.saturating_add(cell_bytes(cell, cluster_len));
        if !is_blank(cell) {
            text_len = at;
        }
    }
    if !wraps {
        for o in out.iter_mut() {
            *o = (*o).min(text_len);
        }
    }
}

/// The `(row, column)` of the cell holding `byte` of the line made of `rows` joined as one
/// text: a wrapping row continues into the next with no separator, a non-wrapping row ends the
/// text. `None` past the last row's text.
pub fn locate_joined_byte(
    rows: &[(&[Cell], bool)],
    byte: u64,
    cluster_len: &dyn Fn(usize, &Cell) -> u32,
) -> Option<(usize, usize)> {
    let mut left = byte;
    for (r, (cells, wraps)) in rows.iter().enumerate() {
        let cl = |c: &Cell| cluster_len(r, c);
        let lens: Vec<u32> = cells.iter().map(|c| cell_bytes(c, &cl)).collect();
        let mut total = lens
            .iter()
            .fold(0_u64, |a, &l| a.saturating_add(u64::from(l)));
        if !wraps {
            let mut at = 0_u64;
            total = 0;
            for (cell, &l) in cells.iter().zip(&lens) {
                at = at.saturating_add(u64::from(l));
                if !is_blank(cell) {
                    total = at;
                }
            }
        }
        if left < total {
            let mut at = 0_u64;
            for (c, &l) in lens.iter().enumerate() {
                let end = at.saturating_add(u64::from(l));
                if l > 0 && left >= at && left < end {
                    return Some((r, c));
                }
                at = end;
            }
            return None;
        }
        if !wraps {
            return None;
        }
        left = left.saturating_sub(total);
    }
    None
}

impl Frame {
    /// [`row_byte_columns`] for frame row `row`; empty for an unknown row.
    pub fn row_byte_columns(&self, row: usize, out: &mut Vec<u32>) {
        out.clear();
        let Some(r) = self.rows.get(row) else { return };
        let cl = |c: &Cell| u32::try_from(self.cluster(row, c).len()).unwrap_or(u32::MAX);
        row_byte_columns(r.cells(), r.wraps(), &cl, out);
    }

    /// Whether the cell is hidden: SGR 8, or the spacer of a hidden wide character.
    pub(super) fn concealed(&self, row: usize, col: usize) -> bool {
        let Some(cells) = self.rows.get(row).map(|r| r.cells()) else {
            return false;
        };
        let hidden = |c: usize| {
            cells
                .get(c)
                .is_some_and(|cell| self.style(row, cell.style()).attrs.invisible())
        };
        hidden(col)
            || (col > 0
                && cells.get(col).is_some_and(|c| c.wide() == Wide::SpacerTail)
                && hidden(col.saturating_sub(1)))
    }

    /// Appends the runs of the match `[first, end)` that the frame shows, at most `limit` in
    /// all: clamped to the frame, widened over wide characters, split around concealed cells.
    fn push_runs(&self, (first, end): (Pos, Pos), limit: usize, out: &mut Vec<SearchRun>) {
        let Some(last_off) = end.off.checked_sub(1) else {
            return;
        };
        let last = Pos {
            line: end.line,
            off: last_off,
        };
        let Some(((r1, c1), (r2, c2))) = self.visible_span_between(first, last) else {
            return;
        };
        let cols = self.cols();
        for row in r1..=r2 {
            if !matches!(self.row(row).kind(), RowKind::Live | RowKind::Frozen) {
                continue;
            }
            let from = if row == r1 { c1 } else { 0 };
            let to = if row == r2 {
                c2
            } else {
                cols.saturating_sub(1)
            };
            let mut start = None;
            for col in from..=to {
                match (self.concealed(row, col), start) {
                    (false, None) => start = Some(col),
                    (true, Some(f)) => {
                        out.push(SearchRun {
                            row,
                            first: f,
                            last: col.saturating_sub(1),
                        });
                        start = None;
                    }
                    _ => {}
                }
                if out.len() >= limit {
                    return;
                }
            }
            if let Some(f) = start {
                out.push(SearchRun {
                    row,
                    first: f,
                    last: to,
                });
            }
            if out.len() >= limit {
                out.truncate(limit);
                return;
            }
        }
    }

    /// The runs of `spans` (half-open position pairs) the frame shows; `None` when
    /// `generation` is not this frame's, so spans built for another capture draw nothing. The
    /// selected match's runs are built first, so the limit of `rows x cols` runs never drops
    /// them; `matches` is truncated to what is left.
    pub fn visible_search(
        &self,
        generation: u64,
        spans: &[(Pos, Pos)],
        selected: Option<usize>,
    ) -> Option<SearchCells> {
        if generation != self.generation() {
            return None;
        }
        let limit = self.rows().saturating_mul(self.cols());
        let mut cells = SearchCells {
            generation,
            matches: Vec::new(),
            selected: Vec::new(),
        };
        if limit == 0 {
            return Some(cells);
        }
        if let Some(&span) = selected.and_then(|i| spans.get(i)) {
            self.push_runs(span, limit, &mut cells.selected);
        }
        let room = limit.saturating_sub(cells.selected.len());
        for &span in spans {
            if cells.matches.len() >= room {
                break;
            }
            self.push_runs(span, room, &mut cells.matches);
        }
        cells.matches.truncate(room);
        Some(cells)
    }
}
