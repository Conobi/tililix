//! A tiny line printer and readers for the history and resize tests.
#![allow(dead_code, clippy::arithmetic_side_effects, clippy::indexing_slicing)]

pub mod brute_rows;

use tililix_engine::storage::{
    Cell, CellAttrs, CursorTrack, Fill, FreezeLimits, LineId, PromptRedraw, Region, ResizeOpts,
    ResizeReport, RowFlags, Screen, ScreenKey, Size, StyleId, TableBudgets, Tables, Wide,
};

pub const D: StyleId = StyleId::DEFAULT;

/// A primary screen, its tables and a cursor row; `line` prints like a shell would.
pub struct Rig {
    pub s: Screen,
    pub t: Tables,
    pub cur: u16,
}

impl Rig {
    pub fn new(rows: u16, cols: u16) -> Rig {
        Rig {
            s: Screen::new(ScreenKey::Primary, Size { rows, cols }).expect("screen"),
            t: Tables::new(TableBudgets::default(), 5),
            cur: 0,
        }
    }

    /// Small raw blocks: `seal_lines` lines per block, no compression at seal.
    pub fn small_blocks(mut self, seal_lines: usize) -> Rig {
        let l = FreezeLimits {
            seal_lines,
            compress_at_seal: false,
            batch_rows: 4,
            ..*self.s.frozen().limits()
        };
        self.s.frozen_mut().set_limits(l);
        self
    }

    fn advance(&mut self) {
        if self.cur + 1 == self.s.size().rows {
            let full = Region::full(self.s.size());
            self.s.scroll_up(&self.t, full, 1, Fill::BLANK);
        } else {
            self.cur += 1;
        }
    }

    /// Writes `text` from the cursor row, wrapping at the width, then line-feeds.
    pub fn line(&mut self, text: &str) {
        if !text.is_ascii() {
            return self.cluster_line(text);
        }
        let cols = usize::from(self.s.size().cols);
        let bytes = text.as_bytes();
        let chunks: Vec<&[u8]> = if bytes.is_empty() {
            vec![&[][..]]
        } else {
            bytes.chunks(cols).collect()
        };
        for (i, c) in chunks.iter().enumerate() {
            self.s
                .grid_mut()
                .put_ascii(self.cur, 0, c, D, CellAttrs::NONE);
            let last = i + 1 == chunks.len();
            self.s.grid_mut().set_row_flags(
                self.cur,
                RowFlags::EMPTY
                    .with_wrap(!last)
                    .with_wrap_continuation(i > 0),
            );
            if !last {
                self.advance();
            }
        }
        self.advance();
    }

    /// Prints non-ASCII text cluster by cluster, wrapping when a cluster does not fit; a wide
    /// cluster that would straddle the edge moves to the next row (the gap stays blank).
    fn cluster_line(&mut self, text: &str) {
        use tililix_engine::storage::wrap::CLUSTER_LIMITS;
        use tililix_engine::unicode::{clusters, WidthMode};
        let cols = self.s.size().cols;
        let (mut col, mut first) = (0_u16, true);
        self.s
            .grid_mut()
            .set_row_flags(self.cur, RowFlags::EMPTY.with_wrap_continuation(false));
        for (c, w) in clusters(text, WidthMode::Grapheme, CLUSTER_LIMITS) {
            let w = u16::from(w.clamp(1, 2));
            if col + w > cols {
                self.s.grid_mut().set_row_flags(
                    self.cur,
                    RowFlags::EMPTY
                        .with_wrap(true)
                        .with_wrap_continuation(!first),
                );
                self.advance();
                first = false;
                col = 0;
            }
            let _ = self.s.grid_mut().put_cluster(
                &mut self.t,
                self.cur,
                col,
                c,
                u8::try_from(w).unwrap_or(1),
                D,
                CellAttrs::NONE,
            );
            col += w;
        }
        self.s
            .grid_mut()
            .set_row_flags(self.cur, RowFlags::EMPTY.with_wrap_continuation(!first));
        self.advance();
    }

    pub fn lines(&mut self, n: usize, prefix: &str) {
        for i in 0..n {
            self.line(&format!("{prefix}{i}"));
        }
    }

    /// Resizes with one cursor track on the cursor row; follows it afterwards.
    pub fn resize(&mut self, rows: u16, cols: u16, reflow: bool, pull: bool) -> ResizeReport {
        let mut tr = [CursorTrack {
            row: self.cur,
            col: 0,
            pending_wrap: false,
        }];
        let opts = ResizeOpts {
            reflow,
            pull_history: pull,
            prompt: PromptRedraw::None,
        };
        let r = self
            .s
            .resize(&mut self.t, Size { rows, cols }, opts, &mut tr)
            .expect("resize");
        self.cur = tr[0].row;
        r
    }

    /// Every closed stored line, oldest first.
    pub fn frozen_lines(&self) -> Vec<String> {
        frozen_lines(&self.s)
    }

    /// Every logical line: stored, then live (the open prefix joined to the top live line).
    pub fn all_lines(&self) -> Vec<String> {
        let mut v = frozen_lines(&self.s);
        v.extend(live_lines(&self.s));
        v
    }
}

pub fn row_text(cells: &[Cell]) -> String {
    cells
        .iter()
        .filter(|c| !matches!(c.wide(), Wide::SpacerTail | Wide::SpacerHead))
        .map(|c| c.scalar().unwrap_or(' '))
        .collect()
}

pub fn id_at(raw: u64) -> LineId {
    LineId::ORIGIN.saturating_add(raw - LineId::ORIGIN.get())
}

pub fn frozen_lines(s: &Screen) -> Vec<String> {
    let f = s.frozen();
    (f.first_line().get()..f.frozen_end().get())
        .map(|raw| f.line(id_at(raw)).expect("in range").expect("decodes").text)
        .collect()
}

/// Live logical lines (rows joined on `wrap`, trailing blanks trimmed), the open prefix in front
/// of the first one when the top row continues it; trailing empty lines are dropped.
pub fn live_lines(s: &Screen) -> Vec<String> {
    let g = s.grid();
    let mut out: Vec<String> = Vec::new();
    let mut open = false;
    for r in 0..g.rows() {
        let mut text = row_text(g.row_cells(r));
        if r == 0 && g.row_flags(0).wrap_continuation() {
            if let Some(p) = s.frozen().open_line() {
                text = format!("{}{}", p.text, text);
            }
        }
        if open {
            out.last_mut().expect("open line").push_str(&text);
        } else {
            out.push(text);
        }
        open = g.row_flags(r).wrap();
        if !open {
            let last = out.last_mut().expect("line");
            *last = last.trim_end().to_owned();
        }
    }
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}
