//! Test and harness support: the byte-level `Rig` and the cell text helper.

use crate::engine::modes::{apply_op, NoHost};
use crate::engine::print::{print_text, repeat, RepBudget};
use crate::engine::scroll::{self, Ctx, NoGraphics};
use crate::engine::state::{Term, TermConfig};
use crate::engine::{cursor, edit, erase, pen, region, reset, tabs};
use crate::parser::{
    Action, CursorOp, Decoder, EditOp, Event, Flow, Parser, Sink, TabMove, ValidatedLimits,
};
use crate::storage::{
    Cell, Color, Content, ScreenKey, ScreenSet, Size, TableBudgets, Tables, Wide,
};

/// The text of one cell for dumps: `None` for a spacer, a space for an empty cell, the whole cluster otherwise.
pub(crate) fn cell_text(cell: &Cell, tables: &Tables) -> Option<String> {
    if matches!(cell.wide(), Wide::SpacerTail | Wide::SpacerHead) {
        return None;
    }
    if cell.content() == Content::EMPTY {
        return Some(" ".to_string());
    }
    if let Some(index) = cell.cluster_index() {
        return Some(tables.cluster(index).to_string());
    }
    Some(cell.scalar().map_or_else(|| " ".to_string(), String::from))
}

/// Bytes in, grid out: a test dispatcher over the parser, the decoder and the handlers.
///
/// It stands in for the real dispatcher until the facade lands. The alternate screen, DECCOLM and RIS are not
/// dispatched.
#[doc(hidden)]
pub struct Rig {
    term: Term,
    screens: ScreenSet,
    parser: Parser,
    decoder: Decoder,
}

struct Pump<'a> {
    decoder: &'a mut Decoder,
    term: &'a mut Term,
    screens: &'a mut ScreenSet,
    budget: RepBudget,
}

impl Sink for Pump<'_> {
    fn event(&mut self, event: Event<'_>) -> Flow {
        if let Some(action) = self.decoder.decode(event) {
            self.dispatch(action);
        }
        Flow::Continue
    }
}

impl Pump<'_> {
    fn dispatch(&mut self, action: Action<'_>) {
        if matches!(action, Action::ScreenAlignment) {
            reset::decaln(self.term, self.screens);
            return;
        }
        let (screen, tables) = self.screens.split_active();
        let mut hook = NoGraphics;
        let mut cx = Ctx {
            term: &mut *self.term,
            screen,
            tables,
            hook: &mut hook,
        };
        apply(&mut cx, &mut self.budget, action);
    }
}

fn apply(cx: &mut Ctx<'_>, budget: &mut RepBudget, action: Action<'_>) {
    match action {
        Action::Print(text) => print_text(cx, text),
        Action::Backspace => cursor::apply_move(cx.term, &*cx.screen, CursorOp::Back(1)),
        Action::CarriageReturn => cursor::carriage_return(cx.term),
        Action::LineFeed => scroll::linefeed(cx),
        Action::Tab(TabMove::Forward(n)) => tabs::ht(cx.term, n),
        Action::Tab(TabMove::Back(n)) => tabs::cbt(cx.term, n),
        Action::Cursor(CursorOp::Index) => scroll::index(cx),
        Action::Cursor(CursorOp::NextLineEsc) => scroll::next_line(cx),
        Action::Cursor(CursorOp::ReverseIndex) => scroll::reverse_index(cx),
        Action::Cursor(CursorOp::BackIndex) => scroll::back_index(cx),
        Action::Cursor(CursorOp::ForwardIndex) => scroll::forward_index(cx),
        Action::Cursor(op) => cursor::apply_move(cx.term, &*cx.screen, op),
        Action::Erase(op) => erase::erase(cx, op),
        Action::Edit(EditOp::InsertChars(n)) => edit::insert_chars(cx, n),
        Action::Edit(EditOp::DeleteChars(n)) => edit::delete_chars(cx, n),
        Action::Edit(EditOp::InsertLines(n)) => edit::insert_lines(cx, n),
        Action::Edit(EditOp::DeleteLines(n)) => edit::delete_lines(cx, n),
        Action::Edit(EditOp::InsertColumns(n)) => edit::insert_columns(cx, n),
        Action::Edit(EditOp::DeleteColumns(n)) => edit::delete_columns(cx, n),
        Action::Edit(EditOp::Repeat(n)) => repeat(cx, budget, n),
        Action::Scroll(op) => scroll::scroll(cx, op),
        Action::Sgr(params) => pen::apply_sgr(cx.term, params),
        Action::Protection(op) => pen::apply_protection(cx.term, op),
        Action::TabStop(op) => tabs::apply_tab_stop_op(cx.term, op),
        Action::Margins(op) if !region::apply_margins(cx.term, op) => cursor::save(cx.term),
        Action::Margins(_) => {}
        Action::Mode(op) => apply_op(cx.term, op, &mut NoHost),
        Action::Charset(op) => cx.term.screen_state_mut().charsets.apply(op),
        Action::ShiftOut => cx.term.screen_state_mut().charsets.shift_out(),
        Action::ShiftIn => cx.term.screen_state_mut().charsets.shift_in(),
        Action::SaveCursor => cursor::save(cx.term),
        Action::RestoreCursor => cursor::restore(cx.term),
        Action::CursorStyle(op) => cursor::apply_cursor_style(cx.term, op),
        Action::StatusDisplay(s) => cx.term.status_display = s,
        Action::Reset(crate::parser::ResetKind::Soft) => reset::decstr(cx.term),
        _ => {}
    }
}

impl Rig {
    /// A rig of `rows` x `cols`; a zero dimension is a test bug.
    #[allow(clippy::expect_used)]
    pub fn new(rows: u16, cols: u16) -> Rig {
        let size = Size { rows, cols };
        Rig {
            term: Term::new(&TermConfig::new(size)),
            screens: ScreenSet::new(size, TableBudgets::default(), 1)
                .expect("a rig needs a valid size"),
            parser: Parser::new(),
            decoder: Decoder::new(),
        }
    }

    /// Feeds bytes; REP gets a fresh per-feed budget.
    pub fn feed(&mut self, bytes: &[u8]) {
        let budget = RepBudget::per_feed(self.term.size, bytes.len());
        let mut pump = Pump {
            decoder: &mut self.decoder,
            term: &mut self.term,
            screens: &mut self.screens,
            budget,
        };
        let used = self
            .parser
            .feed(bytes, &ValidatedLimits::DEFAULT, &mut pump);
        debug_assert!(used <= bytes.len());
    }

    /// Runs `f` with a `Ctx` over the active screen.
    pub(crate) fn with_ctx<R>(&mut self, f: impl FnOnce(&mut Ctx<'_>) -> R) -> R {
        let (screen, tables) = self.screens.split_active();
        let mut hook = NoGraphics;
        let mut cx = Ctx {
            term: &mut self.term,
            screen,
            tables,
            hook: &mut hook,
        };
        f(&mut cx)
    }

    /// Turns the primary screen's scrollback on or off (off: scrolled rows are discarded, nothing freezes).
    pub fn set_history(&mut self, on: bool) {
        self.screens.get_mut(ScreenKey::Primary).set_history(on);
    }

    /// Every live row's text, trailing blanks trimmed.
    pub fn rows_text(&self) -> Vec<String> {
        let screen = self.screens.get(ScreenKey::Primary);
        (0..self.term.size.rows)
            .map(|row| {
                let mut out = String::new();
                for cell in screen.grid().row_cells(row) {
                    if let Some(t) = cell_text(cell, self.screens.tables()) {
                        out.push_str(&t);
                    }
                }
                out.trim_end().to_string()
            })
            .collect()
    }

    /// `(row, col, pending_wrap)`.
    pub fn cursor(&self) -> (u16, u16, bool) {
        let c = self.term.screen_state().cursor;
        (c.row, c.col, c.pending_wrap)
    }

    /// Whether the row soft-wraps into the next one.
    pub fn row_wrapped(&self, row: u16) -> bool {
        self.screens
            .get(ScreenKey::Primary)
            .grid()
            .row_flags(row)
            .wrap()
    }

    /// The background colour of one cell.
    pub fn bg(&self, row: u16, col: u16) -> Color {
        let cell = self.screens.get(ScreenKey::Primary).grid().cell(row, col);
        self.screens.tables().style(cell.style()).bg
    }

    /// The text of one cell (its whole cluster); `None` for a spacer.
    pub fn cell_str(&self, row: u16, col: u16) -> Option<String> {
        let cell = self.screens.get(ScreenKey::Primary).grid().cell(row, col);
        cell_text(&cell, self.screens.tables())
    }

    /// The width of one cell: 0 for a spacer, 2 for a wide head, 1 otherwise.
    pub fn cell_width(&self, row: u16, col: u16) -> u8 {
        match self
            .screens
            .get(ScreenKey::Primary)
            .grid()
            .cell(row, col)
            .wide()
        {
            Wide::SpacerTail | Wide::SpacerHead => 0,
            Wide::Wide => 2,
            Wide::Narrow => 1,
        }
    }

    /// Rows, cursor and wrap flags in one comparable string.
    pub fn snapshot(&self) -> String {
        let wraps: String = (0..self.term.size.rows)
            .map(|r| if self.row_wrapped(r) { 'w' } else { '.' })
            .collect();
        format!("{:?} {:?} {wraps}", self.rows_text(), self.cursor())
    }

    /// The lines scrolled into history, oldest first (settles the freeze queue first).
    pub fn history_lines(&mut self) -> Vec<String> {
        let (screen, tables) = self.screens.split_active();
        screen.settle(&*tables);
        let frozen = screen.frozen();
        let mut out = Vec::new();
        let mut id = frozen.first_line();
        let end = frozen.frozen_end();
        while id < end {
            if let Some(Ok(line)) = frozen.line(id) {
                out.push(line.text.to_string());
            }
            id = id.saturating_add(1);
        }
        out
    }

    /// The terminal invariants, as text when one is broken.
    pub fn invariants(&self) -> Result<(), String> {
        self.term
            .invariants(&self.screens)
            .map_err(|v| format!("{v:?}"))
    }
}
