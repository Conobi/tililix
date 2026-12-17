//! The real screen as a graphics `ScreenPort`: Kitty placements anchor to the rig's own screen,
//! so the frame's captures and the store agree on every position.
#![allow(dead_code)]

use std::ops::Range;

use super::history_support::Rig;
use tililix_engine::graphics::store::port::{
    Anchor, AnchorError, AnchorPolicy, AnchorSink, AnchorState, ScreenPort,
};
use tililix_engine::storage::{Fill, Pos, Region, ScrollReport, Size};

/// A history rig that graphics can place images on; `col` is the cursor column.
pub struct RealPort {
    pub rig: Rig,
    pub col: u16,
    pub cell: (u32, u32),
}

impl RealPort {
    pub fn new(rig: Rig) -> RealPort {
        RealPort {
            rig,
            col: 0,
            cell: (8, 16),
        }
    }
}

impl AnchorSink for RealPort {
    fn untrack(&mut self, a: Anchor) {
        self.rig.s.untrack(a);
    }
}

impl ScreenPort for RealPort {
    fn size(&self) -> Size {
        self.rig.s.size()
    }
    fn cell_px(&self) -> (u32, u32) {
        self.cell
    }
    fn cursor(&self) -> (u16, u16) {
        (self.rig.cur, self.col)
    }
    fn cursor_pos(&self) -> Pos {
        self.rig
            .s
            .pos_of_cell(self.rig.cur, self.col)
            .expect("the cursor is on a cell")
    }
    fn set_cursor(&mut self, row: u16, col: u16) {
        self.rig.cur = row;
        self.col = col;
    }
    fn region(&self) -> Region {
        Region::full(self.rig.s.size())
    }
    fn index(&mut self) -> ScrollReport {
        let full = Region::full(self.rig.s.size());
        if self.rig.cur + 1 == self.rig.s.size().rows {
            self.rig.s.scroll_up(&self.rig.t, full, 1, Fill::BLANK)
        } else {
            self.rig.cur += 1;
            ScrollReport {
                into_history: 0,
                region: full,
                delta: 0,
                live_epoch_bumped: false,
            }
        }
    }
    fn track(&mut self, pos: Pos, policy: AnchorPolicy) -> Result<Anchor, AnchorError> {
        self.rig.s.track(pos, policy)
    }
    fn anchor_pos(&mut self, a: Anchor) -> AnchorState {
        self.rig.s.anchor_pos(a)
    }
    fn retarget(&mut self, a: Anchor, pos: Pos) {
        let _ = self.rig.s.retarget(a, pos);
    }
    fn anchors_in_rows(&mut self, rows: Range<u16>) -> Vec<(Anchor, Pos)> {
        let mut out = Vec::new();
        self.rig.s.anchors_in_rows(rows, &mut out);
        out
    }
    fn rows_above_live(&mut self, a: Anchor) -> Option<u32> {
        self.rig.s.rows_above_live(a)
    }
    fn pos_of_cell(&mut self, row: u16, col: u16) -> Pos {
        self.rig
            .s
            .pos_of_cell(row, col)
            .expect("a cell of the grid")
    }
}
