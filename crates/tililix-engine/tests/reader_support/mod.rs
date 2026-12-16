//! Helpers the reader and anchor tests share, on top of `history_support`.
#![allow(dead_code, clippy::arithmetic_side_effects, clippy::indexing_slicing)]

#[allow(unused_imports)]
pub use crate::history_support::{id_at, Rig, D};
use tililix_engine::storage::{Anchor, AnchorState, HistoryBudget, Pos, Screen};

/// The logical position of the cell at (`row`, `col`) of the live grid.
pub fn at(s: &Screen, row: u16, col: u16) -> Pos {
    s.pos_of_cell(row, col).expect("a cell with a position")
}

/// Where `a` is, as a `Pos`, whatever way the anchor was kept (at or clamped).
pub fn pos_of(s: &Screen, a: Anchor) -> Pos {
    match s.anchor_pos(a) {
        AnchorState::At(p) | AnchorState::Clamped(p) => p,
        AnchorState::Dropped(r) => panic!("anchor dropped: {r:?}"),
    }
}

/// A budget that keeps at most `n` lines (the byte limits are the defaults').
pub fn budget_lines(n: u64) -> HistoryBudget {
    HistoryBudget::new(Some(n), 1 << 30, 1 << 20).expect("a valid budget")
}

/// The live cell whose position is `p`, if any.
pub fn find_cell(s: &Screen, p: Pos) -> Option<(u16, u16)> {
    let size = s.size();
    (0..size.rows)
        .flat_map(|r| (0..size.cols).map(move |c| (r, c)))
        .find(|&(r, c)| s.pos_of_cell(r, c) == Some(p))
}

use tililix_engine::storage::block::LineFlags;
use tililix_engine::storage::wrap::rows_of_text;
use tililix_engine::storage::{CellAttrs, FrozenLine, HistorySnapshot, LineId, WidthStep};
use tililix_engine::unicode::WidthMode;
/// Rows `line` takes at `width`, straight from its text (the width mode its flags name).
pub fn direct_rows(line: &FrozenLine, width: u16) -> u32 {
    let mode = if line.flags.has(LineFlags::LEGACY_WIDTH) {
        WidthMode::Legacy
    } else {
        WidthMode::Grapheme
    };
    rows_of_text(&line.text, mode, width)
}

/// The rows of every sealed line of `snap` at `width`, summed from the text (no scan, no memo).
pub fn reference_total(snap: &HistorySnapshot, width: u16) -> u64 {
    (snap.first_line().get()..snap.sealed_end().get())
        .map(|raw| u64::from(direct_rows(&snap.line(id_at(raw)).unwrap().unwrap(), width)))
        .sum()
}

/// Drives `advance_widths` with `step` bytes per call until every block is exact (bounded, never
/// a wait loop); returns the calls it took.
pub fn converge(snap: &HistorySnapshot, width: u16, step: usize) -> usize {
    for call in 1..=200_000 {
        let p = snap.advance_widths(
            width,
            WidthStep {
                max_scan_bytes: step,
            },
        );
        if p.blocks_done == p.blocks_total {
            return call;
        }
    }
    panic!("the width scan did not finish");
}

/// Corrupts sealed block `i` and publishes it: the next `history()` reads the bad block.
pub fn corrupt_and_republish(rig: &mut Rig, i: usize) {
    rig.s.frozen_mut().debug_corrupt_block(i);
    rig.lines(16, "z"); // seal_lines is 8 in `small_blocks(8)`: at least one more block seals
    rig.s.settle(&rig.t);
}

/// Overwrites the start of live row `row` with `text` (ASCII), bumping the row's change clock.
pub fn print_at(rig: &mut Rig, row: u16, text: &str) {
    let _ = rig
        .s
        .grid_mut()
        .put_ascii(row, 0, text.as_bytes(), D, CellAttrs::NONE);
}

/// Rows from the start of line `from_line` down to the first live row, counted straight from the text.
pub fn rows_above_live_direct(rig: &Rig, from_line: LineId) -> u64 {
    let width = rig.s.size().cols;
    let f = rig.s.frozen();
    let closed: u64 = (from_line.get()..f.frozen_end().get())
        .map(|raw| u64::from(direct_rows(&f.line(id_at(raw)).unwrap().unwrap(), width)))
        .sum();
    closed
        + f.open_line()
            .map_or(0, |l| u64::from(direct_rows(&l, width)))
}
