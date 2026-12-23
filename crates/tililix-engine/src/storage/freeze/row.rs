//! Cell-level rules of the freezer: what a cell becomes in text, and which blanks trim away.

use crate::storage::cell::{Cell, Semantic, Wide};
use crate::storage::style::StyleId;
use crate::storage::tables::Tables;
use crate::unicode::is_lone_narrow;

/// Whether the cell may be dropped from the end of a hard line: a default-style, unmarked
/// blank (empty or a space), or any empty cell ([`Cell::is_empty`]), so that a blank with only
/// attributes does not make the line one cell longer when it is reflowed. A spacer head is a
/// blank; a spacer tail belongs to its wide cell.
pub(crate) fn trimmable(cell: &Cell, tables: &Tables) -> bool {
    // Visible text first (neither empty nor a space): where most scans stop, before any style or table read.
    if !matches!(cell.content().bits(), 0 | 0x20) && cell.wide() != Wide::SpacerHead {
        return false;
    }
    if cell.style() != StyleId::DEFAULT || cell.semantic() != Semantic::None {
        return cell.is_empty(tables);
    }
    match cell.wide() {
        Wide::Narrow | Wide::SpacerHead => true,
        Wide::Wide | Wide::SpacerTail => false,
    }
}

/// Index after the last cell that must be kept; cells from `extent` on are known blank.
pub(crate) fn keep_end(cells: &[Cell], extent: u16, tables: &Tables) -> usize {
    let mut end = cells.len().min(usize::from(extent));
    while end > 0
        && cells
            .get(end.saturating_sub(1))
            .is_some_and(|c| trimmable(c, tables))
    {
        end = end.saturating_sub(1);
    }
    end
}

/// What one cell added to the line text.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Emitted {
    /// Cells the cell adds to the unwrapped line (0 for a spacer).
    pub cells: u32,
    /// Every emitted byte is ASCII.
    pub ascii: bool,
    /// The cell is one narrow scalar that nothing can join ([`is_lone_narrow`]).
    pub simple: bool,
}

/// After the scalar of a wide cell: a cluster the pool refused leaves its narrow first scalar in
/// the wide cell, and the blank keeps the text as wide as the cells the line counts. Ideographs
/// and Hangul, the bulk of wide text, skip the width lookup.
#[inline]
pub(super) fn pad_wide(out: &mut Vec<u8>, c: char) {
    if !matches!(c, '\u{3400}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7A3}')
        && crate::unicode::print_width(u32::from(c)) < 2
    {
        out.push(b' ');
    }
}

pub(super) fn push_scalar(out: &mut Vec<u8>, c: char) -> bool {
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
/// a cluster is copied scalar by scalar, spacers add nothing. A wide cell always adds text two
/// cells wide, so a degraded cluster never leaves the line text narrower than its cell count.
pub(crate) fn emit_cell(out: &mut Vec<u8>, cell: &Cell, tables: &Tables) -> Emitted {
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
        if width == 2 && tables.clusters_refused() {
            pad_wide(out, c);
        }
        let s = width == 1 && is_lone_narrow(c);
        (a, s)
    } else if let Some(index) = cell.cluster_index() {
        let text = tables.cluster(index);
        if text.is_empty() {
            out.push(b' ');
            if width == 2 && tables.clusters_refused() {
                out.push(b' ');
            }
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
        if width == 2 && tables.clusters_refused() {
            out.push(b' ');
        }
        (true, width == 1)
    };
    Emitted {
        cells: width,
        ascii,
        simple,
    }
}

/// Appends the text of a `SIMPLE` span: a SIMPLE cell holds one printable ASCII scalar or nothing, so its low
/// byte is the character and zero is a blank.
pub(super) fn narrow_simple(span: &[Cell], out: &mut Vec<u8>) {
    let at = out.len();
    out.resize(at.saturating_add(span.len()), b' ');
    if let Some(dst) = out.get_mut(at..) {
        for (byte, cell) in dst.iter_mut().zip(span) {
            let low = u8::try_from(cell.content().bits() & 0xFF).unwrap_or(0);
            *byte = if low == 0 { b' ' } else { low };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::budget::TableBudgets;
    use crate::storage::cell::{CellFlags, Content};
    use crate::storage::style::{Color, Style};

    #[test]
    fn trimming_answers_as_the_style_first_rule_for_every_kind_of_cell() {
        let mut tables = Tables::new(TableBudgets::default(), 1);
        let mut styles = vec![StyleId::DEFAULT];
        for (fg, bg) in [
            (Color::Palette(1), Color::Default),
            (Color::Default, Color::Palette(4)),
        ] {
            styles.push(tables.intern_style(Style {
                fg,
                bg,
                ..Style::default()
            }));
        }
        let contents = [
            Content::EMPTY,
            Content::scalar(' '),
            Content::scalar('a'),
            Content::scalar('世'),
            Content::cluster(0).expect("index"),
            Content::cluster(0x20).expect("index"),
        ];
        let style_first = |c: &Cell| {
            if c.style() != StyleId::DEFAULT || c.semantic() != Semantic::None {
                return c.is_empty(&tables);
            }
            match c.wide() {
                Wide::Narrow => c.cluster_index().is_none() && c.scalar().is_none_or(|x| x == ' '),
                Wide::SpacerHead => true,
                Wide::Wide | Wide::SpacerTail => false,
            }
        };
        let marks = [
            Semantic::None,
            Semantic::Prompt,
            Semantic::Input,
            Semantic::Output,
        ];
        let wides = [Wide::Narrow, Wide::Wide, Wide::SpacerTail, Wide::SpacerHead];
        for content in contents {
            for style in &styles {
                for wide in wides {
                    for mark in marks {
                        let cell = Cell::new(content, *style, CellFlags::new(wide, mark, false));
                        assert_eq!(trimmable(&cell, &tables), style_first(&cell), "{cell:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn narrowing_maps_every_simple_cell() {
        let mut cells = vec![Cell::EMPTY];
        for b in 0x20_u8..=0x7E {
            cells.push(Cell::new(
                Content::scalar(char::from(b)),
                StyleId::DEFAULT,
                CellFlags::NONE,
            ));
        }
        let mut out = Vec::new();
        narrow_simple(&cells, &mut out);
        assert_eq!(out[0], b' ');
        assert!(out[1..].iter().copied().eq(0x20_u8..=0x7E));
    }
}
