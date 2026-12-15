//! A reference model of the grid: plain vectors, no slot table, no flags except the wrap pair.
#![allow(dead_code)]

use tililix_engine::storage::{Cell, Fill, Grid, RowFlags, Screen, StyleId, Tables, Wide};

/// One model cell: the scalar (None = empty), the style number and the width role.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct M {
    pub ch: Option<char>,
    pub style: u16,
    pub wide: u8,
}

pub const EMPTY: M = M {
    ch: None,
    style: 0,
    wide: 0,
};

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MRow {
    pub cells: Vec<M>,
    pub wrap: bool,
    pub cont: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Model {
    pub rows: Vec<MRow>,
    pub cols: usize,
}

fn blank_row(cols: usize) -> MRow {
    MRow {
        cells: vec![EMPTY; cols],
        wrap: false,
        cont: false,
    }
}

impl Model {
    pub fn new(rows: usize, cols: usize) -> Model {
        Model {
            rows: vec![blank_row(cols); rows],
            cols,
        }
    }

    fn break_pair(row: &mut MRow, col: usize) {
        match row.cells.get(col).map(|c| c.wide) {
            Some(1) if row.cells.get(col + 1).is_some_and(|c| c.wide == 2) => {
                row.cells[col + 1] = EMPTY
            }
            Some(2) if col > 0 && row.cells[col - 1].wide == 1 => row.cells[col - 1] = EMPTY,
            _ => {}
        }
    }

    pub fn put_ascii(&mut self, r: usize, col: usize, bytes: &[u8], style: u16) {
        let Some(row) = self.rows.get_mut(r) else {
            return;
        };
        for (i, &b) in bytes.iter().enumerate() {
            if !(0x20..=0x7e).contains(&b) || col + i >= self.cols {
                break;
            }
            Self::break_pair(row, col + i);
            row.cells[col + i] = M {
                ch: Some(char::from(b)),
                style,
                wide: 0,
            };
        }
    }

    pub fn put_wide(&mut self, r: usize, col: usize, ch: char, style: u16) -> bool {
        let Some(row) = self.rows.get_mut(r) else {
            return false;
        };
        if col + 2 > self.cols {
            return false;
        }
        Self::break_pair(row, col);
        Self::break_pair(row, col + 1);
        row.cells[col] = M {
            ch: Some(ch),
            style,
            wide: 1,
        };
        row.cells[col + 1] = M {
            ch: None,
            style,
            wide: 2,
        };
        true
    }

    pub fn erase_cells(&mut self, r: usize, start: usize, end: usize, style: u16) {
        let end = end.min(self.cols);
        if start >= end {
            return;
        }
        let Some(row) = self.rows.get_mut(r) else {
            return;
        };
        let (mut lo, mut hi) = (start, end);
        if row.cells[lo].wide == 2 {
            lo -= 1;
        }
        if row.cells[hi - 1].wide == 1 {
            hi = (hi + 1).min(self.cols);
        }
        for c in &mut row.cells[lo..hi] {
            *c = M {
                ch: None,
                style,
                wide: 0,
            };
        }
        if end == self.cols {
            row.wrap = false;
        }
        if start == 0 {
            row.cont = false;
        }
    }

    pub fn erase_rows(&mut self, from: usize, to: usize, style: u16) {
        for r in from..to.min(self.rows.len()) {
            self.rows[r] = blank_row(self.cols);
            if style != 0 {
                for c in &mut self.rows[r].cells {
                    c.style = style;
                }
            }
        }
    }

    /// Scroll `top..=bottom` by `n`, up or down; `clear` is IL/DL's chain reset.
    pub fn shift(&mut self, top: usize, bottom: usize, n: usize, up: bool, clear: bool) {
        if top > bottom || bottom >= self.rows.len() {
            return;
        }
        let n = n.min(bottom - top + 1);
        if n == 0 {
            return;
        }
        let span = &mut self.rows[top..=bottom];
        if up {
            span.rotate_left(n);
            let len = span.len();
            for row in &mut span[len - n..] {
                *row = blank_row(self.cols);
            }
        } else {
            span.rotate_right(n);
            for row in &mut span[..n] {
                *row = blank_row(self.cols);
            }
        }
        if clear {
            for row in span {
                row.wrap = false;
                row.cont = false;
            }
        }
    }

    pub fn set_wrap(&mut self, r: usize, wrap: bool, cont: bool) {
        if let Some(row) = self.rows.get_mut(r) {
            row.wrap = wrap;
            row.cont = cont;
        }
    }
}

/// The grid's cells and chain flags in model form.
pub fn read(grid: &Grid) -> Model {
    let rows = (0..grid.rows())
        .map(|r| MRow {
            cells: grid
                .row_cells(r)
                .iter()
                .map(|c: &Cell| M {
                    ch: c.scalar(),
                    style: c.style().get(),
                    wide: match c.wide() {
                        Wide::Narrow | Wide::SpacerHead => 0,
                        Wide::Wide => 1,
                        Wide::SpacerTail => 2,
                    },
                })
                .collect(),
            wrap: grid.row_flags(r).wrap(),
            cont: grid.row_flags(r).wrap_continuation(),
        })
        .collect();
    Model {
        rows,
        cols: usize::from(grid.cols()),
    }
}

/// An operation of the property test, applied to a `Screen` and to the model.
#[derive(Clone, Debug)]
pub enum Op {
    Ascii {
        row: u16,
        col: u16,
        len: u8,
        style: u8,
    },
    Wide {
        row: u16,
        col: u16,
        style: u8,
    },
    EraseCells {
        row: u16,
        start: u16,
        end: u16,
        style: u8,
    },
    EraseRows {
        from: u16,
        to: u16,
        style: u8,
    },
    ScrollUp {
        n: u16,
    },
    ScrollDown {
        n: u16,
    },
    Il {
        at: u16,
        n: u16,
    },
    Dl {
        at: u16,
        n: u16,
    },
    Chain {
        row: u16,
        wrap: bool,
        cont: bool,
    },
}

pub fn apply(op: &Op, screen: &mut Screen, tables: &Tables, model: &mut Model, styles: &[StyleId]) {
    let full = tililix_engine::storage::Region::full(screen.size());
    let style = |n: u8| styles[usize::from(n) % styles.len()];
    let fill = |n: u8| {
        if n.is_multiple_of(4) {
            Fill::BLANK
        } else {
            Fill::background(style(n))
        }
    };
    let (rows, cols) = (
        u16::try_from(model.rows.len()).unwrap(),
        u16::try_from(model.cols).unwrap(),
    );
    match *op {
        Op::Ascii {
            row,
            col,
            len,
            style: s,
        } => {
            let text: Vec<u8> = (0..len).map(|i| b'a' + i % 26).collect();
            let st = if s % 3 == 0 {
                StyleId::DEFAULT
            } else {
                style(s)
            };
            let _ = screen.grid_mut().put_ascii(
                row,
                col,
                &text,
                st,
                tililix_engine::storage::CellAttrs::NONE,
            );
            model.put_ascii(usize::from(row), usize::from(col), &text, st.get());
        }
        Op::Wide { row, col, style: s } => {
            let st = style(s);
            let out = screen.grid_mut().put(
                row,
                col,
                '日',
                2,
                st,
                tililix_engine::storage::CellAttrs::NONE,
            );
            let ok = model.put_wide(usize::from(row), usize::from(col), '日', st.get());
            assert_eq!(
                out == tililix_engine::storage::PutOutcome::Written,
                ok,
                "put outcome"
            );
        }
        Op::EraseCells {
            row,
            start,
            end,
            style: s,
        } => {
            screen.grid_mut().erase_cells(row, start..end, fill(s));
            let f = fill(s);
            model.erase_cells(
                usize::from(row),
                usize::from(start),
                usize::from(end),
                f.style.get(),
            );
        }
        Op::EraseRows { from, to, style: s } => {
            screen.grid_mut().erase_rows(from..to, fill(s));
            model.erase_rows(usize::from(from), usize::from(to), fill(s).style.get());
        }
        Op::ScrollUp { n } => {
            let _ = screen.scroll_up(tables, full, n, Fill::BLANK);
            model.shift(0, usize::from(rows) - 1, usize::from(n), true, false);
        }
        Op::ScrollDown { n } => {
            let _ = screen.scroll_down(full, n, Fill::BLANK);
            model.shift(0, usize::from(rows) - 1, usize::from(n), false, false);
        }
        Op::Il { at, n } => {
            let _ = screen.insert_lines(at, n, full, Fill::BLANK);
            if at < rows {
                model.shift(
                    usize::from(at),
                    usize::from(rows) - 1,
                    usize::from(n),
                    false,
                    true,
                );
            }
        }
        Op::Dl { at, n } => {
            let _ = screen.delete_lines(at, n, full, Fill::BLANK);
            if at < rows {
                model.shift(
                    usize::from(at),
                    usize::from(rows) - 1,
                    usize::from(n),
                    true,
                    true,
                );
            }
        }
        Op::Chain { row, wrap, cont } => {
            if row < rows {
                let flags = RowFlags::EMPTY.with_wrap(wrap).with_wrap_continuation(cont);
                screen.grid_mut().set_row_flags(row, flags);
                model.set_wrap(usize::from(row), wrap, cont);
            }
        }
    }
    let _ = cols;
}
