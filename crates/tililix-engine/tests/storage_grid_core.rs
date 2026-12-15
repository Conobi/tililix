//! Construction, reads and the invariant check of a fresh grid.

use tililix_engine::storage::{
    Cell, Grid, RowFlags, Size, SizeError, StyleId, TableBudgets, Tables,
};

fn grid(rows: u16, cols: u16) -> Grid {
    Grid::new(Size { rows, cols }).expect("small grid")
}

#[test]
fn a_new_grid_is_blank_and_valid() {
    let g = grid(4, 6);
    assert_eq!(g.size(), Size { rows: 4, cols: 6 });
    let tables = Tables::new(TableBudgets::default(), 1);
    assert_eq!(g.validate(&tables), Ok(()));
    let mut uids = Vec::new();
    for r in 0..4 {
        assert_eq!(g.row_cells(r).len(), 6);
        assert!(g.row_cells(r).iter().all(|c| *c == Cell::EMPTY));
        let row = g.live_row(r).expect("row");
        assert!(row.flags.simple(), "a new row is a blank SIMPLE row");
        assert!(!row.flags.wrap() && !row.flags.styled() && !row.flags.grapheme());
        assert_eq!(row.changed_at, 1, "created rows carry the first stamp");
        assert_eq!(g.row_extent(r), 0);
        assert_eq!(g.row_text_style(r), StyleId::DEFAULT);
        uids.push(row.uid.get());
    }
    assert_eq!(
        uids,
        vec![1, 2, 3, 4],
        "uids count up from 1 in screen order"
    );
    assert_eq!(g.live_epoch(), 0);
}

#[test]
fn a_zero_size_is_raised_to_one_and_a_huge_one_is_refused_before_allocating() {
    let g = Grid::new(Size { rows: 0, cols: 0 }).expect("clamped");
    assert_eq!(g.size(), Size { rows: 1, cols: 1 });
    assert!(matches!(
        Grid::new(Size {
            rows: u16::MAX,
            cols: u16::MAX
        }),
        Err(SizeError::TooLarge)
    ));
}

#[test]
fn reads_outside_the_grid_are_empty_and_never_panic() {
    let g = grid(2, 3);
    assert_eq!(g.cell(9, 0), Cell::EMPTY);
    assert_eq!(g.cell(0, 9), Cell::EMPTY);
    assert!(g.row_cells(2).is_empty());
    assert_eq!(g.row_flags(2), RowFlags::EMPTY);
    assert!(g.live_row(2).is_none());
    assert_eq!(g.row_extent(2), 0);
    assert_eq!(g.slot_of_row(2), None);
    assert_eq!(g.row_of_slot(2), None);
}

#[test]
fn the_slot_table_starts_as_the_identity() {
    let g = grid(3, 2);
    for r in 0..3 {
        assert_eq!(g.slot_of_row(r), Some(r));
        assert_eq!(g.row_of_slot(r), Some(r));
    }
}

#[test]
fn footprint_counts_every_row_object_once() {
    let g = grid(4, 6);
    assert_eq!(g.footprint_bytes(), 4 * 6 * 8);
}

#[test]
fn a_grid_moves_between_threads() {
    fn is_send<T: Send>() {}
    is_send::<Grid>();
}
