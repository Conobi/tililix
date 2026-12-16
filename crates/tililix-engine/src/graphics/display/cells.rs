//! Mapping anchors to live cells.

use crate::graphics::placement::PlacementKey;
use crate::graphics::store::port::{Anchor, ScreenPort};
use crate::graphics::store::rules::last_true;
use crate::graphics::store::ImageStore;
use crate::storage::Pos;

/// A fixed placement on the live rows and the cell it starts at.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Live {
    pub key: PlacementKey,
    pub anchor: Anchor,
    pub row: u16,
    pub col: u16,
}

/// The live cell of `pos`: the last row that starts at or before it, and the offset into that row.
pub(crate) fn cell_of(scr: &mut dyn ScreenPort, rows: u16, pos: Pos) -> (u16, u16) {
    let row = last_true(rows, |r| scr.pos_of_cell(r, 0) <= pos).unwrap_or(0);
    let col = pos.off.saturating_sub(scr.pos_of_cell(row, 0).off);
    (row, u16::try_from(col).unwrap_or(u16::MAX))
}

/// Every fixed placement whose anchor is on a live row in `within`, in row order.
pub(crate) fn live_fixed_in(
    store: &ImageStore,
    scr: &mut dyn ScreenPort,
    within: std::ops::Range<u16>,
) -> Vec<Live> {
    let rows = scr.size().rows;
    let mut out = Vec::new();
    for (anchor, pos) in scr.anchors_in_rows(within) {
        let Some(key) = store.index.owner_of(anchor) else {
            continue;
        };
        let (row, col) = cell_of(scr, rows, pos);
        out.push(Live {
            key,
            anchor,
            row,
            col,
        });
    }
    out
}
