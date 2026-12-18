//! Engine behaviour tests: one module per topic, shared helpers here.

mod adversarial;
mod adversarial_print;
mod charset;
mod clear;
mod colours;
mod coord;
mod cursor;
mod drive;
mod edit;
mod erase;
mod flag_ops;
mod grid_model;
mod meta;
mod model;
mod modes;
mod pen;
mod print;
mod print_runs;
mod properties;
mod region;
mod rep_golden;
mod rep_insert;
mod rep_steady;
mod reports;
mod reset;
mod resize;
mod rig;
mod run_equals_scalar;
mod save_index;
mod screens;
mod scroll;
mod small_rows;
mod state;
mod tabs;

use crate::engine::rig::cell_text;
use crate::engine::scroll::{Ctx, GraphicsHook, NoGraphics};
use crate::engine::state::{Term, TermConfig};
use crate::storage::{Color, Region, RowPrompt, ScreenKey, ScreenSet, Size, TableBudgets};

/// A terminal plus its screens, with helpers that put text straight into the grid.
pub(crate) struct Fx {
    pub(crate) term: Term,
    pub(crate) screens: ScreenSet,
}

impl Fx {
    pub(crate) fn new(rows: u16, cols: u16) -> Fx {
        let size = Size { rows, cols };
        Fx {
            term: Term::new(&TermConfig::new(size)),
            screens: ScreenSet::new(size, TableBudgets::default(), 1).expect("screens"),
        }
    }

    /// Runs `f` with a `Ctx` over the active screen and no graphics seam.
    pub(crate) fn run<R>(&mut self, f: impl FnOnce(&mut Ctx<'_>) -> R) -> R {
        self.run_hook(&mut NoGraphics, f)
    }

    /// Runs `f` with a `Ctx` that reports to `hook`.
    pub(crate) fn run_hook<H: GraphicsHook, R>(
        &mut self,
        hook: &mut H,
        f: impl FnOnce(&mut Ctx<'_>) -> R,
    ) -> R {
        let (screen, tables) = self.screens.split_active();
        let mut cx = Ctx {
            term: &mut self.term,
            screen,
            tables,
            hook,
        };
        f(&mut cx)
    }

    /// Writes ASCII `text` at column 0 of `row`, default style.
    pub(crate) fn put(&mut self, row: u16, text: &str) {
        let g = self.screens.get_mut(ScreenKey::Primary).grid_mut();
        g.put_ascii(
            row,
            0,
            text.as_bytes(),
            crate::storage::StyleId::DEFAULT,
            crate::storage::CellAttrs::NONE,
        );
    }

    /// Like `put`, with every cell protected.
    pub(crate) fn put_protected(&mut self, row: u16, text: &str) {
        let attrs = crate::storage::CellAttrs {
            protected: true,
            semantic: crate::storage::Semantic::None,
        };
        let g = self.screens.get_mut(ScreenKey::Primary).grid_mut();
        g.put_ascii(
            row,
            0,
            text.as_bytes(),
            crate::storage::StyleId::DEFAULT,
            attrs,
        );
    }

    /// Writes one scalar of the given width at `(row, col)`.
    pub(crate) fn put_char(&mut self, row: u16, col: u16, ch: char, width: u8) {
        let g = self.screens.get_mut(ScreenKey::Primary).grid_mut();
        let _ = g.put(
            row,
            col,
            ch,
            width,
            crate::storage::StyleId::DEFAULT,
            crate::storage::CellAttrs::NONE,
        );
    }

    /// One row per entry, written at column 0.
    pub(crate) fn rows_from(&mut self, rows: &[&str]) {
        for (r, text) in rows.iter().enumerate() {
            self.put(u16::try_from(r).unwrap_or(0), text);
        }
    }

    /// Cursor to `(row, col)` without side effects beyond the clamp.
    pub(crate) fn at(&mut self, row: u16, col: u16) {
        crate::engine::cursor::set(&mut self.term, row, col);
    }

    /// Margins as 0-based inclusive bounds, bypassing DECSTBM validation.
    pub(crate) fn margins(&mut self, top: u16, bottom: u16, left: u16, right: u16) {
        if left != 0 || right != self.term.size.cols.saturating_sub(1) {
            self.term
                .modes
                .set(crate::engine::modes::Mode::LeftRightMargins, true);
        }
        self.term.region = Region {
            top,
            bottom,
            left,
            right,
        };
    }

    /// `(row, col, pending_wrap)`.
    pub(crate) fn cursor(&self) -> (u16, u16, bool) {
        let c = self.term.screen_state().cursor;
        (c.row, c.col, c.pending_wrap)
    }

    /// The row's text, blanks as spaces, trailing spaces trimmed, spacers skipped.
    pub(crate) fn text(&self, row: u16) -> String {
        let screen = self.screens.get(ScreenKey::Primary);
        let tables = self.screens.tables();
        let mut out = String::new();
        for cell in screen.grid().row_cells(row) {
            if let Some(t) = cell_text(cell, tables) {
                out.push_str(&t);
            }
        }
        out.trim_end().to_string()
    }

    pub(crate) fn rows(&self) -> Vec<String> {
        (0..self.term.size.rows).map(|r| self.text(r)).collect()
    }

    pub(crate) fn wrapped(&self, row: u16) -> bool {
        self.screens
            .get(ScreenKey::Primary)
            .grid()
            .row_flags(row)
            .wrap()
    }

    pub(crate) fn continuation(&self, row: u16) -> bool {
        self.screens
            .get(ScreenKey::Primary)
            .grid()
            .row_flags(row)
            .wrap_continuation()
    }

    pub(crate) fn prompt(&self, row: u16) -> RowPrompt {
        self.screens
            .get(ScreenKey::Primary)
            .grid()
            .row_flags(row)
            .semantic_prompt()
    }

    /// The background colour of the cell at `(row, col)`.
    pub(crate) fn bg(&self, row: u16, col: u16) -> Color {
        let cell = self.screens.get(ScreenKey::Primary).grid().cell(row, col);
        self.screens.tables().style(cell.style()).bg
    }

    /// Fails the test when any invariant is broken.
    pub(crate) fn ok(&self) {
        assert_eq!(self.term.invariants(&self.screens), Ok(()));
    }
}
