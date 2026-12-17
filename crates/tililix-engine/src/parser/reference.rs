//! Independent byte-at-a-time reference parser for tests and proofs.
//!
//! Written from the vt100.net tables and the spec's differences list: one `match` per state, one byte at a
//! time, its own UTF-8 decoder, owned events. It shares no scanner and no table with `ParserN`; only the
//! three kind functions are common inputs.

use super::event::{AbortReason, Leader, StreamKind, Terminator};
use super::kinds::{apc_kind, dcs_kind, osc_kind, Handling, StrKind};
use super::limits::{Limits, MAX_INTERMEDIATES};
use super::stats::ParserStats;

/// Owned copy of one event, comparable across parsers and chunkings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ev {
    Text(String),
    Control(u8),
    Esc(Vec<u8>, u8),
    Csi {
        leader: Option<Leader>,
        params: Vec<u16>,
        colons: u32,
        inter: Vec<u8>,
        fin: u8,
    },
    Osc {
        number: u16,
        payload: Vec<u8>,
        term: Terminator,
    },
    Dcs {
        params: Vec<u16>,
        inter: Vec<u8>,
        fin: u8,
        payload: Vec<u8>,
    },
    Begin(StreamKind),
    Data(Vec<u8>),
    End(Terminator),
    Abort(AbortReason),
}

/// Merges adjacent `Text` events and adjacent `Data` events: the chunk-independent form.
pub(crate) fn normalise(events: Vec<Ev>) -> Vec<Ev> {
    let mut out: Vec<Ev> = Vec::new();
    for event in events {
        let merged = match (out.last_mut(), &event) {
            (Some(Ev::Text(a)), Ev::Text(b)) => {
                a.push_str(b);
                true
            }
            (Some(Ev::Data(a)), Ev::Data(b)) => {
                a.extend_from_slice(b);
                true
            }
            _ => false,
        };
        if !merged {
            out.push(event);
        }
    }
    out
}

/// Reference machine states. CSI entry and param are one state plus the `seen` flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum S {
    Ground,
    Esc,
    EscInt,
    Csi,
    CsiInt,
    CsiIgnore,
    Dcs,
    DcsInt,
    DcsPass,
    DcsIgnore,
    OscNum,
    OscSmall,
    OscStream,
    OscSkip,
    ApcFirst,
    ApcStream,
    ApcSkip,
    SosPm,
    StrEsc,
}

/// The reference parser. `P` is the parameter limit.
#[derive(Clone, Debug)]
pub(crate) struct Reference<const P: usize> {
    pub(crate) s: S,
    pub(crate) parent: S,
    pub(crate) utf8: Vec<u8>,
    pub(crate) params: Vec<u16>,
    pub(crate) inter: Vec<u8>,
    pub(crate) leader: Option<Leader>,
    pub(crate) colons: u32,
    pub(crate) saw_colon: bool,
    pub(crate) tail_empty: bool,
    pub(crate) seen: bool,
    pub(crate) esc_refused: bool,
    pub(crate) fin: u8,
    pub(crate) payload: Vec<u8>,
    pub(crate) count: u32,
    pub(crate) budget: u32,
    pub(crate) kind: Option<StrKind>,
    pub(crate) num: u32,
    pub(crate) digits: u32,
    pub(crate) num_ok: bool,
    pub(crate) stats: ParserStats,
}

fn cont_range(held: &[u8]) -> (u8, u8) {
    match held {
        [0xE0] => (0xA0, 0xBF),
        [0xED] => (0x80, 0x9F),
        [0xF0] => (0x90, 0xBF),
        [0xF4] => (0x80, 0x8F),
        _ => (0x80, 0xBF),
    }
}

fn seq_len(lead: u8) -> usize {
    if lead < 0xE0 {
        2
    } else if lead < 0xF0 {
        3
    } else {
        4
    }
}

fn skip_of(s: S) -> S {
    match s {
        S::OscNum | S::OscSmall | S::OscStream => S::OscSkip,
        S::DcsPass | S::Dcs | S::DcsInt => S::DcsIgnore,
        S::ApcFirst | S::ApcStream => S::ApcSkip,
        other => other,
    }
}

impl<const P: usize> Reference<P> {
    pub(crate) fn new() -> Self {
        Reference {
            s: S::Ground,
            parent: S::Ground,
            utf8: Vec::new(),
            params: Vec::new(),
            inter: Vec::new(),
            leader: None,
            colons: 0,
            saw_colon: false,
            tail_empty: false,
            seen: false,
            esc_refused: false,
            fin: 0,
            payload: Vec::new(),
            count: 0,
            budget: 0,
            kind: None,
            num: 0,
            digits: 0,
            num_ok: true,
            stats: ParserStats::default(),
        }
    }

    /// Back to ground with every working field cleared; the statistics stay.
    fn clear(&mut self) {
        let stats = self.stats;
        *self = Reference::new();
        self.stats = stats;
    }

    fn begin_esc(&mut self) {
        self.clear();
        self.s = S::Esc;
    }

    fn is_string(&self) -> bool {
        matches!(
            self.s,
            S::DcsPass
                | S::DcsIgnore
                | S::OscNum
                | S::OscSmall
                | S::OscStream
                | S::OscSkip
                | S::ApcFirst
                | S::ApcStream
                | S::ApcSkip
                | S::SosPm
        )
    }

    pub(crate) fn is_ground(&self) -> bool {
        self.s == S::Ground && self.utf8.is_empty()
    }

    fn go_skip(&mut self, s: S) {
        self.s = s;
        self.kind = None;
        self.budget = 0;
        self.count = 0;
        self.payload.clear();
    }

    pub(crate) fn feed(&mut self, bytes: &[u8], lim: &Limits, out: &mut Vec<Ev>) {
        for &b in bytes {
            self.byte(b, lim, out);
        }
    }

    pub(crate) fn byte(&mut self, b: u8, lim: &Limits, out: &mut Vec<Ev>) {
        match self.s {
            S::Ground => self.ground(b, out),
            S::StrEsc => self.str_esc(b, lim, out),
            _ => self.other(b, lim, out),
        }
    }

    fn ground(&mut self, b: u8, out: &mut Vec<Ev>) {
        if !self.utf8.is_empty() {
            let (lo, hi) = cont_range(&self.utf8);
            if (lo..=hi).contains(&b) {
                self.utf8.push(b);
                if self.utf8.len() == seq_len(self.utf8[0]) {
                    let text =
                        String::from_utf8(std::mem::take(&mut self.utf8)).unwrap_or_default();
                    if !text.chars().all(|c| ('\u{80}'..='\u{9f}').contains(&c)) {
                        out.push(Ev::Text(text));
                    }
                }
                return;
            }
            self.utf8.clear();
            self.stats.replacement_chars += 1;
            out.push(Ev::Text("\u{FFFD}".into()));
        }
        match b {
            0x1B => self.begin_esc(),
            0x18 | 0x1A | 0x7F => {}
            0x00..=0x1F => out.push(Ev::Control(b)),
            0x20..=0x7E => out.push(Ev::Text(char::from(b).to_string())),
            0xC2..=0xF4 => self.utf8.push(b),
            _ => {
                self.stats.replacement_chars += 1;
                out.push(Ev::Text("\u{FFFD}".into()));
            }
        }
    }

    fn other(&mut self, b: u8, lim: &Limits, out: &mut Vec<Ev>) {
        let string = self.is_string();
        match b {
            0x1B => {
                if string {
                    self.parent = self.s;
                    self.s = S::StrEsc;
                } else {
                    self.begin_esc();
                }
                return;
            }
            0x18 | 0x1A => {
                if string {
                    self.stats.strings_cancelled += 1;
                    if matches!(self.s, S::OscStream | S::ApcStream) {
                        out.push(Ev::Abort(AbortReason::Cancelled));
                    }
                }
                self.clear();
                return;
            }
            0x80..=0xFF if !string => {
                self.stats.cancelled_by_high_byte += 1;
                self.clear();
                self.ground(b, out);
                return;
            }
            _ => {}
        }
        match self.s {
            S::Esc | S::EscInt => self.esc(b, out),
            S::Csi | S::CsiInt => self.csi(b, out),
            S::CsiIgnore => match b {
                0x40..=0x7E => self.clear(),
                0x00..=0x1F => out.push(Ev::Control(b)),
                _ => {}
            },
            S::Dcs | S::DcsInt => self.dcs_header(b, lim),
            _ => self.string_byte(b, lim, out),
        }
    }

    fn esc(&mut self, b: u8, out: &mut Vec<Ev>) {
        match b {
            0x00..=0x1F => out.push(Ev::Control(b)),
            0x7F => {}
            0x20..=0x2F => {
                if self.inter.len() >= MAX_INTERMEDIATES {
                    if !self.esc_refused {
                        self.esc_refused = true;
                        self.stats.esc_intermediates_dropped += 1;
                    }
                } else {
                    self.inter.push(b);
                }
                self.s = S::EscInt;
            }
            0x30..=0x7E => {
                if self.esc_refused {
                    self.clear();
                    return;
                }
                if self.s == S::Esc {
                    let next = match b {
                        b'[' => Some(S::Csi),
                        b']' => Some(S::OscNum),
                        b'P' => Some(S::Dcs),
                        b'_' => Some(S::ApcFirst),
                        b'X' | b'^' => Some(S::SosPm),
                        _ => None,
                    };
                    if let Some(next) = next {
                        self.clear();
                        self.s = next;
                        return;
                    }
                }
                out.push(Ev::Esc(self.inter.clone(), b));
                self.clear();
            }
            _ => {}
        }
    }

    fn new_param(&mut self) -> bool {
        if self.params.len() >= P {
            false
        } else {
            self.params.push(0);
            self.tail_empty = true;
            true
        }
    }

    /// A digit, `;` or `:`; `false` when a 33rd parameter had to be refused.
    fn digit_or_sep(&mut self, b: u8) -> bool {
        if self.params.is_empty() && !self.new_param() {
            return false;
        }
        let last = self.params.len() - 1;
        if b.is_ascii_digit() {
            self.tail_empty = false;
            let wide = u32::from(self.params[last]) * 10 + u32::from(b - b'0');
            self.params[last] = wide.min(65535) as u16;
            return true;
        }
        if b == b':' {
            self.saw_colon = true;
            self.colons |= 1u32.checked_shl(last as u32).unwrap_or(0);
        }
        self.new_param()
    }

    fn csi(&mut self, b: u8, out: &mut Vec<Ev>) {
        let after_inter = self.s == S::CsiInt;
        match b {
            0x00..=0x1F => out.push(Ev::Control(b)),
            0x7F => {}
            0x20..=0x2F => {
                if self.inter.len() >= MAX_INTERMEDIATES {
                    self.stats.csi_intermediates_dropped += 1;
                    self.s = S::CsiIgnore;
                } else {
                    self.inter.push(b);
                    self.s = S::CsiInt;
                }
            }
            0x30..=0x3F if after_inter => {
                self.stats.csi_malformed += 1;
                self.s = S::CsiIgnore;
            }
            0x3C..=0x3F => {
                if self.seen {
                    self.stats.csi_malformed += 1;
                    self.s = S::CsiIgnore;
                } else {
                    self.leader = Leader::from_byte(b);
                    self.seen = true;
                }
            }
            0x30..=0x3B => {
                self.seen = true;
                if !self.digit_or_sep(b) {
                    self.stats.csi_params_dropped += 1;
                    self.s = S::CsiIgnore;
                }
            }
            0x40..=0x7E => {
                if self.saw_colon && b != b'm' {
                    self.stats.csi_colon_dropped += 1;
                } else {
                    let mut params = self.params.clone();
                    if self.tail_empty
                        && matches!(self.leader, Some(Leader::Eq | Leader::Gt | Leader::Lt))
                        && b == b'u'
                    {
                        params.pop();
                    }
                    out.push(Ev::Csi {
                        leader: self.leader,
                        params,
                        colons: self.colons,
                        inter: self.inter.clone(),
                        fin: b,
                    });
                }
                self.clear();
            }
            _ => {}
        }
    }

    fn dcs_refuse(&mut self) {
        self.stats.dcs_header_dropped += 1;
        self.go_skip(S::DcsIgnore);
    }

    fn dcs_header(&mut self, b: u8, lim: &Limits) {
        match b {
            0x00..=0x1F | 0x7F => {}
            0x20..=0x2F => {
                if self.inter.len() >= MAX_INTERMEDIATES {
                    self.dcs_refuse();
                } else {
                    self.inter.push(b);
                    self.s = S::DcsInt;
                }
            }
            0x30..=0x3F if self.s == S::DcsInt => self.dcs_refuse(),
            0x3A | 0x3C..=0x3F => self.dcs_refuse(),
            0x30..=0x3B if !self.digit_or_sep(b) => self.dcs_refuse(),
            0x30..=0x3B => {}
            0x40..=0x7E => {
                self.fin = b;
                match dcs_kind(&self.inter, b) {
                    Handling::Small(kind) => {
                        self.s = S::DcsPass;
                        self.kind = Some(kind);
                        self.budget = lim.budget(kind);
                        self.count = 0;
                        self.payload.clear();
                    }
                    _ => self.go_skip(S::DcsIgnore),
                }
            }
            _ => {}
        }
    }

    fn begin_stream(&mut self, s: S, kind: StrKind, lim: &Limits, out: &mut Vec<Ev>) {
        self.s = s;
        self.kind = Some(kind);
        self.budget = lim.budget(kind);
        self.count = 0;
        self.payload.clear();
        out.push(Ev::Begin(kind.stream().expect("a stream kind")));
    }

    fn string_byte(&mut self, b: u8, lim: &Limits, out: &mut Vec<Ev>) {
        match self.s {
            S::OscNum => match b {
                b'0'..=b'9' => {
                    if self.digits == 1 && self.num == 0 {
                        self.num_ok = false;
                    }
                    self.digits = (self.digits + 1).min(5);
                    if self.digits > 4 {
                        self.num_ok = false;
                    }
                    self.num = (self.num * 10 + u32::from(b - b'0')).min(65535);
                }
                b';' => {
                    if self.digits == 0 || !self.num_ok {
                        self.go_skip(S::OscSkip);
                        return;
                    }
                    match osc_kind(self.num as u16) {
                        Handling::Small(kind) => {
                            self.s = S::OscSmall;
                            self.kind = Some(kind);
                            self.budget = lim.budget(kind);
                            self.count = 0;
                            self.payload.clear();
                        }
                        Handling::Stream(kind) => self.begin_stream(S::OscStream, kind, lim, out),
                        Handling::Skip => self.go_skip(S::OscSkip),
                    }
                }
                0x07 => self.finish(Terminator::Bel, out),
                _ => self.go_skip(S::OscSkip),
            },
            S::OscSmall | S::OscStream | S::OscSkip => match b {
                0x07 => self.finish(Terminator::Bel, out),
                0x00..=0x1F => {}
                _ => self.take(b, out),
            },
            S::DcsPass if b != 0x7F => self.take(b, out),
            S::ApcFirst => match apc_kind(b) {
                Handling::Stream(kind) => self.begin_stream(S::ApcStream, kind, lim, out),
                _ => self.go_skip(S::ApcSkip),
            },
            S::ApcStream => self.take(b, out),
            _ => {}
        }
    }

    /// One payload byte of a buffered or streamed string, checked against the latched budget first.
    fn take(&mut self, b: u8, out: &mut Vec<Ev>) {
        match self.s {
            S::OscSmall | S::DcsPass => {
                if self.count >= self.budget {
                    self.over_budget();
                } else {
                    self.payload.push(b);
                    self.count += 1;
                }
            }
            S::OscStream | S::ApcStream => {
                if self.count >= self.budget {
                    out.push(Ev::Abort(AbortReason::OverBudget));
                    self.over_budget();
                } else {
                    self.count += 1;
                    out.push(Ev::Data(vec![b]));
                }
            }
            _ => {}
        }
    }

    fn over_budget(&mut self) {
        if let Some(kind) = self.kind {
            self.stats.strings_over_budget[kind.index()] += 1;
        }
        self.go_skip(skip_of(self.s));
    }

    fn finish(&mut self, term: Terminator, out: &mut Vec<Ev>) {
        let state = if self.s == S::StrEsc {
            self.parent
        } else {
            self.s
        };
        match state {
            S::OscNum
                if self.digits > 0
                    && self.num_ok
                    && matches!(osc_kind(self.num as u16), Handling::Small(_)) =>
            {
                out.push(Ev::Osc {
                    number: self.num as u16,
                    payload: Vec::new(),
                    term,
                });
            }
            S::OscSmall => out.push(Ev::Osc {
                number: self.num as u16,
                payload: self.payload.clone(),
                term,
            }),
            S::OscStream | S::ApcStream => out.push(Ev::End(term)),
            S::DcsPass => out.push(Ev::Dcs {
                params: self.params.clone(),
                inter: self.inter.clone(),
                fin: self.fin,
                payload: self.payload.clone(),
            }),
            _ => {}
        }
        self.clear();
    }

    fn str_esc(&mut self, b: u8, lim: &Limits, out: &mut Vec<Ev>) {
        if b == b'\\' {
            self.finish(Terminator::St, out);
            return;
        }
        self.stats.strings_cancelled_by_esc += 1;
        if matches!(self.parent, S::OscStream | S::ApcStream) {
            out.push(Ev::Abort(AbortReason::Cancelled));
        }
        self.begin_esc();
        self.byte(b, lim, out);
    }
}

/// Runs `bytes` through a fresh reference parser.
pub(crate) fn run<const P: usize>(bytes: &[u8], lim: &Limits) -> (Vec<Ev>, Reference<P>) {
    let mut reference = Reference::<P>::new();
    let mut out = Vec::new();
    reference.feed(bytes, lim, &mut out);
    (out, reference)
}

use super::machine::ParserN;
use super::table::State;

fn map_state(state: State) -> S {
    match state {
        State::Ground => S::Ground,
        State::Escape => S::Esc,
        State::EscapeIntermediate => S::EscInt,
        State::CsiEntry | State::CsiParam => S::Csi,
        State::CsiIntermediate => S::CsiInt,
        State::CsiIgnore => S::CsiIgnore,
        State::DcsEntry | State::DcsParam => S::Dcs,
        State::DcsIntermediate => S::DcsInt,
        State::DcsSmall => S::DcsPass,
        State::DcsIgnore => S::DcsIgnore,
        State::OscNumber => S::OscNum,
        State::OscSmall => S::OscSmall,
        State::OscStream => S::OscStream,
        State::OscSkip => S::OscSkip,
        State::ApcFirst => S::ApcFirst,
        State::ApcStream => S::ApcStream,
        State::ApcSkip => S::ApcSkip,
        State::SosPmSkip => S::SosPm,
        State::StringEsc => S::StrEsc,
    }
}

impl<const P: usize> Reference<P> {
    /// The reference state a production parser stands for, live fields only.
    pub(crate) fn from_parser(p: &ParserN<P>) -> Self {
        let mut r = Reference::new();
        r.s = map_state(p.state);
        r.parent = map_state(p.resume);
        r.utf8 = p
            .tail
            .get(..usize::from(p.tail_len))
            .unwrap_or(&[])
            .to_vec();
        r.params = p.csi.params_slice().to_vec();
        r.inter = p.csi.inter_slice().to_vec();
        r.leader = p.csi.leader;
        r.colons = p.csi.colons;
        r.saw_colon = p.csi.saw_colon;
        r.tail_empty = p.csi.tail_empty;
        r.seen = p.state == State::CsiParam || p.csi.leader.is_some();
        r.esc_refused = p.csi.refused;
        r.fin = p.csi.final_byte;
        r.payload = p.buf.clone();
        r.count = p.cur.count;
        r.budget = p.cur.budget;
        r.kind = p.cur.kind;
        r.num = u32::from(p.cur.num);
        r.digits = u32::from(p.cur.digits);
        r.num_ok = p.cur.num_ok;
        r
    }

    /// A copy with every field that is dead in the current state reset, for comparing states.
    fn live(&self) -> Self {
        let mut l = Reference::new();
        l.s = self.s;
        let string = matches!(
            self.s,
            S::DcsPass
                | S::DcsIgnore
                | S::OscNum
                | S::OscSmall
                | S::OscStream
                | S::OscSkip
                | S::ApcFirst
                | S::ApcStream
                | S::ApcSkip
                | S::SosPm
                | S::StrEsc
        );
        let parent = if self.s == S::StrEsc {
            self.parent
        } else {
            self.s
        };
        if self.s == S::StrEsc {
            l.parent = self.parent;
        }
        if self.s == S::Ground {
            l.utf8 = self.utf8.clone();
        }
        if matches!(self.s, S::EscInt | S::Csi | S::CsiInt | S::Dcs | S::DcsInt)
            || parent == S::DcsPass
        {
            l.params = self.params.clone();
            l.inter = self.inter.clone();
            l.leader = self.leader;
            l.colons = self.colons;
            l.saw_colon = self.saw_colon;
            l.fin = self.fin;
            l.esc_refused = self.esc_refused;
            l.seen = self.seen && self.s == S::Csi;
        }
        if string {
            l.payload = self.payload.clone();
            l.count = self.count;
            l.budget = self.budget;
            l.kind = self.kind;
        }
        if parent == S::OscNum {
            l.num = self.num;
            l.digits = self.digits;
            l.num_ok = self.num_ok;
        }
        if parent == S::OscSmall {
            l.num = self.num;
        }
        l
    }

    /// Whether the two reference states are the same live state.
    pub(crate) fn same_state(&self, other: &Self) -> bool {
        format!("{:?}", self.live()) == format!("{:?}", other.live())
    }
}
