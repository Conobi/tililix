//! Replies to queries and the host-driven reports, built only from typed values: no request byte is ever
//! copied into a reply, so a program cannot make the terminal echo an escape sequence of its choosing.

use super::coord::{sat_add, sat_sub};
use super::modes::{decrqm, Mode};
use super::state::Term;
use crate::effects::{
    Da1, DecrqssReply, HostText, Reply, ReplyQueue, ReportColour, Scheme, SgrReport, SizeReply,
    TcapValue,
};
use crate::input::{KittyFlags, KittySetMode};
use crate::parser::{
    CursorShape, Da, DecrqssKind, Dsr, FlagSet, KittyKeyboardOp, Query, SizeQuery, TcapNames,
};
use crate::storage::{Color, Size, Style, Underline};

/// Where replies go. The queue counts what it refuses, so a refusal is never an error here.
pub(crate) trait ReplyOut {
    /// Queues one reply.
    fn reply(&mut self, reply: Reply<'_>);
}

impl ReplyOut for ReplyQueue {
    fn reply(&mut self, reply: Reply<'_>) {
        let _ = self.push_reply(reply);
    }
}

/// Most capability entries a host table holds.
pub(crate) const MAX_TCAP_ENTRIES: usize = 512;

/// The capabilities XTGETTCAP can answer: names and values the host chose, never request bytes.
#[derive(Clone, Debug, Default)]
pub(crate) struct TcapTable {
    entries: Vec<(&'static str, TcapValue)>,
}

#[allow(dead_code)] // read by tests and the harness rig only
impl TcapTable {
    /// A table holding `TN`, the terminfo name.
    pub(crate) fn new(terminfo_name: &HostText) -> Self {
        let mut table = TcapTable::default();
        table.insert(
            "TN",
            TcapValue::Bytes(terminfo_name.as_str().as_bytes().to_vec()),
        );
        table
    }

    /// Adds an entry; `false` for a duplicate name or a full table.
    pub(crate) fn insert(&mut self, name: &'static str, value: TcapValue) -> bool {
        if self.entries.len() >= MAX_TCAP_ENTRIES || self.entries.iter().any(|(n, _)| *n == name) {
            return false;
        }
        self.entries.push((name, value));
        true
    }

    /// The entry named `name` (decoded request bytes), with the table's own spelling.
    pub(crate) fn lookup(&self, name: &[u8]) -> Option<(&'static str, &TcapValue)> {
        self.entries
            .iter()
            .find(|(n, _)| n.as_bytes() == name)
            .map(|(n, v)| (*n, v))
    }

    /// Entries held.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// What replies read of the host. `cell_px` is `(width, height)` in device pixels, `(0, 0)` while unknown.
#[derive(Clone, Debug)]
pub(crate) struct HostFacts {
    pub(crate) da1: Da1,
    pub(crate) da2_firmware: u16,
    pub(crate) da3_unit_id: u32,
    pub(crate) xtversion: HostText,
    pub(crate) answerback: HostText,
    pub(crate) tcap: TcapTable,
    pub(crate) scheme: Scheme,
    pub(crate) visible: bool,
    /// Whether the pane has the keyboard, for the report DECSET 1004 answers with.
    pub(crate) focused: bool,
    pub(crate) cell_px: (u32, u32),
}

impl HostFacts {
    /// VT220 with 132 columns, selective erase, ANSI colour and clipboard; dark scheme; visible; cell size unknown.
    pub(crate) fn new(xtversion: HostText, answerback: HostText, terminfo_name: &HostText) -> Self {
        HostFacts {
            da1: Da1::new(62, &[1, 6, 22, 52]),
            da2_firmware: 0,
            da3_unit_id: 0,
            xtversion,
            answerback,
            tcap: TcapTable::new(terminfo_name),
            scheme: Scheme::Dark,
            visible: true,
            focused: false,
            cell_px: (0, 0),
        }
    }
}

impl HostFacts {
    /// Rebuilds the XTGETTCAP table for a new terminfo name.
    pub(crate) fn set_terminfo(&mut self, name: &HostText) {
        self.tcap = TcapTable::new(name);
    }
}

#[cfg(any(test, feature = "harness"))]
impl HostFacts {
    /// Fixed printable texts, for tests and the harness.
    #[allow(clippy::expect_used)]
    pub(crate) fn for_tests() -> Self {
        let text = |s: &str| HostText::new_or_empty(s).expect("printable ASCII");
        HostFacts::new(
            text("tililix-test 1"),
            text(""),
            &text("xterm-tililix-256color"),
        )
    }
}

/// The cursor as CPR and DECXCPR report it: 1-based, and relative to the margin corner under origin mode.
fn cursor_report(term: &Term) -> (u16, u16) {
    let c = term.screen_state().cursor;
    if term.modes.get(Mode::Origin) {
        (
            sat_add(sat_sub(c.row, term.region.top), 1),
            sat_add(sat_sub(c.col, term.region.left), 1),
        )
    } else {
        (sat_add(c.row, 1), sat_add(c.col, 1))
    }
}

fn device_status(term: &Term, facts: &HostFacts, out: &mut dyn ReplyOut, dsr: Dsr) {
    match dsr {
        Dsr::OperatingStatus => out.reply(Reply::OperatingStatusOk),
        Dsr::CursorPosition => {
            let (row, col) = cursor_report(term);
            out.reply(Reply::CursorPosition { row, col });
        }
        Dsr::CursorPositionDec => {
            let (row, col) = cursor_report(term);
            out.reply(Reply::CursorPositionDec { row, col });
        }
        Dsr::ColourScheme => out.reply(Reply::ColourScheme(facts.scheme)),
        Dsr::Visibility => out.reply(Reply::Visibility(facts.visible)),
    }
}

fn report_colour(c: Color) -> Option<ReportColour> {
    match c {
        Color::Default => None,
        Color::Palette(n) => Some(ReportColour::Indexed(n)),
        Color::Rgb(r, g, b) => Some(ReportColour::Rgb(r, g, b)),
    }
}

fn underline_code(u: Underline) -> u8 {
    match u {
        Underline::None => 0,
        Underline::Single => 1,
        Underline::Double => 2,
        Underline::Curly => 3,
        Underline::Dotted => 4,
        Underline::Dashed => 5,
    }
}

/// The pen as DECRQSS `m` reports it: attributes and colours of the style, nothing from the request.
fn sgr_report(s: &Style) -> SgrReport {
    SgrReport {
        bold: s.attrs.bold(),
        faint: s.attrs.faint(),
        italic: s.attrs.italic(),
        underline: underline_code(s.attrs.underline()),
        overline: s.attrs.overline(),
        blink: s.attrs.blink(),
        inverse: s.attrs.inverse(),
        invisible: s.attrs.invisible(),
        strike: s.attrs.strike(),
        fg: report_colour(s.fg),
        bg: report_colour(s.bg),
    }
}

/// The DECSCUSR number for the shape and the blink bit (1 to 6).
fn cursor_style_number(term: &Term) -> u8 {
    let blink = term.modes.get(Mode::CursorBlinking);
    match (term.cursor_style.shape, blink) {
        (CursorShape::Block, true) => 1,
        (CursorShape::Block, false) => 2,
        (CursorShape::Underline, true) => 3,
        (CursorShape::Underline, false) => 4,
        (CursorShape::Bar, true) => 5,
        (CursorShape::Bar, false) => 6,
    }
}

/// DECRQSS: `s` is valid only while mode 69 is set; an unknown selector is invalid.
fn decrqss(term: &Term, kind: DecrqssKind) -> DecrqssReply {
    let r = term.region;
    match kind {
        DecrqssKind::Sgr => DecrqssReply::Sgr(sgr_report(&term.screen_state().pen.style.style())),
        DecrqssKind::TopBottom => DecrqssReply::TopBottom {
            top: sat_add(r.top, 1),
            bottom: sat_add(r.bottom, 1),
        },
        DecrqssKind::LeftRight if term.modes.get(Mode::LeftRightMargins) => {
            DecrqssReply::LeftRight {
                left: sat_add(r.left, 1),
                right: sat_add(r.right, 1),
            }
        }
        DecrqssKind::CursorStyle => DecrqssReply::CursorStyle(cursor_style_number(term)),
        DecrqssKind::LeftRight | DecrqssKind::Other => DecrqssReply::Invalid,
    }
}

/// XTGETTCAP: one reply per requested name, as many as the request carries (the string budget bounds that,
/// the reply queue's cap bounds the answers). A hit carries the
/// table's own name and value; a miss or a malformed name carries nothing of the request.
fn xtgettcap(facts: &HostFacts, out: &mut dyn ReplyOut, names: TcapNames<'_>) {
    for request in names.iter() {
        match request.name().and_then(|name| facts.tcap.lookup(name)) {
            Some((name, value)) => out.reply(Reply::TcapFound { name, value }),
            None => out.reply(Reply::TcapMissing),
        }
    }
}

/// Answers one query. Every arm builds a typed `Reply`; none reads the request's bytes.
pub(crate) fn query(term: &Term, facts: &HostFacts, out: &mut dyn ReplyOut, q: Query<'_>) {
    match q {
        Query::DeviceAttributes(Da::Primary) => out.reply(Reply::Da1(facts.da1)),
        Query::DeviceAttributes(Da::Secondary) => {
            out.reply(Reply::Da2 {
                firmware: facts.da2_firmware,
            });
        }
        Query::DeviceAttributes(Da::Tertiary) => out.reply(Reply::Da3 {
            unit_id: facts.da3_unit_id,
        }),
        Query::DeviceStatus(dsr) => device_status(term, facts, out, dsr),
        Query::Mode { ansi, number } => out.reply(Reply::Decrpm {
            ansi,
            number,
            state: decrqm(term, ansi, number),
        }),
        Query::XtVersion => out.reply(Reply::XtVersion(&facts.xtversion)),
        Query::XtGetTcap(names) => xtgettcap(facts, out, names),
        Query::Decrqss(kind) => out.reply(Reply::Decrqss(decrqss(term, kind))),
        Query::Size(q) => {
            if let Some(reply) = size_reply(term, facts, q) {
                out.reply(Reply::Size(reply));
            }
        }
    }
}

fn pixels(count: u16, cell: u32) -> u64 {
    u64::from(cell).saturating_mul(u64::from(count))
}

/// The answer to `CSI 14, 16, 18, 19 t`; the pixel forms need a known cell size.
fn size_reply(term: &Term, facts: &HostFacts, q: SizeQuery) -> Option<SizeReply> {
    let Size { rows, cols } = term.size;
    let (w, h) = facts.cell_px;
    let known = w > 0 && h > 0;
    match q {
        SizeQuery::TextPixels => known.then(|| SizeReply::TextPixels {
            height_px: pixels(rows, h),
            width_px: pixels(cols, w),
        }),
        SizeQuery::CellPixels => known.then_some(SizeReply::CellPixels {
            height_px: h,
            width_px: w,
        }),
        SizeQuery::TextChars => Some(SizeReply::TextChars { rows, cols }),
        SizeQuery::ScreenChars => Some(SizeReply::ScreenChars { rows, cols }),
    }
}

/// Mode 2048: the in-band size report, sent when the mode is set and after every resize while it is.
pub(crate) fn size_report_2048(term: &Term, facts: &HostFacts, out: &mut dyn ReplyOut) {
    let Size { rows, cols } = term.size;
    let (w, h) = facts.cell_px;
    out.reply(Reply::Size(SizeReply::InBand {
        rows,
        cols,
        height_px: pixels(rows, h),
        width_px: pixels(cols, w),
    }));
}

/// The Kitty keyboard operations of the active screen's stack; the query is the only one that replies.
pub(crate) fn kitty_keyboard(term: &mut Term, out: &mut dyn ReplyOut, op: KittyKeyboardOp) {
    let stack = &mut term.screen_state_mut().kitty;
    match op {
        KittyKeyboardOp::Query => out.reply(Reply::KittyKeyboardFlags(stack.current().bits())),
        KittyKeyboardOp::Push(flags) => stack.push(KittyFlags::from_bits_truncate(flags)),
        KittyKeyboardOp::Pop(n) => stack.pop(usize::from(n)),
        KittyKeyboardOp::Set { flags, how } => {
            let mode = match how {
                FlagSet::Replace => KittySetMode::Set,
                FlagSet::Or => KittySetMode::Or,
                FlagSet::AndNot => KittySetMode::Not,
            };
            stack.set(mode, KittyFlags::from_bits_truncate(flags));
        }
    }
}

/// The host's scheme changed: store it, and report it once if mode 2031 is set and the value differs.
pub(crate) fn scheme_changed(
    term: &Term,
    facts: &mut HostFacts,
    scheme: Scheme,
    out: &mut dyn ReplyOut,
) {
    let changed = facts.scheme != scheme;
    facts.scheme = scheme;
    if changed && term.modes.get(Mode::ReportColourScheme) {
        out.reply(Reply::ColourScheme(scheme));
    }
}

/// The pane's visibility changed: store it, and report it once if mode 2033 is set and the value differs.
pub(crate) fn visibility_changed(
    term: &Term,
    facts: &mut HostFacts,
    visible: bool,
    out: &mut dyn ReplyOut,
) {
    let changed = facts.visible != visible;
    facts.visible = visible;
    if changed && term.modes.get(Mode::ReportVisibility) {
        out.reply(Reply::Visibility(visible));
    }
}

/// ENQ: the configured answerback; nothing at all while it is empty.
pub(crate) fn enquiry(facts: &HostFacts, out: &mut dyn ReplyOut) {
    if !facts.answerback.is_empty() {
        out.reply(Reply::Answerback(&facts.answerback));
    }
}
