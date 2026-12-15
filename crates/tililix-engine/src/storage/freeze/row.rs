//! Cell-level rules of the freezer: what a cell becomes in text, and which blanks trim away.

use crate::storage::cell::{Cell, Semantic, Wide};
use crate::storage::style::StyleId;
use crate::storage::tables::Tables;

/// Whether the cell may be dropped from the end of a hard line: a default-style, unmarked
/// blank (empty or a space). A spacer head is a blank; a spacer tail belongs to its wide cell.
pub(super) fn trimmable(cell: &Cell) -> bool {
    cell.style() == StyleId::DEFAULT
        && cell.semantic() == Semantic::None
        && match cell.wide() {
            Wide::Narrow => {
                cell.cluster_index().is_none() && cell.scalar().is_none_or(|c| c == ' ')
            }
            Wide::SpacerHead => true,
            Wide::Wide | Wide::SpacerTail => false,
        }
}

/// Index after the last cell that must be kept; cells from `extent` on are known blank.
pub(super) fn keep_end(cells: &[Cell], extent: u16) -> usize {
    let mut end = cells.len().min(usize::from(extent));
    while end > 0 && cells.get(end.saturating_sub(1)).is_some_and(trimmable) {
        end = end.saturating_sub(1);
    }
    end
}

/// What one cell added to the line text.
#[derive(Clone, Copy, Debug)]
pub(super) struct Emitted {
    /// Cells the cell adds to the unwrapped line (0 for a spacer).
    pub cells: u32,
    /// Every emitted byte is ASCII.
    pub ascii: bool,
    /// The cell is one narrow simple-width scalar.
    pub simple: bool,
}

fn push_scalar(out: &mut Vec<u8>, c: char) -> bool {
    if c.is_ascii() {
        out.push(if c.is_ascii_control() {
            b' '
        } else {
            u8::try_from(c).unwrap_or(b' ')
        });
        return true;
    }
    let c = if c.is_control() { ' ' } else { c };
    let mut buf = [0_u8; 4];
    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    c.is_ascii()
}

/// Appends the text of `cell` to `out`: controls and empty or dead cells become a space,
/// a cluster is copied scalar by scalar, spacers add nothing.
pub(super) fn emit_cell(out: &mut Vec<u8>, cell: &Cell, tables: &Tables) -> Emitted {
    let width = match cell.wide() {
        Wide::SpacerTail | Wide::SpacerHead => {
            return Emitted {
                cells: 0,
                ascii: true,
                simple: true,
            }
        }
        Wide::Wide => 2,
        Wide::Narrow => 1,
    };
    let (ascii, simple) = if let Some(c) = cell.scalar() {
        let a = push_scalar(out, c);
        let s = width == 1 && matches!(c, ' '..='~' | '\u{A0}'..='\u{FF}');
        (a, s)
    } else if let Some(index) = cell.cluster_index() {
        let text = tables.cluster(index);
        if text.is_empty() {
            out.push(b' ');
            (true, width == 1)
        } else {
            let mut ascii = true;
            for c in text.chars() {
                ascii &= push_scalar(out, c);
            }
            (ascii, false)
        }
    } else {
        out.push(b' ');
        (true, width == 1)
    };
    Emitted {
        cells: width,
        ascii,
        simple,
    }
}
