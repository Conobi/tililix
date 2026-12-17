//! Test and harness support: the byte-level `Rig` and the cell text helper.

use crate::effects::{DrainBudget, Effect, Effects, ReplyQueue, Scheme, REPLY_QUEUE_CAP};
use crate::engine::modes::{apply_op, Mode};
use crate::engine::print::{print_event, repeat, RepBudget};
use crate::engine::reports::{self, HostFacts};
use crate::engine::resize::{self, ResizePolicy};
use crate::engine::screens::ModeFollower;
use crate::engine::scroll::{self, Ctx, DisplayErase, GraphicsHook};
use crate::engine::state::{Term, TermConfig};
use crate::engine::{colours, cursor, edit, erase, meta, pen, region, reset, tabs};
use crate::parser::{
    Action, CursorOp, Decoder, EditOp, Event, Flow, Parser, ResetKind, Sink, TabMove,
    ValidatedLimits,
};
use crate::storage::{
    Cell, Color, Content, RowPrompt, Screen, ScreenKey, ScreenSet, Size, TableBudgets, Tables, Wide,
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

/// Counts what the behaviour layer reports to the graphics seam, so tests can see it without a Kitty store.
#[derive(Default)]
pub(crate) struct LogHook {
    /// ED 2 in place (`DisplayErase::Screen`).
    pub(crate) screen_erases: u32,
    /// ED 2 or ED 22 that scrolled into history first.
    pub(crate) scroll_clears: u32,
    /// Calls of `alternate_released`.
    pub(crate) released: u32,
}

impl GraphicsHook for LogHook {
    fn display_erased(&mut self, _screen: &mut Screen, erase: DisplayErase) {
        let counter = match erase {
            DisplayErase::Screen => &mut self.screen_erases,
            DisplayErase::ScrollClear => &mut self.scroll_clears,
        };
        *counter = counter.saturating_add(1);
    }

    fn alternate_released(&mut self, _screen: &mut Screen) {
        self.released = self.released.saturating_add(1);
    }
}

/// Bytes in, grid out: a test dispatcher over the parser, the decoder and the handlers.
///
/// The facade's dispatcher replaces it.
#[doc(hidden)]
pub struct Rig {
    term: Term,
    screens: ScreenSet,
    parser: Parser,
    decoder: Decoder,
    cfg: TermConfig,
    facts: HostFacts,
    queue: ReplyQueue,
    fx: Effects,
    hook: LogHook,
    pull_history: bool,
}

struct Pump<'a> {
    decoder: &'a mut Decoder,
    term: &'a mut Term,
    screens: &'a mut ScreenSet,
    budget: RepBudget,
    cfg: &'a TermConfig,
    facts: &'a mut HostFacts,
    queue: &'a mut ReplyQueue,
    fx: &'a mut Effects,
    hook: &'a mut LogHook,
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
        match action {
            Action::ScreenAlignment => reset::decaln(self.term, self.screens),
            Action::Query(q) => reports::query(&*self.term, &*self.facts, &mut *self.queue, q),
            Action::Mode(op) => {
                let mut host = ModeFollower {
                    screens: &mut *self.screens,
                    hook: &mut *self.hook,
                    facts: &*self.facts,
                    out: &mut *self.queue,
                    fx: &mut *self.fx,
                };
                apply_op(&mut *self.term, op, &mut host);
            }
            Action::Colour(op) => colours::apply(&mut *self.term, op, &mut *self.queue),
            Action::Title(t) => meta::set_title(&mut *self.term, &mut *self.fx, t),
            Action::Pwd(p) => meta::set_pwd(&mut *self.term, &mut *self.fx, p),
            Action::Window(op) => meta::window_title(&mut *self.term, &mut *self.fx, op),
            Action::Notify(n) => {
                self.fx.push_notification(crate::effects::Notification {
                    title: n.title.into_owned().into(),
                    body: n.body.into_owned().into(),
                });
            }
            Action::Reset(ResetKind::Full) => {
                let report = reset::ris(&mut *self.term, self.cfg);
                self.screens.reset();
                self.screens.switch_to(ScreenKey::Primary);
                if report.sync_changed {
                    self.fx.mark_sync_changed();
                }
                if report.title_cleared {
                    self.fx.set_title(String::new());
                }
            }
            Action::KittyKeyboard(op) => {
                reports::kitty_keyboard(&mut *self.term, &mut *self.queue, op);
            }
            Action::Enquiry => reports::enquiry(&*self.facts, &mut *self.queue),
            other => {
                let (screen, tables) = self.screens.split_active();
                let mut cx = Ctx {
                    term: &mut *self.term,
                    screen,
                    tables,
                    hook: &mut *self.hook,
                };
                apply(&mut cx, &mut self.budget, other);
            }
        }
    }
}

fn apply(cx: &mut Ctx<'_>, budget: &mut RepBudget, action: Action<'_>) {
    match action {
        Action::Print(text) => print_event(cx, text),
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
        Action::Prompt(mark) => meta::prompt(cx, mark),
        Action::Hyperlink(link) => meta::hyperlink(cx, link),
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

#[allow(dead_code)] // read by tests and the harness rig only
impl Rig {
    /// A rig of `rows` x `cols`; a zero dimension is a test bug.
    #[allow(clippy::expect_used)]
    pub fn new(rows: u16, cols: u16) -> Rig {
        let size = Size { rows, cols };
        let cfg = TermConfig::new(size);
        Rig {
            term: Term::new(&cfg),
            screens: ScreenSet::new(size, TableBudgets::default(), 1)
                .expect("a rig needs a valid size"),
            parser: Parser::new(),
            decoder: Decoder::new(),
            cfg,
            facts: HostFacts::for_tests(),
            queue: ReplyQueue::new(REPLY_QUEUE_CAP),
            fx: Effects::new(DrainBudget::DEFAULT),
            hook: LogHook::default(),
            pull_history: true,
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
            cfg: &self.cfg,
            facts: &mut self.facts,
            queue: &mut self.queue,
            fx: &mut self.fx,
            hook: &mut self.hook,
        };
        let used = self
            .parser
            .feed(bytes, &ValidatedLimits::DEFAULT, &mut pump);
        debug_assert!(used <= bytes.len());
    }

    /// Runs `f` with a `Ctx` over the active screen.
    pub(crate) fn with_ctx<R>(&mut self, f: impl FnOnce(&mut Ctx<'_>) -> R) -> R {
        let (screen, tables) = self.screens.split_active();
        let mut cx = Ctx {
            term: &mut self.term,
            screen,
            tables,
            hook: &mut self.hook,
        };
        f(&mut cx)
    }

    /// Turns the primary screen's scrollback on or off (off: scrolled rows are discarded, nothing freezes).
    pub fn set_history(&mut self, on: bool) {
        self.screens.get_mut(ScreenKey::Primary).set_history(on);
    }

    /// Every live row's text on the active screen, trailing blanks trimmed.
    pub fn rows_text(&self) -> Vec<String> {
        self.rows_text_on(self.term.active)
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

    /// Every reply byte queued since the last call, in order.
    pub fn reply_bytes(&mut self) -> Vec<u8> {
        let bytes: Vec<u8> = self
            .queue
            .readable()
            .flat_map(|s| s.iter().copied())
            .collect();
        self.queue.consume(bytes.len());
        bytes
    }

    /// The effects produced since the last call.
    pub fn effects(&mut self) -> Vec<Effect> {
        self.fx.drain().collect()
    }

    pub(crate) fn term(&self) -> &Term {
        &self.term
    }

    pub(crate) fn term_mut(&mut self) -> &mut Term {
        &mut self.term
    }

    /// The screens, for tests and the freeze gate.
    #[doc(hidden)]
    pub fn screens(&self) -> &ScreenSet {
        &self.screens
    }

    /// The screens, mutably (limits, `maintain`, `settle`).
    #[doc(hidden)]
    pub fn screens_mut(&mut self) -> &mut ScreenSet {
        &mut self.screens
    }

    pub(crate) fn facts_mut(&mut self) -> &mut HostFacts {
        &mut self.facts
    }

    pub(crate) fn hook(&self) -> &LogHook {
        &self.hook
    }

    /// The host's cell size in device pixels, `(0, 0)` while unknown.
    pub fn set_cell_px(&mut self, width: u32, height: u32) {
        self.facts.cell_px = (width, height);
    }

    /// The host's colour scheme changed.
    pub fn color_scheme_changed(&mut self, scheme: Scheme) {
        reports::scheme_changed(&self.term, &mut self.facts, scheme, &mut self.queue);
    }

    /// The host's visibility changed.
    pub fn set_visible(&mut self, visible: bool) {
        reports::visibility_changed(&self.term, &mut self.facts, visible, &mut self.queue);
    }

    /// Runs `f` over the terminal, the screens and the logging graphics hook.
    pub(crate) fn with_screens<R>(
        &mut self,
        f: impl FnOnce(&mut Term, &mut ScreenSet, &mut LogHook) -> R,
    ) -> R {
        f(&mut self.term, &mut self.screens, &mut self.hook)
    }

    /// Which screen is active.
    pub fn screen_key(&self) -> ScreenKey {
        self.term.active
    }

    /// Row texts of one screen, right-trimmed.
    pub fn rows_text_on(&self, key: ScreenKey) -> Vec<String> {
        let screen = self.screens.get(key);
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

    pub fn discard_replies(&mut self) {
        let n: usize = self.queue.readable().map(<[u8]>::len).sum();
        self.queue.consume(n);
    }

    /// The title in force.
    pub fn title(&self) -> &str {
        &self.term.title
    }

    /// The URI of the link on the cell at (`row`, `col`) of the active screen, if any.
    pub fn link_at(&self, row: u16, col: u16) -> Option<String> {
        let cell = self.screens.get(self.term.active).grid().cell(row, col);
        let tables = self.screens.tables();
        let link = tables.style(cell.style()).link;
        tables.link(link).map(|l| l.uri.to_string())
    }

    /// The prompt mark of row `row` on the active screen.
    pub fn row_prompt(&self, row: u16) -> RowPrompt {
        self.screens
            .get(self.term.active)
            .grid()
            .row_flags(row)
            .semantic_prompt()
    }

    pub fn size(&self) -> Size {
        self.term.size
    }

    /// Whether the next resize may pull stored history back.
    pub fn set_pull_history(&mut self, on: bool) {
        self.pull_history = on;
    }

    /// Resizes as the facade will: validate, reset mode 2026, then resize.
    #[allow(clippy::result_unit_err)]
    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<(), ()> {
        let size = resize::validate(Size { rows, cols }).map_err(|_| ())?;
        if size != self.term.size {
            self.term.modes.set(Mode::SyncOutput, false);
        }
        let policy = ResizePolicy {
            pull_history: self.pull_history,
        };
        resize::resize(
            &mut self.term,
            &mut self.screens,
            size,
            policy,
            &self.facts,
            &mut self.queue,
        )
        .map(|_| ())
        .map_err(|_| ())
    }
}

/// `None` when `bytes` is a stream of well-formed replies.
#[allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
#[doc(hidden)]
pub fn reply_grammar_error(bytes: &[u8]) -> Option<String> {
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b != 0x1b {
            if !(0x20..0x7f).contains(&b) {
                return Some(format!(
                    "control or high byte {b:#x} outside a sequence at {i}"
                ));
            }
            i += 1;
            continue;
        }
        let Some(&kind) = bytes.get(i + 1) else {
            return Some(format!("lone ESC at {i}"));
        };
        i += 2;
        match kind {
            b'[' => {
                let mut finished = false;
                while let Some(&c) = bytes.get(i) {
                    i += 1;
                    if (0x40..=0x7e).contains(&c) {
                        finished = true;
                        break;
                    }
                    if !(0x20..0x40).contains(&c) {
                        return Some(format!("bad byte {c:#x} in CSI at {}", i - 1));
                    }
                }
                if !finished {
                    return Some(format!("CSI without a final byte at {i}"));
                }
            }
            b']' | b'P' => loop {
                match bytes.get(i) {
                    Some(0x07) if kind == b']' => {
                        i += 1;
                        break;
                    }
                    Some(0x1b) if bytes.get(i + 1) == Some(&b'\\') => {
                        i += 2;
                        break;
                    }
                    Some(c) if (0x20..0x7f).contains(c) => i += 1,
                    other => return Some(format!("bad byte {other:?} in string at {i}")),
                }
            },
            other => return Some(format!("unknown introducer {other:#x} at {}", i - 1)),
        }
    }
    None
}
