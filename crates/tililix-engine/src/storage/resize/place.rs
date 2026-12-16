//! Pure placement of one logical line's cells into rows of a given width.

use crate::storage::cell::{Cell, Wide};

/// One placed row: exactly `width` cells (padded with `Cell::EMPTY`) and its wrap flags.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PlacedRow {
    /// The row's cells.
    pub cells: Vec<Cell>,
    /// The line continues on the next row.
    pub wrap: bool,
    /// The row continues the previous one.
    pub continuation: bool,
    /// Index into the input of the row's first cell (for cursor mapping).
    pub start: usize,
}

/// Places `cells` into rows of `width` columns. A wide cell that would straddle the edge leaves
/// a spacer head and moves down; at width 1 it is narrowed (its spacer tail dropped). Always
/// returns at least one row. Allocation is `rows * width` cells, the output the caller asked for.
pub fn place_cells(cells: &[Cell], width: u16) -> Vec<PlacedRow> {
    let w = usize::from(width.max(1));
    let mut rows: Vec<PlacedRow> = Vec::new();
    let mut cur: Vec<Cell> = Vec::with_capacity(w);
    let mut start = 0_usize;
    let mut i = 0_usize;
    while let Some(&c) = cells.get(i) {
        let step = if c.wide() == Wide::Wide { 2 } else { 1 };
        let cell = if w == 1 && step == 2 { c.narrowed() } else { c };
        let need = if w == 1 { 1 } else { step };
        if cur.len().saturating_add(need) > w {
            if need == 2 && cur.len() < w {
                cur.push(Cell::spacer_head(c.style()));
            }
            cur.resize(w, Cell::EMPTY);
            rows.push(PlacedRow {
                cells: std::mem::take(&mut cur),
                wrap: true,
                continuation: !rows.is_empty(),
                start,
            });
            start = i;
            cur = Vec::with_capacity(w);
        }
        cur.push(cell);
        if need == 2 {
            if let Some(&t) = cells.get(i.saturating_add(1)) {
                cur.push(t);
            }
        }
        i = i.saturating_add(step);
    }
    cur.resize(w, Cell::EMPTY);
    rows.push(PlacedRow {
        cells: cur,
        wrap: false,
        continuation: !rows.is_empty(),
        start,
    });
    rows
}
