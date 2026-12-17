//! A frozen anchor's column after a wide cluster that wrapped early (the row before ends in a
//! spacer head) must be the column its live cell had.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{
    AnchorPolicy, BlockCache, CellAttrs, Fill, Region, RowFlags, DEFAULT_CACHE_BYTES,
};

/// Row 0 `abcd` + spacer head, row 1 `世x` continuing it; the cursor row is the last one.
fn early_wrap(cols: u16) -> Rig {
    let mut rig = Rig::new(4, cols).small_blocks(2);
    let none = CellAttrs::NONE;
    rig.s.grid_mut().put_ascii(0, 0, b"abcd", D, none);
    rig.s.grid_mut().set_spacer_head(0);
    let _ = rig
        .s
        .grid_mut()
        .put_cluster(&mut rig.t, 1, 0, "世", 2, D, none);
    rig.s.grid_mut().put_ascii(1, 2, b"x", D, none);
    rig.s
        .grid_mut()
        .set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
    rig.cur = 3;
    rig
}

fn live_x(rig: &Rig) -> Option<(u16, u16)> {
    let g = rig.s.grid();
    for r in 0..g.rows() {
        for (c, cell) in g.row_cells(r).iter().enumerate() {
            if cell.scalar() == Some('x') {
                return Some((r, u16::try_from(c).unwrap()));
            }
        }
    }
    None
}

fn check(rows: u16, cols: u16, reflow: bool) {
    let mut rig = early_wrap(5);
    if (rows, cols) != (4, 5) {
        rig.resize(rows, cols, reflow, false);
    }
    let Some((r, c)) = live_x(&rig) else {
        return; // a non-reflow shrink cut it off
    };
    let pos = rig.s.pos_of_cell(r, c).unwrap();
    let a = rig.s.track(pos, AnchorPolicy::ClampOnChange).unwrap();
    // push the whole screen into history
    let full = Region::full(rig.s.size());
    rig.s.scroll_up(&rig.t, full, rows, Fill::BLANK);
    rig.lines(12, "pad");
    rig.s.settle(&rig.t);
    assert_eq!(
        pos_of(&rig.s, a),
        pos,
        "{rows}x{cols} reflow {reflow}: position kept"
    );
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let at = snap.row_of(cols, pos, &mut cache).unwrap();
    assert_eq!(
        at.col, c,
        "{rows}x{cols} reflow {reflow}: column of the frozen anchor"
    );
}

#[test]
fn a_frozen_anchor_after_an_early_wrapped_wide_cluster_keeps_its_column() {
    for reflow in [true, false] {
        for (rows, cols) in [(4, 5), (6, 5), (4, 7), (4, 4)] {
            check(rows, cols, reflow);
        }
    }
}
