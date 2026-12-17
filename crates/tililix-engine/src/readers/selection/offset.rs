//! Offset arithmetic of one grid row. A row of `cols` cells whose last cell is a spacer head
//! (a wide character that did not fit wrapped to the next row) adds one offset less than it has
//! cells, so the head shares the next row's first offset. Positions count cells of the unwrapped
//! line, which is why they are the same at every width.

use crate::storage::Wide;

/// Offsets a row adds to its line.
pub fn row_len(cols: u16, head: bool) -> u32 {
    u32::from(cols).saturating_sub(u32::from(head))
}

/// The offset of column `col` in a row starting at offset `start`; saturates, never decreases.
pub fn col_to_off(start: u32, col: u16) -> u32 {
    start.saturating_add(u32::from(col))
}

/// The column whose cell holds `off`, or `None` when `off` is before the row, past it, or the
/// offset of a trailing spacer head (that offset is the next row's first cell).
pub fn off_to_col(start: u32, cols: u16, head: bool, off: u32) -> Option<u16> {
    let d = off.checked_sub(start)?;
    if d >= row_len(cols, head) {
        return None;
    }
    u16::try_from(d).ok()
}

/// Widens columns `lo..=hi` of a row to whole wide characters: a range that starts on a
/// spacer tail takes the head to its left, one that ends on a wide head takes the tail to its
/// right. Columns past the row clamp to its last; `None` for a row without cells.
pub fn widen_cols(cols: u16, lo: u16, hi: u16, wide: impl Fn(u16) -> Wide) -> Option<(u16, u16)> {
    let last = cols.checked_sub(1)?;
    let (lo, hi) = (lo.min(last), hi.min(last));
    let lo = if wide(lo) == Wide::SpacerTail {
        lo.saturating_sub(1)
    } else {
        lo
    };
    let hi = if wide(hi) == Wide::Wide {
        hi.saturating_add(1).min(last)
    } else {
        hi
    };
    Some((lo, hi))
}
