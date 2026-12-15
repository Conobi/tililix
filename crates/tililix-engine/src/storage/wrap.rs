//! Width arithmetic over stored line text: how many rows a line needs at a width, where each
//! cluster lands, and the byte/cell offsets that connect them. Pure functions over
//! `unicode::clusters`; no storage types, so the Kani harnesses see only integers.

use crate::unicode::{clusters, ClusterLimits, Clusters, WidthMode};

use super::budget::{MAX_CLUSTER_BYTES, MAX_CLUSTER_SCALARS};

/// The cluster limits every stored line was printed with.
pub const CLUSTER_LIMITS: ClusterLimits = ClusterLimits {
    max_scalars: MAX_CLUSTER_SCALARS,
    max_bytes: MAX_CLUSTER_BYTES,
};

/// Rows a line of `cells` cells needs at `width` columns; an empty line still takes one row,
/// and width 0 counts as 1.
pub fn rows_for(cells: u32, width: u16) -> u32 {
    let w = u32::from(width.max(1));
    cells.div_ceil(w).max(1)
}

/// Row and column of cell offset `off` in a line wrapped at `width`.
pub fn row_col_of(off: u32, width: u16) -> (u32, u16) {
    let w = u32::from(width.max(1));
    let row = off.checked_div(w).unwrap_or(0);
    let col = off.checked_rem(w).unwrap_or(0);
    (row, u16::try_from(col).unwrap_or(0))
}

/// Cell offset of `(row, col)` at `width`; saturates at `u32::MAX`.
pub fn cell_of(row: u32, col: u16, width: u16) -> u32 {
    row.saturating_mul(u32::from(width.max(1)))
        .saturating_add(u32::from(col))
}

/// Where the next cluster would start: the current row and the first free column.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct PlaceState {
    /// Row of the next free cell.
    pub row: u32,
    /// Column of the next free cell; equals the width when the row is full.
    pub col: u16,
}

/// Where one cluster landed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Placed {
    /// Row of the cluster's first cell.
    pub row: u32,
    /// Column of the cluster's first cell.
    pub col: u16,
    /// A wide cluster wider than the whole row, drawn clipped in its one column.
    pub clipped: bool,
    /// A spacer head was left at the end of the previous row (the cluster is wide and
    /// would have straddled the edge).
    pub head: bool,
}

/// Places one cluster of `cells` (1 or 2) cells: wrap first when the row is full, or when a
/// wide cluster would straddle the edge (leaving a spacer head). Returns the placement and
/// the state after it.
pub fn place_step(state: PlaceState, cells: u8, width: u16) -> (Placed, PlaceState) {
    let width = width.max(1);
    let w = u16::from(cells.clamp(1, 2));
    let (mut row, mut col, mut head) = (state.row, state.col, false);
    if col >= width {
        row = row.saturating_add(1);
        col = 0;
    } else if col > 0 && col.saturating_add(w) > width {
        row = row.saturating_add(1);
        col = 0;
        head = true;
    }
    let clipped = w > width;
    let next = PlaceState {
        row,
        col: col.saturating_add(w).min(width),
    };
    (
        Placed {
            row,
            col,
            clipped,
            head,
        },
        next,
    )
}

/// One cluster with its place in the source text and in the wrapped layout.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Segment<'a> {
    /// The cluster text.
    pub text: &'a str,
    /// Byte offset of `text` in the source string.
    pub byte: u32,
    /// Cell offset of the cluster in the unwrapped line.
    pub cell: u32,
    /// Cells the cluster occupies (1 or 2).
    pub cells: u8,
    /// Where it lands at the iterator's width.
    pub at: Placed,
}

/// A resumable position in a [`Wrapped`] scan; always at a cluster boundary.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct WrapCursor {
    /// Byte offset of the next cluster.
    pub byte: u32,
    /// Cell offset of the next cluster.
    pub cell: u32,
    /// Placement state after the previous cluster.
    pub state: PlaceState,
}

/// Clusters of `text` with their wrapped positions at one width.
pub struct Wrapped<'a> {
    text: &'a str,
    inner: Clusters<'a>,
    width: u16,
    cursor: WrapCursor,
}

impl<'a> Wrapped<'a> {
    /// Starts at the beginning of `text`.
    pub fn new(text: &'a str, mode: WidthMode, width: u16) -> Wrapped<'a> {
        Wrapped {
            text,
            inner: clusters(text, mode, CLUSTER_LIMITS),
            width,
            cursor: WrapCursor::default(),
        }
    }

    /// Continues from `cursor`, which must come from [`Wrapped::cursor`] on the same text
    /// and mode (a cursor in the middle of a cluster yields a different clustering, never a
    /// panic: an out-of-range or non-boundary byte starts at the end of the text).
    pub fn resume(text: &'a str, mode: WidthMode, width: u16, cursor: WrapCursor) -> Wrapped<'a> {
        let tail = text.get(cursor.byte as usize..).unwrap_or("");
        Wrapped {
            text,
            inner: clusters(tail, mode, CLUSTER_LIMITS),
            width,
            cursor,
        }
    }

    /// The position after the last cluster returned.
    pub fn cursor(&self) -> WrapCursor {
        self.cursor
    }
}

impl<'a> Iterator for Wrapped<'a> {
    type Item = Segment<'a>;

    fn next(&mut self) -> Option<Segment<'a>> {
        let (cluster, w) = self.inner.next()?;
        // The cluster is a sub-slice of `self.text`, so the pointer difference is its exact
        // offset, also across scalars the clusterer dropped between two clusters.
        let base = self.text.as_ptr() as usize;
        let start = (cluster.as_ptr() as usize).saturating_sub(base);
        let cells = w.clamp(1, 2);
        let (at, state) = place_step(self.cursor.state, cells, self.width);
        let seg = Segment {
            text: cluster,
            byte: u32::try_from(start).unwrap_or(u32::MAX),
            cell: self.cursor.cell,
            cells,
            at,
        };
        self.cursor = WrapCursor {
            byte: u32::try_from(start.saturating_add(cluster.len())).unwrap_or(u32::MAX),
            cell: self.cursor.cell.saturating_add(u32::from(cells)),
            state,
        };
        Some(seg)
    }
}

/// Rows `text` needs at `width` (at least 1).
pub fn rows_of_text(text: &str, mode: WidthMode, width: u16) -> u32 {
    let mut state = PlaceState::default();
    for (_, w) in clusters(text, mode, CLUSTER_LIMITS) {
        state = place_step(state, w.clamp(1, 2), width).1;
    }
    state.row.saturating_add(1)
}

/// Cell offset of the cluster starting at byte `byte`, or `None` inside a cluster or past the end.
pub fn locate_byte(text: &str, mode: WidthMode, byte: u32) -> Option<u32> {
    Wrapped::new(text, mode, u16::MAX)
        .find(|s| s.byte >= byte)
        .and_then(|s| (s.byte == byte).then_some(s.cell))
        .or_else(|| {
            let end = u32::try_from(text.len()).ok()?;
            (byte == end).then(|| {
                let mut w = Wrapped::new(text, mode, u16::MAX);
                for _ in w.by_ref() {}
                w.cursor().cell
            })
        })
}

/// Byte offset of the cluster starting at cell `cell`, or `None` inside a wide cluster or past the end.
pub fn byte_of_cell(text: &str, mode: WidthMode, cell: u32) -> Option<u32> {
    Wrapped::new(text, mode, u16::MAX)
        .find(|s| s.cell >= cell)
        .and_then(|s| (s.cell == cell).then_some(s.byte))
}

#[cfg(kani)]
#[path = "../../kani/storage_wrap.rs"]
mod proofs;
