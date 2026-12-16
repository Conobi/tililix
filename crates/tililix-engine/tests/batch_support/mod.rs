#![allow(dead_code)]
//! Shared helpers of the batch tests.

use tililix_engine::storage::{
    CellAttrs, Fill, FrozenLine, Region, Screen, ScreenKey, Size, StyleId, TableBudgets, Tables,
};

pub const D: StyleId = StyleId::DEFAULT;
pub const NONE: CellAttrs = CellAttrs::NONE;

pub fn world(rows: u16, cols: u16) -> (Screen, Tables) {
    (
        Screen::new(ScreenKey::Primary, Size { rows, cols }).expect("screen"),
        Tables::new(TableBudgets::default(), 5),
    )
}

pub fn put(s: &mut Screen, row: u16, text: &str) {
    s.grid_mut().put_ascii(row, 0, text.as_bytes(), D, NONE);
}

pub fn scroll(s: &mut Screen, t: &Tables, n: u16) {
    let full = Region::full(s.size());
    s.scroll_up(t, full, n, Fill::BLANK);
}

/// Every stored line, oldest first (sealed, staged and encoded alike).
pub fn lines(s: &Screen) -> Vec<FrozenLine> {
    let f = s.frozen();
    let mut out = Vec::new();
    let mut id = f.first_line();
    while id < f.frozen_end() {
        out.push(f.line(id).expect("in range").expect("decodes"));
        id = id.saturating_add(1);
    }
    out
}
