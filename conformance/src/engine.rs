//! The product engine, through `Engine`'s public facade, as a [`Subject`].

use tililix_engine::clipboard::{ClipboardLocation, ClipboardPolicy, ReadPolicy};
use tililix_engine::effects::{
    Answer, ClipboardContents, DrainBudget, Effect, Effects, HostText, Request,
};
use tililix_engine::engine::{Engine, HostConfig, HostInfo, Mode};
use tililix_engine::graphics::budget::GraphicsPool;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::{FileAnswer, FileMedium, FileMediums, MediumRead};
use tililix_engine::graphics::store::GraphicsConfig;
use tililix_engine::parser::ValidatedLimits;
use tililix_engine::readers::frame::Frame;
use tililix_engine::storage::batch::MaintainBudget;
use tililix_engine::storage::{
    Attrs, Cell, Color, HistoryBudget, HistoryMode, Size as EngineSize, Underline, Wide,
};

use crate::dump::{
    attr, CellDump, Colour, ColourDump, CursorDump, ModesDump, RowDump, StateDump, Width,
};
use crate::dump_graphics::{engine_dump, CELL};
use crate::subject::{Journal, Op, Subject, SubjectNew};
use crate::types::{AnswerPolicy, Level, NormEvent, Size, SubjectConfig};

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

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
    resize_request: Option<Size>,
    frame: Frame,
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
    let mut host = HostConfig::product_seeded(engine_size(size), SEED);
    host.history = history_of(cfg.scrollback);
    host.resize_pull_history = cfg.resize_pull_history;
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
    if cfg.graphics {
        let limits = GraphicsLimits::default();
        host.graphics = Some(
            GraphicsConfig::try_new(GraphicsPool::new(limits.pool_bytes()), limits)
                .expect("the default graphics limits are valid"),
        );
        host.live.cell_px = CELL;
        host.live.file_mediums = FileMediums::On;
    }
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
    /// The engine under test, read-only: for observers that call its public getters.
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// The engine under test, mutably: the digest recordings settle history before reading it.
    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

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
                        answers.push((id, None));
                    }
                    Effect::Request(id, Request::ReadFile(read)) => {
                        answers.push((id, Some(Answer::File(read_medium(read)))));
                    }
                    Effect::Request(id, Request::Decode(job)) => {
                        // Off the feed's thread, as a host runs it, and joined before the answer.
                        let answer =
                            std::thread::spawn(move || tililix_engine::graphics::decode::run(job))
                                .join()
                                .expect("the decode worker does not panic");
                        answers.push((id, Some(Answer::Decode(answer))));
                    }
                    Effect::Resize { rows, cols } => {
                        self.resize_request = Some(Size::new(rows, cols));
                    }
                    Effect::RequestCancelled(_) | Effect::SyncModeChanged => {}
                }
            }
            if answers.is_empty() {
                break;
            }
            for (id, answer) in answers {
                match answer {
                    Some(answer) => {
                        self.engine.answer(id, answer, &mut self.fx);
                    }
                    None => {
                        if let Some(body) = self.clipboard_answer() {
                            self.engine
                                .answer(id, Answer::Clipboard(body), &mut self.fx);
                        }
                    }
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
        // The oracle's reader resolves a cell as the app draws it today: a cell that holds text gets the
        // default foreground, inverse swaps the two colours and is not reported as an attribute, and bold
        // ANSI 0-7 text uses the bright entry. A cell without text keeps only its background (the
        // foreground when inverse). The engine hands the style over unresolved, so the dump resolves it
        // the same way.
        let has_text = !matches!(wide, Wide::SpacerTail | Wide::SpacerHead)
            && !cell_string(&self.engine, cell).is_empty();
        let inverse = a.inverse();
        let palette = self.engine.colours();
        let solid = |c: Colour, default: tililix_engine::parser::Rgb| match c {
            Colour::Default => Colour::Rgb(default.r, default.g, default.b),
            other => other,
        };
        if !has_text {
            let bg = if inverse {
                solid(self.colour(style.fg), palette.fg)
            } else {
                self.colour(style.bg)
            };
            return CellDump {
                text,
                width,
                fg: Colour::Default,
                bg,
                underline_colour: Colour::Default,
                underline: 0,
                attrs: 0,
                link,
            };
        }
        let bold_fg = match style.fg {
            Color::Palette(i) if a.bold() && i < 8 => Color::Palette(i + 8),
            other => other,
        };
        let fg = solid(self.colour(bold_fg), palette.fg);
        let (fg, bg) = if inverse {
            (solid(self.colour(style.bg), palette.bg), fg)
        } else {
            (fg, self.colour(style.bg))
        };
        CellDump {
            text,
            width,
            fg,
            bg,
            underline_colour: self.colour(style.underline_color),
            underline: match a.underline() {
                Underline::None => 0,
                Underline::Single => 1,
                Underline::Double => 2,
                Underline::Curly => 3,
                Underline::Dotted => 4,
                Underline::Dashed => 5,
            },
            attrs: attrs & !attr::INVERSE,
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
        // Compared by the last `scrollback` lines on both sides: libghostty prunes by page, and the line
        // continuing on the screen is one more than the stored ones.
        if let Some(keep) = self.cfg.scrollback.filter(|n| *n > 0) {
            let keep = usize::try_from(keep).unwrap_or(usize::MAX);
            lines.drain(..lines.len().saturating_sub(keep));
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
                // `collect` answers every request it saw; one still outstanding is cancelled.
                Some(id) if self.engine.outstanding().any(|o| o == id) => {
                    self.engine.cancel(id, &mut self.fx);
                }
                Some(_) => {}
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

    fn take_resize_request(&mut self) -> Option<Size> {
        self.resize_request.take()
    }

    fn read_state(&mut self, level: Level) -> StateDump {
        let history = self.history();
        let graphics = self
            .cfg
            .graphics
            .then(|| engine_dump(&mut self.engine, &mut self.frame, self.size.rows));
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
            history_cap: self
                .cfg
                .scrollback
                .map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX)),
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
            graphics,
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
            resize_request: None,
            frame: Frame::new(),
        }
    }
}

/// What the harness's host does for a file medium: `t=f` reads a regular file, `t=t` one named like
/// a Kitty temporary file under the temporary directory and then deletes it. Anything else, a read
/// past `max_bytes` included, is the one failure the program sees.
fn read_medium(read: MediumRead) -> FileAnswer {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::ffi::OsStrExt;
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(&read.path));
    let temp = read.medium == FileMedium::TempFile;
    if temp
        && !(path.starts_with(std::env::temp_dir())
            && path.to_string_lossy().contains("tty-graphics-protocol"))
    {
        return FileAnswer::Failed;
    }
    let result = (|| -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        file.seek(SeekFrom::Start(u64::from(read.offset)))?;
        let want = match read.size {
            0 => u64::from(read.max_bytes),
            n => u64::from(n),
        }
        .min(u64::from(read.max_bytes));
        let mut buf = Vec::new();
        file.take(want).read_to_end(&mut buf)?;
        Ok(buf)
    })();
    if temp {
        let _ = std::fs::remove_file(path);
    }
    match result {
        Ok(buf) => FileAnswer::Bytes {
            buf,
            lease: read.lease,
        },
        Err(_) => FileAnswer::Failed,
    }
}
