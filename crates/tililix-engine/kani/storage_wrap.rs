//! Kani proofs for the width arithmetic. Run in a batch by `scripts/kani-check.sh`; compiled
//! only under `cfg(kani)`, through `storage::wrap`. Each harness states its bounds and why they
//! suffice.
#![allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

use super::*;

/// `rows_for` is at least 1 and monotone in the cell count, whatever the width (0 included).
///
/// Property: rows-for-bounds. Bounds: none, `cells` and `more` are full `u32`, `width` is a full
/// `u16`; the function has no loop, so there is no bound to justify.
#[kani::proof]
fn wrap_rows_for_monotone() {
    let cells: u32 = kani::any();
    let more: u32 = kani::any_where(|m: &u32| *m >= cells);
    let width: u16 = kani::any();
    let rows = rows_for(cells, width);
    assert!(rows >= 1);
    assert!(rows_for(more, width) >= rows);
    kani::cover!(width == 0, "width zero");
    kani::cover!(cells == 0, "an empty line takes one row");
    kani::cover!(rows > 1, "a wrapped line");
    kani::cover!(more > cells, "a strictly longer line");
    kani::cover!();
}

/// A wider terminal never needs more rows for the same cells.
///
/// Property: rows-for-bounds. Bounds: as `wrap_rows_for_monotone`.
#[kani::proof]
fn wrap_rows_for_antitone() {
    let cells: u32 = kani::any();
    let width: u16 = kani::any();
    let wider: u16 = kani::any_where(|w: &u16| *w >= width);
    assert!(rows_for(cells, wider) <= rows_for(cells, width));
    kani::cover!(wider > width, "strictly wider");
    kani::cover!(width == 0 && wider == 1, "zero counts as one");
    kani::cover!(rows_for(cells, wider) == 1, "everything fits one row");
    kani::cover!();
}

/// `cell_of` inverts `row_col_of` and the column is inside the row.
///
/// Property: cell-round-trip. Bounds: full `u32` offset, full `u16` width, no loop.
#[kani::proof]
fn wrap_cell_round_trip() {
    let off: u32 = kani::any();
    let width: u16 = kani::any();
    let (row, col) = row_col_of(off, width);
    assert!(u32::from(col) < u32::from(width.max(1)));
    assert_eq!(cell_of(row, col, width), off);
    kani::cover!(width == 0, "width zero");
    kani::cover!(off == 0, "the first cell");
    kani::cover!(
        width > 0 && off % u32::from(width) == 0 && off > 0,
        "a row boundary"
    );
    kani::cover!(off == u32::MAX, "the largest offset");
    kani::cover!();
}

/// Initially: the default state satisfies the placement invariant and the first cluster lands
/// at the origin without a spacer head.
///
/// Property: placement-invariant (initial half of the invariant pair). Bounds: full `u16` width and a
/// cluster of 1 or 2 cells; no loop.
#[kani::proof]
fn wrap_place_inv_initial() {
    let width: u16 = kani::any();
    let wide: bool = kani::any();
    let state = PlaceState::default();
    assert!(state.col <= width.max(1));
    let (placed, next) = place_step(state, if wide { 2 } else { 1 }, width);
    assert_eq!((placed.row, placed.col, placed.head), (0, 0, false));
    assert!(next.col <= width.max(1));
    kani::cover!(wide && width == 1, "a wide cluster clipped in one column");
    kani::cover!(wide && width == 2, "a wide cluster fills a two-column row");
    kani::cover!(!wide, "a narrow cluster");
    kani::cover!();
}

/// One step: from any state satisfying `col <= width.max(1)` the invariant holds again, the
/// row advances by at most one, a wide cluster is never split when the width is at least 2,
/// `head` is set exactly when a wide cluster starts on the last column of a row at least 2 wide,
/// and a row never holds more than `max(width, 2)` cells.
///
/// Property: placement-invariant (step half of the invariant pair; induction over this step covers any
/// length). Bounds: `row` and `width` are full range, `col` is any
/// value the invariant allows; the step reads `(col, width, cells)` only, so one symbolic step
/// stands for every position in a line.
#[kani::proof]
fn wrap_place_inv_step() {
    let width: u16 = kani::any();
    let eff = width.max(1);
    let state = PlaceState {
        row: kani::any(),
        col: kani::any_where(|c: &u16| *c <= eff),
    };
    let wide: bool = kani::any();
    let cells: u8 = if wide { 2 } else { 1 };
    kani::cover!(
        state.col == eff && eff > 1,
        "the assumed invariant is satisfiable at a full row"
    );
    let (placed, next) = place_step(state, cells, width);
    assert!(next.col <= eff, "the invariant is kept");
    assert!(
        placed.row.wrapping_sub(state.row) <= 1,
        "at most one row per cluster"
    );
    assert!(placed.col < eff);
    assert!(u32::from(placed.col) + u32::from(cells) <= u32::from(eff.max(2)));
    if wide && eff >= 2 {
        assert!(
            u32::from(placed.col) + 2 <= u32::from(eff),
            "a wide cluster is never split"
        );
        assert!(!placed.clipped);
    }
    if wide && eff == 1 {
        assert!(placed.clipped);
    }
    assert_eq!(placed.head, wide && eff >= 2 && state.col == eff - 1);
    kani::cover!(placed.head, "a spacer head");
    kani::cover!(placed.clipped, "a clipped wide cluster");
    kani::cover!(state.col == eff && placed.col == 0, "a wrap on a full row");
    kani::cover!(
        wide && state.col == 0 && eff >= 2,
        "a wide cluster at column 0"
    );
    kani::cover!();
}

/// Over up to 6 clusters at widths 1 to 8 from the initial state, no row holds more than
/// `max(width, 2)` cells and the rows used never exceed the cluster count.
///
/// Property: placement-invariant (sequence smoke check; `wrap_place_inv_step` is the proof for every
/// position). Bounds: 6 clusters and width 8 visit every wrap phase for widths up to 8, and a
/// longer run repeats the same state-free transition.
#[kani::proof]
#[kani::unwind(8)]
fn wrap_place_run() {
    let width: u16 = kani::any_where(|w: &u16| (1..=8).contains(w));
    let mut state = PlaceState::default();
    let (mut row, mut held) = (0_u32, 0_u16);
    let (mut any_head, mut any_wrap, mut wraps) = (false, false, 0_u32);
    for _ in 0..6 {
        let wide: bool = kani::any();
        let cells: u8 = if wide { 2 } else { 1 };
        let (placed, next) = place_step(state, cells, width);
        if placed.row != row {
            any_wrap = true;
            wraps += 1;
            row = placed.row;
            held = 0;
        }
        held += u16::from(cells);
        assert!(held <= width.max(2), "no row exceeds max(width, 2) cells");
        any_head |= placed.head;
        state = next;
    }
    assert!(state.row <= 6);
    kani::cover!(any_head, "a spacer head occurs");
    kani::cover!(any_wrap, "a wrap occurs");
    kani::cover!(wraps >= 2, "several wraps");
    kani::cover!(!any_head && any_wrap, "wraps without a head");
    kani::cover!();
}
