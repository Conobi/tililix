//! The signatures the next plans call. A change here is a change of contract.

use std::ops::Range;

use tililix_engine::storage::{
    Cell, CellAttrs, ExtendResult, Fill, Gen, Grid, GridFault, LineId, LiveRow, MemoryUsage,
    NoRoom, Pos, PutOutcome, Region, RowFlags, RowKey, Screen, ScreenKey, ScreenSet, ScrollReport,
    Size, SizeError, Stats, StyleId, SweepOutcome, TableBudgets, Tables,
};

#[test]
fn the_grid_api() {
    let _: fn(Size) -> Result<Grid, SizeError> = Grid::new;
    let _: fn(&mut Grid, u16, u16, &[u8], StyleId, CellAttrs) -> u16 = Grid::put_ascii;
    let _: fn(&mut Grid, u16, u16, char, u8, StyleId, CellAttrs) -> PutOutcome = Grid::put;
    let _: fn(&mut Grid, &mut Tables, u16, u16, &str, u8, StyleId, CellAttrs) -> PutOutcome =
        Grid::put_cluster;
    let _: fn(&mut Grid, &mut Tables, u16, u16, char) -> ExtendResult = Grid::extend_cell;
    let _: fn(&mut Grid, u16, u16) -> Result<(), NoRoom> = Grid::widen_to_wide;
    let _: fn(&mut Grid, u16, u16) = Grid::narrow_to_narrow;
    let _: fn(&mut Grid, u16) = Grid::set_spacer_head;
    let _: fn(&mut Grid, u16, Range<u16>, Fill) = Grid::erase_cells;
    let _: fn(&mut Grid, Range<u16>, Fill) = Grid::erase_rows;
    let _: fn(&mut Grid, u16, u16, u16, u16, Fill) = Grid::insert_cells;
    let _: fn(&mut Grid, u16, u16, u16, u16, Fill) = Grid::delete_cells;
    let _: fn(&mut Grid, u16, RowFlags) = Grid::set_row_flags;
    let _: fn(&Grid, u16, u16) -> Cell = Grid::cell;
    let _: fn(&Grid, u16) -> &[Cell] = Grid::row_cells;
    let _: fn(&Grid, u16) -> RowFlags = Grid::row_flags;
    let _: fn(&Grid, u16) -> Option<LiveRow<'_>> = Grid::live_row;
    let _: for<'t> fn(&'t Tables, &Cell) -> &'t str = Grid::cluster;
    let _: fn(&Grid, &Tables) -> Result<(), GridFault> = Grid::validate;
    let _: fn(&Grid) -> u64 = Grid::live_epoch;
    let _: fn(&Grid, u16) -> Option<u16> = Grid::slot_of_row;
    let _: fn(&Grid, u16) -> Option<u16> = Grid::row_of_slot;
}

#[test]
fn the_screen_api() {
    let _: fn(ScreenKey, Size) -> Result<Screen, SizeError> = Screen::new;
    let _: fn(&mut Screen, &Tables, Region, u16, Fill) -> ScrollReport = Screen::scroll_up;
    let _: fn(&mut Screen, Region, u16, Fill) -> ScrollReport = Screen::scroll_down;
    let _: fn(&mut Screen, u16, u16, Region, Fill) -> ScrollReport = Screen::insert_lines;
    let _: fn(&mut Screen, u16, u16, Region, Fill) -> ScrollReport = Screen::delete_lines;
    let _: fn(&mut Screen, &Tables) -> ScrollReport = Screen::clear_screen_into_history;
    let _: fn(&Screen, &mut Vec<RowKey>) = Screen::live_keys;
    let _: fn(&Screen, u16, u16) -> Option<Pos> = Screen::pos_of_cell;
    let _: fn(&mut Screen) -> Gen = Screen::begin_capture;
    let _: fn(&Screen) -> u64 = Screen::layout_gen;
    let _: fn(&Screen) -> u64 = Screen::live_epoch;
    let _: fn(&Screen) -> LineId = Screen::first_live_line;
    let _: fn(&Screen, usize) -> Option<LiveRow<'_>> = Screen::pending_row;
    let _: fn(&Screen) -> &Grid = Screen::grid;
    let _: fn(&mut Screen) -> &mut Grid = Screen::grid_mut;
    let _: fn(&mut Screen, bool) = Screen::set_history;
}

#[test]
fn the_screen_set_api() {
    let _: fn(Size, TableBudgets, u64) -> Result<ScreenSet, SizeError> = ScreenSet::new;
    let _: fn(&ScreenSet) -> ScreenKey = ScreenSet::active_key;
    let _: fn(&ScreenSet, ScreenKey) -> &Screen = ScreenSet::get;
    let _: fn(&mut ScreenSet, ScreenKey) -> &mut Screen = ScreenSet::get_mut;
    let _: fn(&mut ScreenSet, ScreenKey) = ScreenSet::switch_to;
    let _: fn(&mut ScreenSet) -> (&mut Screen, &mut Tables) = ScreenSet::split_active;
    let _: fn(&ScreenSet) -> &Tables = ScreenSet::tables;
    let _: fn(&mut ScreenSet) -> SweepOutcome = ScreenSet::sweep;
    let _: fn(&ScreenSet) -> MemoryUsage = ScreenSet::usage;
    let _: fn(&ScreenSet) -> Stats = ScreenSet::stats;
}
