//! Saturating coordinate helpers. Key mutation: `advance` returning `pending = end > limit` (off by one).

use crate::engine::coord::{advance, clamp, clamp_cursor, limit_of, room, sat_add, sat_sub};
use crate::storage::Size;

#[test]
fn saturating_helpers_never_wrap() {
    assert_eq!(sat_add(u16::MAX, 1), u16::MAX);
    assert_eq!(sat_sub(0, 1), 0);
    assert_eq!(room(5, 3), 0);
    assert_eq!(room(3, 5), 2);
}

#[test]
fn clamp_with_inverted_bounds_returns_the_low_bound() {
    assert_eq!(clamp(7, 5, 2), 5);
    assert_eq!(clamp(0, 2, 9), 2);
    assert_eq!(clamp(99, 2, 9), 9);
}

#[test]
fn advance_sets_pending_exactly_when_the_last_cell_is_filled() {
    // n cells starting at col; limit is the last usable column.
    assert_eq!(advance(0, 1, 9), (1, false));
    assert_eq!(advance(8, 1, 9), (9, false));
    assert_eq!(advance(9, 1, 9), (9, true), "mutation: end > limit");
    assert_eq!(advance(7, 3, 9), (9, true));
    assert_eq!(advance(0, u16::MAX, 9), (9, true));
}

#[test]
fn limit_is_the_margin_inside_it_and_the_edge_outside_it() {
    assert_eq!(limit_of(3, 5, 10), 5);
    assert_eq!(limit_of(6, 5, 10), 9);
    assert_eq!(limit_of(0, 0, 1), 0);
}

#[test]
fn clamp_cursor_keeps_the_cursor_inside_the_grid() {
    let size = Size { rows: 24, cols: 80 };
    assert_eq!(clamp_cursor(99, 999, size), (23, 79));
    assert_eq!(clamp_cursor(3, 4, size), (3, 4));
}
