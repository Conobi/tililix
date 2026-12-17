//! The harness's own sequence scanner: ground boundaries for checkpoints, decoded sequences for
//! triggers and DECRQCRA interception, and whole-sequence units for the minimiser.

use std::ops::Range;

/// What a scanned item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    C0,
    Esc,
    Csi,
    Osc,
    Dcs,
    Apc,
    Pm,
    Sos,
}

/// One complete sequence: byte range, and for CSI the private marker, parameters, intermediates
/// and final byte; for strings the payload (first 4 KiB).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seq {
    pub kind: Kind,
    pub start: usize,
    /// Exclusive.
    pub end: usize,
    /// `?`, `>`, `=`, `<` or 0.
    pub intro: u8,
    /// Numeric parameters; an empty one is 0, `:` separates like `;`.
    pub params: Vec<u32>,
    /// The last parameter is empty (`1;` or `1:`, not `1;0`), so a reader that drops it differs.
    pub trailing_empty: bool,
    /// Some parameter, at any position, has no digit (`;;`, a leading `;`, `1:`).
    pub empty_param: bool,
    /// A `:` separates two parameters (a colon sub-parameter group).
    pub colon: bool,
    pub inter: Vec<u8>,
    /// The final byte (CSI, ESC), the control byte (C0) or 0 (strings).
    pub final_byte: u8,
    pub payload: Vec<u8>,
}

const PAYLOAD_CAP: usize = 4096;

impl Seq {
    fn new(kind: Kind, start: usize) -> Self {
        Self {
            kind,
            start,
            end: start,
            intro: 0,
            params: Vec::new(),
            trailing_empty: false,
            empty_param: false,
            colon: false,
            inter: Vec::new(),
            final_byte: 0,
            payload: Vec::new(),
        }
    }

    /// Parameter `i` as written (0 when missing or empty).
    pub fn raw(&self, i: usize) -> u32 {
        self.params.get(i).copied().unwrap_or(0)
    }

    /// Parameter `i`, or `default` when it is missing or 0.
    pub fn param(&self, i: usize, default: u32) -> u32 {
        match self.raw(i) {
            0 => default,
            v => v,
        }
    }

    /// DECRQCRA: `CSI Pi ; Pg ; Pt ; Pl ; Pb ; Pr * y`.
    pub fn is_decrqcra(&self) -> bool {
        self.kind == Kind::Csi && self.intro == 0 && self.inter == b"*" && self.final_byte == b'y'
    }

    /// XTCHECKSUM: `CSI Ps # y`.
    pub fn is_xtchecksum(&self) -> bool {
        self.kind == Kind::Csi && self.intro == 0 && self.inter == b"#" && self.final_byte == b'y'
    }

    /// RIS: `ESC c`.
    pub fn is_ris(&self) -> bool {
        self.kind == Kind::Esc && self.inter.is_empty() && self.final_byte == b'c'
    }

    /// DECSTR: `CSI ! p`.
    pub fn is_decstr(&self) -> bool {
        self.kind == Kind::Csi && self.intro == 0 && self.inter == b"!" && self.final_byte == b'p'
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    EscapeInter,
    CsiParam,
    CsiInter,
    CsiIgnore,
    Str,
    StrEscape,
}

/// A byte-at-a-time scanner; [`Scanner::feed`] returns each sequence as it completes.
pub struct Scanner {
    state: State,
    pos: usize,
    utf8_left: u8,
    cur: Option<Seq>,
    number: Option<u32>,
    seen_param: bool,
}

impl Default for Scanner {
    fn default() -> Self {
        Self::new()
    }
}

fn c0(b: u8, at: usize) -> Seq {
    let mut s = Seq::new(Kind::C0, at);
    s.final_byte = b;
    s.end = at + 1;
    s
}

impl Scanner {
    /// A scanner at the start of a stream, in ground state.
    pub fn new() -> Self {
        Self {
            state: State::Ground,
            pos: 0,
            utf8_left: 0,
            cur: None,
            number: None,
            seen_param: false,
        }
    }

    /// Bytes consumed so far.
    pub fn pos(&self) -> usize {
        self.pos
    }

    /// No sequence and no partial UTF-8 character is open: a legal checkpoint.
    pub fn is_ground(&self) -> bool {
        self.state == State::Ground && self.utf8_left == 0
    }

    /// Where the open sequence began, if one is open.
    pub fn open_start(&self) -> Option<usize> {
        if self.state == State::Ground {
            None
        } else {
            self.cur.as_ref().map(|s| s.start)
        }
    }

    /// Consumes one byte; returns the sequence it completed, if any.
    pub fn feed(&mut self, b: u8) -> Option<Seq> {
        let at = self.pos;
        self.pos += 1;
        self.step(b, at)
    }

    fn begin(&mut self, kind: Kind, at: usize) {
        self.cur = Some(Seq::new(kind, at));
        self.number = None;
        self.seen_param = false;
    }

    fn set_kind(&mut self, kind: Kind) {
        if let Some(s) = self.cur.as_mut() {
            s.kind = kind;
        }
    }

    fn push_inter(&mut self, b: u8) {
        if let Some(s) = self.cur.as_mut() {
            s.inter.push(b);
        }
    }

    fn push_param(&mut self) {
        let number = self.number.take();
        if let Some(s) = self.cur.as_mut() {
            s.empty_param |= number.is_none();
            s.params.push(number.unwrap_or(0));
        }
        self.seen_param = true;
    }

    fn cancel(&mut self) {
        self.state = State::Ground;
        self.cur = None;
    }

    fn restart(&mut self, at: usize) {
        self.begin(Kind::Esc, at);
        self.state = State::Escape;
    }

    fn finish(&mut self, final_byte: u8) -> Option<Seq> {
        self.state = State::Ground;
        let mut seq = self.cur.take()?;
        if self.seen_param {
            seq.trailing_empty = self.number.is_none();
            seq.empty_param |= seq.trailing_empty;
            seq.params.push(self.number.take().unwrap_or(0));
        }
        seq.final_byte = final_byte;
        seq.end = self.pos;
        Some(seq)
    }

    fn step(&mut self, b: u8, at: usize) -> Option<Seq> {
        match self.state {
            State::Ground => {
                if self.utf8_left > 0 {
                    if (0x80..=0xbf).contains(&b) {
                        self.utf8_left -= 1;
                        return None;
                    }
                    self.utf8_left = 0;
                }
                match b {
                    0x1b => {
                        self.restart(at);
                        None
                    }
                    0x00..=0x1f => Some(c0(b, at)),
                    0xc2..=0xdf => {
                        self.utf8_left = 1;
                        None
                    }
                    0xe0..=0xef => {
                        self.utf8_left = 2;
                        None
                    }
                    0xf0..=0xf4 => {
                        self.utf8_left = 3;
                        None
                    }
                    _ => None,
                }
            }
            State::Escape => match b {
                0x18 | 0x1a => {
                    self.cancel();
                    None
                }
                0x1b => {
                    self.restart(at);
                    None
                }
                b'[' => {
                    self.set_kind(Kind::Csi);
                    self.state = State::CsiParam;
                    None
                }
                b']' | b'P' | b'_' | b'^' | b'X' => {
                    self.set_kind(match b {
                        b']' => Kind::Osc,
                        b'P' => Kind::Dcs,
                        b'_' => Kind::Apc,
                        b'^' => Kind::Pm,
                        _ => Kind::Sos,
                    });
                    self.state = State::Str;
                    None
                }
                0x20..=0x2f => {
                    self.push_inter(b);
                    self.state = State::EscapeInter;
                    None
                }
                0x30..=0x7e => self.finish(b),
                _ => None,
            },
            State::EscapeInter => match b {
                0x18 | 0x1a => {
                    self.cancel();
                    None
                }
                0x1b => {
                    self.restart(at);
                    None
                }
                0x20..=0x2f => {
                    self.push_inter(b);
                    None
                }
                0x30..=0x7e => self.finish(b),
                _ => None,
            },
            State::CsiParam => match b {
                0x18 | 0x1a => {
                    self.cancel();
                    None
                }
                0x1b => {
                    self.restart(at);
                    None
                }
                0x00..=0x1f => Some(c0(b, at)),
                b'0'..=b'9' => {
                    let d = u32::from(b - b'0');
                    self.number = Some(
                        self.number
                            .unwrap_or(0)
                            .saturating_mul(10)
                            .saturating_add(d),
                    );
                    self.seen_param = true;
                    None
                }
                b';' | b':' => {
                    if b == b':' {
                        if let Some(s) = self.cur.as_mut() {
                            s.colon = true;
                        }
                    }
                    self.push_param();
                    None
                }
                0x3c..=0x3f => {
                    if self.seen_param {
                        self.state = State::CsiIgnore;
                    } else if let Some(s) = self.cur.as_mut() {
                        s.intro = b;
                    }
                    None
                }
                0x20..=0x2f => {
                    self.push_inter(b);
                    self.state = State::CsiInter;
                    None
                }
                0x40..=0x7e => self.finish(b),
                _ => None,
            },
            State::CsiInter => match b {
                0x18 | 0x1a => {
                    self.cancel();
                    None
                }
                0x1b => {
                    self.restart(at);
                    None
                }
                0x00..=0x1f => Some(c0(b, at)),
                0x20..=0x2f => {
                    self.push_inter(b);
                    None
                }
                0x30..=0x3f => {
                    self.state = State::CsiIgnore;
                    None
                }
                0x40..=0x7e => self.finish(b),
                _ => None,
            },
            State::CsiIgnore => match b {
                0x18 | 0x1a | 0x40..=0x7e => {
                    self.cancel();
                    None
                }
                0x1b => {
                    self.restart(at);
                    None
                }
                _ => None,
            },
            State::Str => match b {
                0x07 => self.finish(0),
                0x1b => {
                    self.state = State::StrEscape;
                    None
                }
                0x18 | 0x1a => {
                    self.cancel();
                    None
                }
                _ => {
                    if let Some(s) = self.cur.as_mut() {
                        if s.payload.len() < PAYLOAD_CAP {
                            s.payload.push(b);
                        }
                    }
                    None
                }
            },
            State::StrEscape => {
                if b == b'\\' {
                    self.finish(0)
                } else {
                    // The string was abandoned: the ESC starts a new sequence and `b` continues it.
                    self.restart(at - 1);
                    self.step(b, at)
                }
            }
        }
    }
}

/// A fully scanned stream.
pub struct Scan {
    /// Every sequence, in completion order.
    pub seqs: Vec<Seq>,
    /// Every offset `i` (0 included) at which the bytes before `i` leave the scanner in ground state.
    pub ground: Vec<usize>,
}

/// Scans `bytes` from ground state.
pub fn scan(bytes: &[u8]) -> Scan {
    let mut sc = Scanner::new();
    let mut seqs = Vec::new();
    let mut ground = vec![0];
    for &b in bytes {
        if let Some(s) = sc.feed(b) {
            seqs.push(s);
        }
        if sc.is_ground() {
            ground.push(sc.pos());
        }
    }
    Scan { seqs, ground }
}

/// The minimiser's units: whole sequences, whole UTF-8 characters and single bytes, covering `bytes`.
pub fn units(bytes: &[u8]) -> Vec<Range<usize>> {
    let mut seqs: Vec<Seq> = scan(bytes)
        .seqs
        .into_iter()
        .filter(|s| s.kind != Kind::C0)
        .collect();
    seqs.sort_by_key(|s| s.start);
    let mut out = Vec::new();
    let (mut i, mut next) = (0usize, 0usize);
    while i < bytes.len() {
        while next < seqs.len() && seqs[next].start < i {
            next += 1;
        }
        if next < seqs.len() && seqs[next].start == i {
            let end = seqs[next].end.max(i + 1);
            out.push(i..end);
            i = end;
            next += 1;
            continue;
        }
        let len = match bytes[i] {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        let end = (i + len).min(bytes.len());
        out.push(i..end);
        i = end;
    }
    out
}
