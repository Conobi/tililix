//! Saturating coordinate helpers: the arithmetic every cursor rule shares.

use crate::storage::Size;

/// `a + b`, stopping at `u16::MAX`.
#[must_use]
pub(crate) const fn sat_add(a: u16, b: u16) -> u16 {
    a.saturating_add(b)
}

/// `a - b`, stopping at zero.
#[must_use]
pub(crate) const fn sat_sub(a: u16, b: u16) -> u16 {
    a.saturating_sub(b)
}

/// `v` limited to `lo..=hi`; an inverted range returns `lo`, never panics.
#[must_use]
pub(crate) const fn clamp(v: u16, lo: u16, hi: u16) -> u16 {
    if hi < lo {
        return lo;
    }
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// Columns between `from` and `limit`, zero when `from` is past it.
#[must_use]
#[allow(dead_code)] // read by tests and the harness rig only
pub(crate) const fn room(from: u16, limit: u16) -> u16 {
    limit.saturating_sub(from)
}

/// Cursor after writing `n >= 1` cells from `col` with `limit` the last usable column.
///
/// Pending wrap is set exactly when the last cell of the line was filled; the cursor then
/// stays on it.
#[must_use]
pub(crate) const fn advance(col: u16, n: u16, limit: u16) -> (u16, bool) {
    let end = col.saturating_add(n.saturating_sub(1));
    if end >= limit {
        (limit, true)
    } else {
        (end.saturating_add(1), false)
    }
}

/// The last column the cursor may reach rightwards: the margin inside it, the edge outside it.
#[must_use]
pub(crate) const fn limit_of(col: u16, right: u16, cols: u16) -> u16 {
    if col <= right {
        right
    } else {
        cols.saturating_sub(1)
    }
}

/// `(row, col)` clamped into the grid.
#[must_use]
pub(crate) const fn clamp_cursor(row: u16, col: u16, size: Size) -> (u16, u16) {
    (
        clamp(row, 0, size.rows.saturating_sub(1)),
        clamp(col, 0, size.cols.saturating_sub(1)),
    )
}
