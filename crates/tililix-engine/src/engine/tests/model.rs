//! Independent cursor model for CUU/CUD/CUF/CUB/CNL/CPL/CUP/CHA/VPA (no wrap modes).

use crate::parser::CursorOp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Model {
    pub(crate) rows: i32,
    pub(crate) cols: i32,
    pub(crate) top: i32,
    pub(crate) bottom: i32,
    pub(crate) left: i32,
    pub(crate) right: i32,
    pub(crate) origin: bool,
    pub(crate) row: i32,
    pub(crate) col: i32,
}

fn pos1(v: u16) -> i32 {
    i32::from(v.max(1)) - 1
}

impl Model {
    fn abs(&self, row1: u16, col1: u16, keep_row: bool, keep_col: bool) -> (i32, i32) {
        let (ro, rm, co, cm) = if self.origin {
            (self.top, self.bottom, self.left, self.right)
        } else {
            (0, self.rows - 1, 0, self.cols - 1)
        };
        let rel_row = if self.origin {
            (self.row - self.top).max(0)
        } else {
            self.row
        };
        let rel_col = if self.origin {
            (self.col - self.left).max(0)
        } else {
            self.col
        };
        let r = if keep_row { rel_row } else { pos1(row1) };
        let c = if keep_col { rel_col } else { pos1(col1) };
        ((ro + r).clamp(ro, rm), (co + c).clamp(co, cm))
    }

    pub(crate) fn apply(&mut self, op: CursorOp) {
        let n = |v: u16| i32::from(v);
        match op {
            CursorOp::Up(k) => {
                let stop = if self.row >= self.top { self.top } else { 0 };
                self.row = stop.max(self.row - n(k));
            }
            CursorOp::Down(k) => {
                let stop = if self.row <= self.bottom {
                    self.bottom
                } else {
                    self.rows - 1
                };
                self.row = stop.min(self.row + n(k));
            }
            CursorOp::Forward(k) => {
                let stop = if self.col <= self.right {
                    self.right
                } else {
                    self.cols - 1
                };
                self.col = stop.min(self.col + n(k));
            }
            CursorOp::Back(k) => {
                let stop = if self.col >= self.left { self.left } else { 0 };
                self.col = stop.max(self.col - n(k));
            }
            CursorOp::NextLine(k) => {
                let left = if self.col >= self.left { self.left } else { 0 };
                self.apply(CursorOp::Down(k));
                self.col = left;
            }
            CursorOp::PrevLine(k) => {
                let left = if self.col >= self.left { self.left } else { 0 };
                self.apply(CursorOp::Up(k));
                self.col = left;
            }
            CursorOp::Position { row, col } => {
                (self.row, self.col) = self.abs(row, col, false, false)
            }
            CursorOp::Column(c) => (self.row, self.col) = self.abs(0, c, true, false),
            CursorOp::Row(r) => (self.row, self.col) = self.abs(r, 0, false, true),
            _ => {}
        }
    }
}
