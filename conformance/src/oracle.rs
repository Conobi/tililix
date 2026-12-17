//! libghostty-vt, through `tililix-vt`'s safe API, as a [`Subject`].

use std::sync::Arc;

use tililix_vt::callbacks::Replies;
use tililix_vt::clipboard::ClipboardShared;
use tililix_vt::reader::RowText;
use tililix_vt::{enable_kitty_graphics, Cell, CellFlags, Color, Terminal, TerminalEvent};

use crate::dump::{
    attr, CellDump, Colour, ColourDump, CursorDump, ModesDump, RowDump, StateDump, Width,
};
use crate::dump_graphics::CELL;
use crate::subject::{Journal, Op, Subject, SubjectNew};
use crate::types::{AnswerPolicy, Level, NormEvent, Size, SubjectConfig};

/// The libghostty-vt oracle.
///
/// Clipboard reads and writes are allowed so their effects can be compared; a read is answered at
/// the end of the `feed` that raised it, by the [`AnswerPolicy`].
pub struct OracleSubject {
    term: Terminal,
    cfg: SubjectConfig,
    initial: Size,
    size: Size,
    journal: Journal,
    policy: AnswerPolicy,
    shared: Arc<ClipboardShared>,
    scratch: Replies,
    replies: Vec<Vec<u8>>,
    events: Vec<NormEvent>,
    pwd: Option<Vec<u8>>,
}

fn build_terminal(size: Size, cfg: &SubjectConfig) -> Terminal {
    let (rows, cols) = (usize::from(size.rows), usize::from(size.cols));
    let mut term = match cfg.scrollback {
        Some(0) => Terminal::without_scrollback(rows, cols),
        Some(n) => Terminal::new(rows, cols, usize::try_from(n).unwrap_or(usize::MAX)),
        None => Terminal::new(rows, cols, 0),
    }
    .expect("the oracle terminal is created");
    let c = &cfg.colours;
    term.set_default_colors(
        (c.foreground.0, c.foreground.1, c.foreground.2),
        (c.background.0, c.background.1, c.background.2),
        c.cursor.map(|k| (k.0, k.1, k.2)),
        &[],
    );
    term.set_terminfo_name(&cfg.terminfo)
        .expect("the terminfo name is accepted");
    if let Some(extension) = cfg.xt_checksum_extension {
        term.enable_xt_checksum(extension)
            .expect("the checksum extension is at most 31");
    }
    if !cfg.modes_2027 {
        term.feed(b"\x1b[?2027l");
    }
    if cfg.graphics {
        tililix_vt::install_png_decoder();
        enable_kitty_graphics(&mut term, GRAPHICS_STORAGE_BYTES)
            .expect("Kitty graphics are enabled");
        term.set_cell_size(CELL.0, CELL.1);
    }
    term
}

/// The image storage the oracle gets: the engine's default pool is of the same order.
const GRAPHICS_STORAGE_BYTES: u64 = 1 << 24;

impl OracleSubject {
    /// Runs libghostty's idle page compression until it reports no more work, as a host does once output stops.
    pub fn compress_until_done(&mut self) {
        // Each step encodes at most one page, so a pass is bounded by the page count.
        for _ in 0..1_000_000 {
            if self.term.compress_step() != tililix_vt::compression::CompressionStep::Pending {
                return;
            }
        }
    }

    /// Rows kept, scrollback plus screen: lets a speed comparison assert that nothing was pruned.
    #[must_use]
    pub fn retained_rows(&self) -> u64 {
        self.term
            .scrollback_rows()
            .saturating_add(u64::from(self.size.rows))
    }

    fn collect(&mut self) {
        self.term.drain_write_pty_into(&mut self.scratch);
        self.replies.extend(self.scratch.iter().map(<[u8]>::to_vec));
        let mut raw = Vec::new();
        self.term.drain_events_into(&mut raw);
        let mut late = Vec::new();
        for event in raw {
            match event {
                TerminalEvent::TitleChanged(t) => self.events.push(NormEvent::Title(t)),
                TerminalEvent::Bell => self.events.push(NormEvent::Bell),
                TerminalEvent::PwdReported(p) => {
                    self.pwd = Some(p.clone());
                    self.events.push(NormEvent::Pwd(p));
                }
                TerminalEvent::DesktopNotification { title, body } => {
                    self.events.push(NormEvent::Notification { title, body });
                }
                TerminalEvent::Progress(p) => {
                    self.events.push(NormEvent::Progress(format!("{p:?}")))
                }
                TerminalEvent::ClipboardWrite(w) => self.events.push(NormEvent::ClipboardWrite {
                    target: format!("{:?}", w.target),
                    text: w.text,
                }),
                TerminalEvent::ClipboardRead(r) => {
                    match &self.policy {
                        AnswerPolicy::Deny => late.push(r.answer("")),
                        AnswerPolicy::AnswerWith(bytes) => {
                            late.push(r.answer(&String::from_utf8_lossy(bytes)));
                        }
                        AnswerPolicy::CancelAll => {}
                    }
                    self.shared.read_answered();
                }
            }
        }
        self.replies.extend(late);
    }

    /// Scrollback as logical lines: soft wraps joined, trailing blanks trimmed, trailing blank
    /// lines dropped. A line that continues on the screen ends at the top of it.
    ///
    /// The reader reports a blank row as not wrapped, though an erase or a wide scalar that wrapped
    /// from an empty row can leave one that is; the raw wrap flag of each blank row is read here by
    /// scrolling the viewport to it, and the cells the reader leaves out of a wrapped row before a
    /// wide scalar are counted as the blanks the engine keeps.
    fn history(&mut self) -> Vec<String> {
        let total = self.term.scrollback_rows();
        let cols = usize::from(self.size.cols);
        let (mut rows, mut buf) = (Vec::<(String, bool)>::new(), RowText::new());
        let mut at = 0u64;
        while at < total {
            let end = (at + 4096).min(total);
            self.term
                .read_rows(at..end, &mut buf)
                .expect("history rows are inside the screen");
            for i in 0..buf.rows() {
                rows.push((
                    String::from_utf8_lossy(buf.row(i)).into_owned(),
                    buf.wrapped[i],
                ));
            }
            at = end;
        }
        let starts_wide =
            |r: Option<&(String, bool)>| r.and_then(|(t, _)| t.chars().next()).is_some_and(is_wide);
        let mut scrolled = false;
        for i in 0..rows.len() {
            if rows[i].0.is_empty() && !rows[i].1 && i + 1 < rows.len() {
                self.term.scroll_viewport_to_row(i as u64);
                scrolled = true;
                rows[i].1 = self.term.snapshot().screen().is_row_wrapped(0);
            }
        }
        if scrolled {
            self.term.scroll_viewport_bottom();
        }
        let (mut lines, mut cur) = (Vec::new(), String::new());
        for i in 0..rows.len() {
            cur.push_str(&rows[i].0);
            if rows[i].1 {
                if starts_wide(rows.get(i + 1)) {
                    // The spacer head takes the last column; the cells before it that were never written stay blank.
                    let width: usize = rows[i]
                        .0
                        .chars()
                        .map(|c| if is_wide(c) { 2 } else { 1 })
                        .sum();
                    cur.push_str(&" ".repeat(cols.saturating_sub(1).saturating_sub(width)));
                }
            } else {
                lines.push(cur.trim_end_matches(' ').to_owned());
                cur.clear();
            }
        }
        if !cur.is_empty() {
            lines.push(cur.trim_end_matches(' ').to_owned());
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        // libghostty prunes by page, so it keeps the configured lines and up to a page more.
        if let Some(keep) = self.cfg.scrollback.filter(|n| *n > 0) {
            let keep = usize::try_from(keep).unwrap_or(usize::MAX);
            lines.drain(..lines.len().saturating_sub(keep));
        }
        lines
    }
}

fn colour(c: Color) -> Colour {
    match c {
        Color::Default => Colour::Default,
        Color::Rgb(r, g, b) => Colour::Rgb(r, g, b),
    }
}

fn row_text(cells: &[Cell]) -> String {
    let mut text = String::new();
    for cell in cells {
        if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
            continue;
        }
        cell.write_grapheme(&mut text);
    }
    text.trim_end_matches(' ').to_owned()
}

fn cell_dump(term: &Terminal, row: usize, col: usize, cell: &Cell) -> CellDump {
    let mut text = String::new();
    cell.write_grapheme(&mut text);
    let width = if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER_HEAD) {
        Width::SpacerHead
    } else if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
        Width::SpacerTail
    } else if cell.flags.contains(CellFlags::WIDE_CHAR) {
        Width::Wide
    } else {
        Width::Narrow
    };
    let a = &cell.attrs;
    let mut attrs = 0u8;
    for (on, bit) in [
        (a.bold, attr::BOLD),
        (a.italic, attr::ITALIC),
        (a.strikethrough, attr::STRIKE),
        (a.inverse, attr::INVERSE),
        (a.dim, attr::DIM),
        (a.invisible, attr::INVISIBLE),
    ] {
        if on {
            attrs |= bit;
        }
    }
    let link = cell.flags.contains(CellFlags::HYPERLINK).then(|| {
        let mut uri = Vec::new();
        term.hyperlink_at(row, col, &mut uri).then_some(uri)
    });
    CellDump {
        text,
        width,
        fg: colour(a.fg),
        bg: colour(a.bg),
        underline_colour: colour(a.underline_color),
        underline: a.underline as u8,
        attrs,
        link: link.flatten(),
    }
}

impl OracleSubject {
    /// The state as the incremental snapshot shows it.
    fn state(&mut self, level: Level) -> StateDump {
        // The viewport already sits at the bottom, so this only forces the snapshot to copy every row: an
        // incremental one shows a stale spacer head where libghostty cleared it without marking the row dirty.
        let history = self.history();
        self.term.scroll_viewport_bottom();
        let snap = self.term.snapshot();
        let screen = snap.screen();
        let rows = (0..screen.rows())
            .map(|r| {
                let cells = screen.row(r);
                let detail = if level >= Level::L1 {
                    cells
                        .iter()
                        .enumerate()
                        .map(|(c, cell)| cell_dump(&self.term, r, c, cell))
                        .collect()
                } else {
                    Vec::new()
                };
                RowDump {
                    text: row_text(cells),
                    wrapped: screen.is_row_wrapped(r),
                    cells: detail,
                }
            })
            .collect();
        let cursor = match snap.cursor() {
            Some(c) => CursorDump {
                row: u16::try_from(c.row).ok(),
                col: u16::try_from(c.col).ok(),
                pending_wrap: snap.modes().cursor_pending_wrap,
                shape: format!("{:?}", c.shape),
                visible: c.visible,
                blinking: c.blinking,
            },
            None => CursorDump {
                pending_wrap: snap.modes().cursor_pending_wrap,
                ..CursorDump::default()
            },
        };
        let reported = self.term.reported_colors();
        let modes = snap.modes();
        StateDump {
            size: self.size,
            screen: rows,
            history,
            history_cap: self
                .cfg
                .scrollback
                .map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX)),
            cursor,
            screen_key: format!("{:?}", snap.screen_key()),
            title: self.term.title(),
            pwd: self.pwd.clone(),
            colours: ColourDump {
                fg: reported.foreground,
                bg: reported.background,
                cursor: reported.cursor,
                palette: reported.palette.map(|p| p.to_vec()),
            },
            modes: ModesDump {
                reverse_video: modes.reverse_video,
                mouse_tracking: modes.mouse_tracking,
                alt_screen: modes.alt_screen,
            },
            probes: None,
            replies: Vec::new(),
            events: Vec::new(),
            graphics: self
                .cfg
                .graphics
                .then(|| crate::dump_graphics::oracle_dump(snap.kitty())),
        }
    }
}

impl Subject for OracleSubject {
    fn feed(&mut self, bytes: &[u8]) {
        self.journal.record(Op::Feed(bytes.to_vec()));
        self.term.feed(bytes);
        self.collect();
    }

    fn resize(&mut self, size: Size) -> Result<(), ()> {
        self.journal.record(Op::Resize(size));
        self.term
            .resize(usize::from(size.rows), usize::from(size.cols))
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
        let mut dump = self.state(level);
        // libghostty's renderer state keeps a spacer head it cleared without marking its row dirty, even
        // on a full copy. A head in the dump is read again from a terminal fed the same input in one go.
        let head = dump
            .screen
            .iter()
            .any(|r| r.cells.iter().any(|c| c.width == Width::SpacerHead));
        if head {
            let mut fresh = self.fresh();
            self.journal.replay(&mut fresh);
            dump.screen = fresh.state(level).screen;
        }
        dump
    }

    fn fresh(&self) -> Self {
        Self::new(self.initial, &self.cfg)
    }

    fn journal(&self) -> &Journal {
        &self.journal
    }
}

impl SubjectNew for OracleSubject {
    fn new(size: Size, cfg: &SubjectConfig) -> Self {
        let term = build_terminal(size, cfg);
        let shared = term.clipboard_shared();
        shared.set_writes_denied(false);
        shared.set_reads_denied(false);
        Self {
            term,
            cfg: cfg.clone(),
            initial: size,
            size,
            journal: Journal::recording(),
            policy: AnswerPolicy::Deny,
            shared,
            scratch: Replies::default(),
            replies: Vec::new(),
            events: Vec::new(),
            pwd: None,
        }
    }
}

/// Whether `c` takes two columns: the CJK, fullwidth and emoji blocks, enough to tell which row a
/// wide scalar starts when the reader's text is all there is.
fn is_wide(c: char) -> bool {
    matches!(u32::from(c),
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F1E6..=0x1F1FF | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF | 0x20000..=0x3FFFD)
}
