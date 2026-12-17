//! The product engine, through `Engine`'s public facade, as a [`Subject`].

use tililix_engine::clipboard::{ClipboardLocation, ClipboardPolicy, ReadPolicy};
use tililix_engine::effects::{
    Answer, ClipboardContents, DrainBudget, Effect, Effects, HostText, Request,
};
use tililix_engine::engine::{Engine, HostConfig, HostInfo, Mode};
use tililix_engine::parser::ValidatedLimits;
use tililix_engine::storage::batch::MaintainBudget;
use tililix_engine::storage::{
    Attrs, Cell, Color, HistoryBudget, HistoryMode, Size as EngineSize, Underline, Wide,
};

use crate::dump::{
    attr, CellDump, Colour, ColourDump, CursorDump, ModesDump, RowDump, StateDump, Width,
};
use crate::subject::{Journal, Op, Subject, SubjectNew};
use crate::types::{AnswerPolicy, Level, NormEvent, Size, SubjectConfig};

/// `tililix-engine` behind the harness's [`Subject`] trait.
///
/// Clipboard reads and writes are allowed so their effects can be compared; a read is answered
/// as the effect arrives, by the [`AnswerPolicy`]. Graphics are off, so no feed ever suspends on a
/// file read or a decode.
pub struct EngineSubject {
    engine: Engine,
    fx: Effects,
    cfg: SubjectConfig,
    initial: Size,
    size: Size,
    journal: Journal,
    policy: AnswerPolicy,
    replies: Vec<Vec<u8>>,
    events: Vec<NormEvent>,
    pwd: Option<Vec<u8>>,
}

fn engine_size(size: Size) -> EngineSize {
    EngineSize {
        rows: size.rows,
        cols: size.cols,
    }
}

fn host_text(text: &str) -> HostText {
    HostText::new_or_empty(text).expect("the configured terminfo name is printable ASCII")
}

fn history_of(scrollback: Option<u64>) -> HistoryMode {
    let d = HistoryBudget::default();
    match scrollback {
        Some(0) => HistoryMode::Off,
        None => HistoryMode::On(d),
        Some(n) => HistoryMode::On(
            HistoryBudget::new(Some(n), d.max_stored_bytes(), d.max_line_bytes()).unwrap_or(d),
        ),
    }
}

const LIBGHOSTTY_ANSI: [(u8, u8, u8); 16] = [
    (29, 31, 33),
    (204, 102, 102),
    (181, 189, 104),
    (240, 198, 116),
    (129, 162, 190),
    (178, 148, 187),
    (138, 190, 183),
    (197, 200, 198),
    (102, 102, 102),
    (213, 78, 83),
    (185, 202, 74),
    (231, 197, 71),
    (122, 166, 218),
    (195, 151, 216),
    (112, 192, 177),
    (234, 234, 234),
];

fn build_engine(size: Size, cfg: &SubjectConfig) -> Engine {
    let mut host = HostConfig::product(engine_size(size));
    host.history = history_of(cfg.scrollback);
    host.terminfo_name = host_text(&cfg.terminfo);
    host.mode_defaults = host
        .mode_defaults
        .with(Mode::GraphemeCluster, cfg.modes_2027)
        .expect("2027 is configurable");
    host.live.clipboard = ClipboardPolicy {
        write: true,
        read: ReadPolicy::Ask,
    };
    let c = &cfg.colours;
    let rgb = |k: &crate::types::Rgb| tililix_engine::parser::Rgb {
        r: k.0,
        g: k.1,
        b: k.2,
    };
    host.live.colours.foreground = rgb(&c.foreground);
    host.live.colours.background = rgb(&c.background);
    host.live.colours.cursor = c.cursor.as_ref().map(rgb);
    // libghostty's own first sixteen colours, which the oracle reports: the subject config names none.
    host.live.colours.ansi =
        LIBGHOSTTY_ANSI.map(|(r, g, b)| tililix_engine::parser::Rgb { r, g, b });
    // The oracle's cursor does not blink until a program asks.
    host.default_cursor.blink = Some(false);
    Engine::new(
        HostInfo::new(host).expect("the harness configuration is valid"),
        ValidatedLimits::DEFAULT,
    )
}

impl EngineSubject {
    fn clipboard_answer(&self) -> Option<Option<ClipboardContents>> {
        match &self.policy {
            AnswerPolicy::Deny | AnswerPolicy::CancelAll => Some(None),
            AnswerPolicy::AnswerWith(bytes) => Some(Some(ClipboardContents::new(bytes.clone()))),
        }
    }

    /// Moves the queued replies and the delivered effects into the subject's buffers, answering
    /// clipboard reads by the policy. Returns the id of a request left unanswered.
    fn collect(&mut self) {
        loop {
            let mut answers = Vec::new();
            for effect in self.fx.drain() {
                match effect {
                    Effect::Bell => self.events.push(NormEvent::Bell),
                    Effect::Title(t) => self.events.push(NormEvent::Title(t)),
                    Effect::Pwd(p) => {
                        self.pwd = Some(p.clone());
                        self.events.push(NormEvent::Pwd(p));
                    }
                    Effect::Notify(n) => self.events.push(NormEvent::Notification {
                        title: n.title.into_owned(),
                        body: n.body.into_owned(),
                    }),
                    Effect::Progress(p) => self.events.push(NormEvent::Progress(format!("{p:?}"))),
                    Effect::ClipboardWrite(w) => self.events.push(NormEvent::ClipboardWrite {
                        target: match w.location {
                            ClipboardLocation::Standard => "Clipboard".to_owned(),
                            other => format!("{other:?}"),
                        },
                        text: w.text,
                    }),
                    Effect::Request(id, Request::ClipboardRead { .. }) => {
                        answers.push(id);
                    }
                    Effect::Request(..)
                    | Effect::RequestCancelled(_)
                    | Effect::Resize { .. }
                    | Effect::SyncModeChanged => {}
                }
            }
            if answers.is_empty() {
                break;
            }
            for id in answers {
                if let Some(body) = self.clipboard_answer() {
                    self.engine
                        .answer(id, Answer::Clipboard(body), &mut self.fx);
                }
            }
        }
        let mut total = 0;
        for slice in self.engine.replies() {
            total += slice.len();
            self.replies.push(slice.to_vec());
        }
        self.engine.consume_replies(total);
    }

    fn cell_dump(&self, cell: &Cell) -> CellDump {
        let tables = self.engine.screens().tables();
        let style = tables.style(cell.style());
        let wide = cell.wide();
        let text = match wide {
            Wide::SpacerTail | Wide::SpacerHead => String::new(),
            _ => match cell_string(&self.engine, cell) {
                t if t.is_empty() => " ".to_owned(),
                t => t,
            },
        };
        let width = match wide {
            Wide::Narrow => Width::Narrow,
            Wide::Wide => Width::Wide,
            Wide::SpacerTail => Width::SpacerTail,
            Wide::SpacerHead => Width::SpacerHead,
        };
        let a: Attrs = style.attrs;
        let mut attrs = 0u8;
        for (on, bit) in [
            (a.bold(), attr::BOLD),
            (a.italic(), attr::ITALIC),
            (a.strike(), attr::STRIKE),
            (a.inverse(), attr::INVERSE),
            (a.faint(), attr::DIM),
            (a.invisible(), attr::INVISIBLE),
        ] {
            if on {
                attrs |= bit;
            }
        }
        let link = tables
            .link(style.link)
            .map(|l| l.uri.as_bytes().to_vec())
            .filter(|_| style.link.get() != 0);
        // libghostty resolves the default foreground of a cell that holds text and leaves a blank
        // cell's `Default`; the dump is the oracle's, so the engine's side resolves the same way.
        let has_text = !matches!(wide, Wide::SpacerTail | Wide::SpacerHead)
            && !cell_string(&self.engine, cell).is_empty();
        let fg = match self.colour(style.fg) {
            Colour::Default if has_text => {
                let p = self.engine.colours().fg;
                Colour::Rgb(p.r, p.g, p.b)
            }
            other => other,
        };
        CellDump {
            text,
            width,
            fg,
            bg: self.colour(style.bg),
            underline_colour: self.colour(style.underline_color),
            underline: match a.underline() {
                Underline::None => 0,
                Underline::Single => 1,
                Underline::Double => 2,
                Underline::Curly => 3,
                Underline::Dotted => 4,
                Underline::Dashed => 5,
            },
            attrs,
            link,
        }
    }

    fn colour(&self, c: Color) -> Colour {
        match c {
            Color::Default => Colour::Default,
            Color::Rgb(r, g, b) => Colour::Rgb(r, g, b),
            Color::Palette(i) => {
                let p = self.engine.colours().palette[usize::from(i)];
                Colour::Rgb(p.r, p.g, p.b)
            }
        }
    }

    /// Scrollback as logical lines, trailing blanks trimmed and trailing blank lines dropped.
    fn history(&mut self) -> Vec<String> {
        use tililix_engine::storage::ScreenKey;
        // The oracle reads the scrollback of the active screen, and the alternate screen has none.
        if self.engine.active_screen() == ScreenKey::Alternate {
            return Vec::new();
        }
        self.engine.screens_mut().settle();
        let frozen = self.engine.screens().get(ScreenKey::Primary).frozen();
        let mut lines = Vec::new();
        let mut id = frozen.first_line();
        let end = frozen.frozen_end();
        while id < end {
            if let Some(Ok(line)) = frozen.line(id) {
                lines.push(line.text.trim_end_matches(' ').to_owned());
            }
            id = id.saturating_add(1);
        }
        // A line that continues on the screen ends at the top of it, as the oracle's does.
        if let Some(open) = frozen.open_line() {
            lines.push(open.text.trim_end_matches(' ').to_owned());
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }
}

/// The whole cluster of a cell, empty for a blank one.
fn cell_string(engine: &Engine, cell: &Cell) -> String {
    if let Some(index) = cell.cluster_index() {
        return engine.screens().tables().cluster(index).to_string();
    }
    cell.scalar().map(String::from).unwrap_or_default()
}

impl Subject for EngineSubject {
    fn feed(&mut self, bytes: &[u8]) {
        self.journal.record(Op::Feed(bytes.to_vec()));
        let mut rest = bytes;
        loop {
            let fed = self.engine.feed(rest, &mut self.fx);
            rest = &rest[fed.consumed..];
            self.collect();
            match fed.suspended {
                Some(id) => {
                    debug_assert!(false, "graphics are off: nothing suspends a feed");
                    self.engine.cancel(id, &mut self.fx);
                }
                None if rest.is_empty() || fed.consumed == 0 => break,
                None => {}
            }
        }
        self.engine.maintain(MaintainBudget {
            fed_bytes: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
            ..MaintainBudget::IDLE
        });
    }

    fn resize(&mut self, size: Size) -> Result<(), ()> {
        self.journal.record(Op::Resize(size));
        self.engine
            .resize(engine_size(size), &mut self.fx)
            .map_err(|_| ())?;
        self.size = size;
        self.collect();
        Ok(())
    }

    fn answer_reads(&mut self, policy: AnswerPolicy) {
        self.journal.record(Op::Answer(policy.clone()));
        self.policy = policy;
    }

    fn replies(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.replies)
    }

    fn events(&mut self) -> Vec<NormEvent> {
        std::mem::take(&mut self.events)
    }

    fn size(&self) -> Size {
        self.size
    }

    fn read_state(&mut self, level: Level) -> StateDump {
        let history = self.history();
        let key = self.engine.active_screen();
        let screen = self.engine.screens().get(key);
        let tables = self.engine.screens().tables();
        let _ = tables;
        let rows = (0..self.size.rows)
            .map(|r| {
                let grid = screen.grid();
                let mut text = String::new();
                let mut detail = Vec::new();
                for col in 0..self.size.cols {
                    let cell = grid.cell(r, col);
                    if !matches!(cell.wide(), Wide::SpacerTail | Wide::SpacerHead) {
                        let t = cell_string(&self.engine, &cell);
                        text.push_str(if t.is_empty() { " " } else { &t });
                    }
                    if level >= Level::L1 {
                        detail.push(self.cell_dump(&cell));
                    }
                }
                RowDump {
                    text: text.trim_end_matches(' ').to_owned(),
                    wrapped: grid.row_flags(r).wrap(),
                    cells: detail,
                }
            })
            .collect();
        let c = self.engine.cursor();
        let colours = self.engine.colours();
        let rgb = |p: tililix_engine::parser::Rgb| (p.r, p.g, p.b);
        StateDump {
            size: self.size,
            screen: rows,
            history,
            cursor: CursorDump {
                row: Some(c.row),
                col: Some(c.col),
                pending_wrap: c.pending_wrap,
                shape: format!("{:?}", c.shape),
                visible: c.visible,
                blinking: c.blinking,
            },
            screen_key: format!("{key:?}"),
            title: self.engine.title().to_owned(),
            pwd: self.pwd.clone(),
            colours: ColourDump {
                fg: Some(rgb(colours.fg)),
                bg: Some(rgb(colours.bg)),
                cursor: colours.cursor.map(rgb),
                palette: Some(colours.palette.iter().copied().map(rgb).collect()),
            },
            modes: ModesDump {
                reverse_video: self.engine.mode(Mode::ReverseColors),
                mouse_tracking: self.engine.mouse_modes().tracking != Default::default(),
                alt_screen: key == tililix_engine::storage::ScreenKey::Alternate,
            },
            probes: None,
            replies: Vec::new(),
            events: Vec::new(),
        }
    }

    fn fresh(&self) -> Self {
        Self::new(self.initial, &self.cfg)
    }

    fn journal(&self) -> &Journal {
        &self.journal
    }
}

impl SubjectNew for EngineSubject {
    fn new(size: Size, cfg: &SubjectConfig) -> Self {
        Self {
            engine: build_engine(size, cfg),
            fx: Effects::new(DrainBudget::DEFAULT),
            cfg: cfg.clone(),
            initial: size,
            size,
            journal: Journal::recording(),
            policy: AnswerPolicy::Deny,
            replies: Vec::new(),
            events: Vec::new(),
            pwd: None,
        }
    }
}
