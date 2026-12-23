//! The run encoder: the text of a stretch of cells that share one style, written with no per-cell bookkeeping.

use super::row::pad_wide;
use crate::storage::cell::{Cell, Wide};
use crate::unicode::is_lone_narrow;

/// Whether the content bits are one scalar that nothing can join ([`is_lone_narrow`]).
#[inline(always)] // reason: the per-cell loop's one test for a scalar past ASCII
fn lone(bits: u32) -> bool {
    char::from_u32(bits).is_some_and(is_lone_narrow)
}

/// What the open line has taken so far, kept in registers for a whole run and written back once.
#[derive(Clone, Copy, Debug)]
pub(super) struct Acc {
    pub cells: u32,
    pub ascii: bool,
    pub simple: bool,
}

/// A cell's style and OSC 133 mark as one number: a run is a maximal stretch of equal keys.
#[inline(always)] // reason: a few ALU ops on two cell fields, called inside the per-cell loops
pub(super) fn cell_key(cell: &Cell) -> u32 {
    u32::from(cell.style().get()).wrapping_shl(2)
        | u32::from(cell.flags().bits().wrapping_shr(3) & 3)
}

/// Whether the cell is the right half of a pair or a spacer head: it adds no text and no cell.
#[inline(always)] // reason: one compare of the two width bits, in the per-cell loops
fn is_spacer(cell: &Cell) -> bool {
    cell.flags().bits() & 2 != 0
}

/// The text of a cell that holds no cluster and may be wide with a degraded cluster: the cold half of the
/// per-cell loop, which mirrors `emit_cell` for scalar and empty cells.
#[cold]
#[inline(never)] // reason: rare shapes (a degraded wide cell, a lone surrogate) must not bloat the hot loop
fn emit_rare(out: &mut Vec<u8>, cell: &Cell, refused: bool, acc: &mut Acc) {
    let two = cell.wide() == Wide::Wide;
    acc.cells = acc.cells.wrapping_add(if two { 2 } else { 1 });
    match cell.scalar() {
        Some(c) => {
            let c = if c.is_control() { ' ' } else { c };
            let mut buf = [0_u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            if two && refused {
                pad_wide(out, c);
            }
            acc.ascii &= c.is_ascii();
            acc.simple &= !two && cell.scalar().is_some_and(is_lone_narrow);
        }
        None => {
            out.push(b' ');
            if two && refused {
                out.push(b' ');
            }
            acc.simple &= !two;
        }
    }
}

/// Appends the text of the leading cells of `cells` and returns how many it took.
///
/// It stops at the first cluster cell, whatever `KEYED`, and, when `KEYED`, at the first cell whose key differs
/// from `key`; spacers are taken whatever their key. With `KEYED` off the caller vouches that every cell has
/// key `key` (a default-style `PLAIN_TEXT` row). `acc` carries the line's
/// cell count and flags in and out. The caller has reserved four bytes per cell in `out`.
pub(super) fn encode_cells<const KEYED: bool>(
    out: &mut Vec<u8>,
    cells: &[Cell],
    key: u32,
    refused: bool,
    acc: &mut Acc,
) -> usize {
    let (mut count, mut ascii, mut simple) = (acc.cells, acc.ascii, acc.simple);
    let mut at = 0_usize;
    while let Some(cell) = cells.get(at) {
        let bits = cell.content().bits();
        let width = cell.flags().bits() & 3;
        if width == 0 && bits < 0x80 && (!KEYED || cell_key(cell) == key) {
            // The common cell: one narrow ASCII scalar, or empty.
            let low = bits as u8;
            let control = (low < 0x20) | (low == 0x7F);
            out.push(if control { b' ' } else { low });
            count = count.wrapping_add(1);
            simple &= !control | (low == 0);
            at = at.wrapping_add(1);
            continue;
        }
        if is_spacer(cell) {
            at = at.wrapping_add(1);
            continue;
        }
        if bits & 0x8000_0000 != 0 || (KEYED && cell_key(cell) != key) {
            break;
        }
        at = at.wrapping_add(1);
        let two = cell.wide() == Wide::Wide;
        if (two && refused) || bits < 0x80 || (0xD800..0xE000).contains(&bits) || bits >= 0x11_0000
        {
            // A wide cell with a degraded cluster, a wide ASCII cell, a lone surrogate or a value past the last scalar.
            let mut state = Acc {
                cells: count,
                ascii,
                simple,
            };
            emit_rare(out, cell, refused, &mut state);
            (count, ascii, simple) = (state.cells, state.ascii, state.simple);
            continue;
        }
        count = count.wrapping_add(1_u32.wrapping_add(u32::from(two)));
        if bits < 0xA0 {
            // A C1 control is stored as a blank.
            out.push(b' ');
            simple = false;
        } else if bits < 0x800 {
            out.extend_from_slice(&[0xC0 | (bits >> 6) as u8, 0x80 | (bits & 0x3F) as u8]);
            ascii = false;
            simple &= !two && lone(bits);
        } else if bits < 0x1_0000 {
            out.extend_from_slice(&[
                0xE0 | (bits >> 12) as u8,
                0x80 | ((bits >> 6) & 0x3F) as u8,
                0x80 | (bits & 0x3F) as u8,
            ]);
            ascii = false;
            simple &= !two && lone(bits);
        } else {
            out.extend_from_slice(&[
                0xF0 | (bits >> 18) as u8,
                0x80 | ((bits >> 12) & 0x3F) as u8,
                0x80 | ((bits >> 6) & 0x3F) as u8,
                0x80 | (bits & 0x3F) as u8,
            ]);
            ascii = false;
            simple &= !two && lone(bits);
        }
    }
    *acc = Acc {
        cells: count,
        ascii,
        simple,
    };
    work_add!(encoder_cells, u64::try_from(at).unwrap_or(u64::MAX));
    at
}

/// Appends the text of narrow cells with no cluster and no spacer (`or` is the OR of their content bits, below
/// the cluster tag): ASCII in one vectorisable pass, anything else cell by cell. Takes every cell.
pub(super) fn encode_narrow(out: &mut Vec<u8>, cells: &[Cell], or: u32, acc: &mut Acc) {
    if or < 0x80 {
        out.reserve(cells.len());
        let printable = cells.iter().fold(true, |ok, cell| {
            let low = (cell.content().bits() & 0x7F) as u8;
            ok & !((low.wrapping_sub(1) < 0x1F) | (low == 0x7F))
        });
        out.extend(cells.iter().map(|cell| {
            let low = (cell.content().bits() & 0x7F) as u8;
            if (low < 0x20) | (low == 0x7F) {
                b' '
            } else {
                low
            }
        }));
        acc.cells = acc
            .cells
            .wrapping_add(u32::try_from(cells.len()).unwrap_or(u32::MAX));
        acc.simple &= printable;
        work_add!(
            encoder_cells,
            u64::try_from(cells.len()).unwrap_or(u64::MAX)
        );
    } else {
        out.reserve(cells.len().saturating_mul(4));
        let taken = encode_cells::<false>(out, cells, 0, false, acc);
        debug_assert_eq!(
            taken,
            cells.len(),
            "a narrow row holds no cluster or spacer"
        );
    }
}

/// OR of the content bits of `cells`: bit 31 set means a cluster is among them.
pub(super) fn content_or(cells: &[Cell]) -> u32 {
    cells.iter().fold(0, |or, cell| or | cell.content().bits())
}

#[cfg(test)]
mod tests {
    use crate::storage::{
        work, CellAttrs, Fill, Region, Screen, ScreenKey, Size, StyleId, TableBudgets, Tables,
    };

    const COLS: u16 = 64;
    const ROWS: u16 = 8;

    /// Freezes `rows` rows built by `fill` and returns the cells the run encoder looked at.
    fn encoder_cells(fill: impl Fn(&mut Screen, &mut Tables, u16)) -> u64 {
        let mut s = Screen::new(
            ScreenKey::Primary,
            Size {
                rows: ROWS,
                cols: COLS,
            },
        )
        .unwrap();
        let mut t = Tables::new(TableBudgets::default(), 3);
        for r in 0..ROWS {
            fill(&mut s, &mut t, r);
        }
        work::reset();
        let full = Region::full(s.size());
        s.scroll_up(&t, full, ROWS, Fill::BLANK);
        s.settle(&t);
        work::take().encoder_cells
    }

    /// Catches: a run loop that restarts from the row's first cell after a cluster (quadratic work).
    #[test]
    fn alternating_clusters_and_scalars_cost_at_most_the_row() {
        let looked = encoder_cells(|s, t, r| {
            for col in (0..COLS).step_by(2) {
                let _ = s.grid_mut().put_cluster(
                    t,
                    r,
                    col,
                    "e\u{301}",
                    1,
                    StyleId::DEFAULT,
                    CellAttrs::NONE,
                );
                let _ = s
                    .grid_mut()
                    .put(r, col + 1, 'a', 1, StyleId::DEFAULT, CellAttrs::NONE);
            }
        });
        assert!(looked <= u64::from(ROWS) * u64::from(COLS), "{looked}");
    }

    /// Catches: a degraded 260-byte cluster re-scanned by every later run.
    #[test]
    fn a_row_of_long_clusters_costs_at_most_the_row() {
        let long = format!("e{}", "\u{301}".repeat(120));
        let looked = encoder_cells(|s, t, r| {
            for col in 0..COLS {
                let _ = s.grid_mut().put_cluster(
                    t,
                    r,
                    col,
                    &long,
                    1,
                    StyleId::DEFAULT,
                    CellAttrs::NONE,
                );
            }
        });
        assert!(looked <= u64::from(ROWS) * u64::from(COLS), "{looked}");
    }

    /// Catches: a key scan that re-reads the cells of each earlier run (quadratic in the runs of a row).
    #[test]
    fn a_row_changing_style_every_cell_costs_at_most_the_row() {
        let looked = encoder_cells(|s, t, r| {
            for col in 0..COLS {
                let st = t.intern_style(crate::storage::Style {
                    fg: crate::storage::Color::Palette(u8::try_from(col % 200).unwrap_or(1)),
                    ..crate::storage::Style::default()
                });
                let _ = s.grid_mut().put(r, col, 'é', 1, st, CellAttrs::NONE);
            }
        });
        assert!(looked <= u64::from(ROWS) * u64::from(COLS), "{looked}");
        assert!(looked > 0, "the encoder ran");
    }
}
