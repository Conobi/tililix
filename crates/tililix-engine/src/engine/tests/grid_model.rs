//! Engine versus a naive reference model. Key mutations: any off-by-one in a margin rule, a missing blank
//! background, pending wrap kept or cleared wrongly, a count not clamped.

// proptest's `prop_oneof!` expands to `std::sync::Arc`, which `crate::sync` forbids elsewhere.
#![allow(
    clippy::disallowed_types,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing
)]

use super::Fx;
use crate::engine::modes::Mode;
use crate::engine::print::{print_one, print_text};
use crate::engine::{cursor, edit, erase, scroll};
use crate::parser::{EraseDisplay, EraseLine, EraseOp, ScrollOp};
use crate::storage::{Color, ScreenKey};
use proptest::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct MCell {
    ch: char,
    bg: u8,
}

struct M {
    rows: usize,
    cols: usize,
    cells: Vec<Vec<MCell>>,
    row: usize,
    col: usize,
    pending: bool,
    top: usize,
    bottom: usize,
    left: usize,
    right: usize,
    wrap: bool,
    irm: bool,
    bg: u8,
}

impl M {
    fn new(rows: usize, cols: usize) -> M {
        M {
            rows,
            cols,
            cells: vec![vec![MCell { ch: ' ', bg: 0 }; cols]; rows],
            row: 0,
            col: 0,
            pending: false,
            top: 0,
            bottom: rows - 1,
            left: 0,
            right: cols - 1,
            wrap: true,
            irm: false,
            bg: 0,
        }
    }

    fn blank(&self) -> MCell {
        MCell {
            ch: ' ',
            bg: self.bg,
        }
    }

    fn limit(&self) -> usize {
        if self.col <= self.right {
            self.right
        } else {
            self.cols - 1
        }
    }

    fn in_cols(&self) -> bool {
        self.col >= self.left && self.col <= self.right
    }

    fn print(&mut self, ch: char) {
        if self.pending {
            if self.wrap {
                self.index();
                self.col = self.left;
                self.pending = false;
            } else {
                self.pending = false;
            }
        }
        if self.irm {
            self.ich(1);
        }
        self.cells[self.row][self.col] = MCell { ch, bg: self.bg };
        if self.col >= self.limit() {
            // The flag is set even with autowrap off (libghostty); the next print consumes it.
            self.pending = true;
        } else {
            self.col += 1;
        }
    }

    fn index(&mut self) {
        self.pending = false;
        if self.row == self.bottom {
            if self.in_cols() {
                self.scroll(1, true);
            }
        } else if self.row + 1 < self.rows {
            self.row += 1;
        }
    }

    fn scroll(&mut self, n: usize, up: bool) {
        let n = n.max(1).min(self.bottom - self.top + 1);
        let blank = self.blank();
        for _ in 0..n {
            if up {
                for r in self.top..self.bottom {
                    for c in self.left..=self.right {
                        self.cells[r][c] = self.cells[r + 1][c];
                    }
                }
                for c in self.left..=self.right {
                    self.cells[self.bottom][c] = blank;
                }
            } else {
                for r in (self.top + 1..=self.bottom).rev() {
                    for c in self.left..=self.right {
                        self.cells[r][c] = self.cells[r - 1][c];
                    }
                }
                for c in self.left..=self.right {
                    self.cells[self.top][c] = blank;
                }
            }
        }
    }

    fn ich(&mut self, n: usize) {
        self.pending = false;
        if !self.in_cols() {
            return;
        }
        let n = n.max(1).min(self.right - self.col + 1);
        let blank = self.blank();
        for c in (self.col + n..=self.right).rev() {
            self.cells[self.row][c] = self.cells[self.row][c - n];
        }
        for c in self.col..self.col + n {
            self.cells[self.row][c] = blank;
        }
    }

    fn dch(&mut self, n: usize) {
        if !self.in_cols() {
            return;
        }
        let n = n.max(1).min(self.right - self.col + 1);
        let blank = self.blank();
        for c in self.col..=self.right {
            self.cells[self.row][c] = if c + n <= self.right {
                self.cells[self.row][c + n]
            } else {
                blank
            };
        }
        self.pending = false;
    }

    fn fill(&mut self, row: usize, from: usize, to: usize) {
        let blank = self.blank();
        for c in from..to.min(self.cols) {
            self.cells[row][c] = blank;
        }
    }

    fn el(&mut self, mode: u8) {
        let (row, col) = (self.row, self.col);
        match mode {
            0 => self.fill(row, col, self.cols),
            1 => self.fill(row, 0, col + 1),
            _ => self.fill(row, 0, self.cols),
        }
        self.pending = false;
    }

    fn ed(&mut self, mode: u8) {
        match mode {
            0 => {
                self.el(0);
                for r in self.row + 1..self.rows {
                    self.fill(r, 0, self.cols);
                }
            }
            1 => {
                self.el(1);
                for r in 0..self.row {
                    self.fill(r, 0, self.cols);
                }
            }
            _ => {
                for r in 0..self.rows {
                    self.fill(r, 0, self.cols);
                }
            }
        }
        self.pending = false;
    }

    fn lines(&mut self, n: usize, insert: bool) {
        if self.row < self.top || self.row > self.bottom || !self.in_cols() {
            return;
        }
        let n = n.max(1).min(self.bottom - self.row + 1);
        let blank = self.blank();
        for _ in 0..n {
            if insert {
                for r in (self.row + 1..=self.bottom).rev() {
                    for c in self.left..=self.right {
                        self.cells[r][c] = self.cells[r - 1][c];
                    }
                }
                for c in self.left..=self.right {
                    self.cells[self.row][c] = blank;
                }
            } else {
                for r in self.row..self.bottom {
                    for c in self.left..=self.right {
                        self.cells[r][c] = self.cells[r + 1][c];
                    }
                }
                for c in self.left..=self.right {
                    self.cells[self.bottom][c] = blank;
                }
            }
        }
        self.col = self.left;
        self.pending = false;
    }
}

#[derive(Clone, Debug)]
enum Op {
    Print(String),
    PrintSlow(String),
    Cr,
    Lf,
    Ri,
    Cup(u16, u16),
    Ech(u16),
    El(u8),
    Ed(u8),
    Ich(u16),
    Dch(u16),
    Il(u16),
    Dl(u16),
    Su(u16),
    Sd(u16),
    Wrap(bool),
    Irm(bool),
    Bg(u8),
    Margins(u16, u16, u16, u16),
}

fn count() -> impl Strategy<Value = u16> {
    prop_oneof![3 => 1u16..4, 2 => 1u16..12, 1 => Just(u16::MAX)]
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => "[a-z]{1,12}".prop_map(Op::Print),
        2 => "[A-Z]{1,6}".prop_map(Op::PrintSlow),
        1 => Just(Op::Cr),
        1 => Just(Op::Lf),
        1 => Just(Op::Ri),
        2 => (0u16..8, 0u16..12).prop_map(|(r, c)| Op::Cup(r, c)),
        1 => count().prop_map(Op::Ech),
        1 => (0u8..3).prop_map(Op::El),
        1 => (0u8..3).prop_map(Op::Ed),
        1 => count().prop_map(Op::Ich),
        1 => count().prop_map(Op::Dch),
        1 => count().prop_map(Op::Il),
        1 => count().prop_map(Op::Dl),
        1 => count().prop_map(Op::Su),
        1 => count().prop_map(Op::Sd),
        1 => any::<bool>().prop_map(Op::Wrap),
        1 => any::<bool>().prop_map(Op::Irm),
        1 => (0u8..4).prop_map(Op::Bg),
        1 => (0u16..8, 0u16..8, 0u16..12, 0u16..12).prop_map(|(a, b, c, d)| Op::Margins(a, b, c, d)),
    ]
}

fn margins(
    rows: usize,
    cols: usize,
    a: u16,
    b: u16,
    c: u16,
    d: u16,
) -> Option<(usize, usize, usize, usize)> {
    let (t, bo) = (usize::from(a.min(b)), usize::from(a.max(b)).min(rows - 1));
    let (l, r) = (usize::from(c.min(d)), usize::from(c.max(d)).min(cols - 1));
    (t < bo && l < r).then_some((t, bo, l, r))
}

fn step(fx: &mut Fx, m: &mut M, op: &Op) {
    let n = |v: u16| usize::from(v);
    match op {
        Op::Print(s) => {
            fx.run(|cx| print_text(cx, s));
            s.chars().for_each(|c| m.print(c));
        }
        Op::PrintSlow(s) => {
            for c in s.chars() {
                fx.run(|cx| print_one(cx, c));
                m.print(c);
            }
        }
        Op::Cr => {
            fx.run(|cx| cursor::carriage_return(cx.term));
            m.col = if m.col >= m.left { m.left } else { 0 };
            m.pending = false;
        }
        Op::Lf => {
            fx.run(scroll::index);
            m.index();
        }
        Op::Ri => {
            fx.run(scroll::reverse_index);
            if m.row == m.top && m.in_cols() {
                m.scroll(1, false);
            } else {
                m.row = if m.row >= m.top {
                    m.top.max(m.row.saturating_sub(1))
                } else {
                    m.row.saturating_sub(1)
                };
                m.pending = false;
            }
        }
        Op::Cup(r, c) => {
            fx.at(*r, *c);
            m.row = n(*r).min(m.rows - 1);
            m.col = n(*c).min(m.cols - 1);
            m.pending = false;
        }
        Op::Ech(k) => {
            fx.run(|cx| erase::erase(cx, EraseOp::Chars(*k)));
            let (row, col, end) = (m.row, m.col, m.col + n(*k).max(1));
            m.fill(row, col, end);
            m.pending = false;
        }
        Op::El(k) => {
            let mode = [EraseLine::Right, EraseLine::Left, EraseLine::All][usize::from(*k)];
            fx.run(|cx| {
                erase::erase(
                    cx,
                    EraseOp::Line {
                        mode,
                        selective: false,
                    },
                )
            });
            m.el(*k);
        }
        Op::Ed(k) => {
            let mode =
                [EraseDisplay::Below, EraseDisplay::Above, EraseDisplay::All][usize::from(*k)];
            fx.run(|cx| {
                erase::erase(
                    cx,
                    EraseOp::Display {
                        mode,
                        selective: false,
                    },
                )
            });
            m.ed(*k);
        }
        Op::Ich(k) => {
            fx.run(|cx| edit::insert_chars(cx, *k));
            m.ich(n(*k));
        }
        Op::Dch(k) => {
            fx.run(|cx| edit::delete_chars(cx, *k));
            m.dch(n(*k));
        }
        Op::Il(k) => {
            fx.run(|cx| edit::insert_lines(cx, *k));
            m.lines(n(*k), true);
        }
        Op::Dl(k) => {
            fx.run(|cx| edit::delete_lines(cx, *k));
            m.lines(n(*k), false);
        }
        Op::Su(k) => {
            fx.run(|cx| scroll::scroll(cx, ScrollOp::Up(*k)));
            m.scroll(n(*k), true);
        }
        Op::Sd(k) => {
            fx.run(|cx| scroll::scroll(cx, ScrollOp::Down(*k)));
            m.scroll(n(*k), false);
        }
        Op::Wrap(on) => {
            fx.term.modes.set(Mode::Wraparound, *on);
            m.wrap = *on;
        }
        Op::Irm(on) => {
            fx.term.modes.set(Mode::Insert, *on);
            m.irm = *on;
        }
        Op::Bg(c) => {
            let color = if *c == 0 {
                Color::Default
            } else {
                Color::Palette(*c)
            };
            fx.term.screen_state_mut().pen.style.set(|s| s.bg = color);
            m.bg = *c;
        }
        Op::Margins(a, b, c, d) => {
            if let Some((t, bo, l, r)) = margins(m.rows, m.cols, *a, *b, *c, *d) {
                let to = |v: usize| u16::try_from(v).unwrap_or(0);
                fx.margins(to(t), to(bo), to(l), to(r));
                fx.term.screen_state_mut().cursor.pending_wrap = false;
                (m.top, m.bottom, m.left, m.right, m.pending) = (t, bo, l, r, false);
            }
        }
    }
}

fn same(fx: &Fx, m: &M) -> Result<(), String> {
    let grid = fx.screens.get(ScreenKey::Primary).grid();
    for r in 0..m.rows {
        for c in 0..m.cols {
            let (rr, cc) = (u16::try_from(r).unwrap_or(0), u16::try_from(c).unwrap_or(0));
            let cell = grid.cell(rr, cc);
            let ch = crate::engine::rig::cell_text(&cell, fx.screens.tables())
                .and_then(|t| t.chars().next())
                .unwrap_or(' ');
            let bg = match fx.bg(rr, cc) {
                Color::Palette(p) => p,
                _ => 0,
            };
            let want = m.cells[r][c];
            if (ch, bg) != (want.ch, want.bg) {
                return Err(format!(
                    "cell ({r},{c}): engine {ch:?}/{bg}, model {:?}/{}",
                    want.ch, want.bg
                ));
            }
        }
    }
    let got = fx.cursor();
    let want = (
        u16::try_from(m.row).unwrap_or(0),
        u16::try_from(m.col).unwrap_or(0),
        m.pending,
    );
    if got != want {
        return Err(format!("cursor: engine {got:?}, model {want:?}"));
    }
    fx.term
        .invariants(&fx.screens)
        .map_err(|v| format!("{v:?}"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn engine_matches_the_reference_model(
        rows in 2u16..7,
        cols in 2u16..10,
        ops in prop::collection::vec(op(), 1..50),
    ) {
        let mut fx = Fx::new(rows, cols);
        fx.term.modes.set(Mode::LeftRightMargins, true);
        let mut m = M::new(usize::from(rows), usize::from(cols));
        for (i, o) in ops.iter().enumerate() {
            step(&mut fx, &mut m, o);
            if let Err(e) = same(&fx, &m) {
                return Err(TestCaseError::fail(format!("after op {i} ({o:?}): {e}")));
            }
        }
    }
}
