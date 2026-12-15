//! Known defects injected into an oracle subject, to prove the harness can see them.
//!
//! Stream mutants rewrite the bytes before the oracle reads them (as a buggy parser would
//! misread them); dump mutants alter the finished dump (as a buggy adapter or reader would).

use crate::dump::{attr, Colour, StateDump};
use crate::oracle::OracleSubject;
use crate::scanner::{scan, Kind};
use crate::subject::{default_dump, Journal, Op, Subject};
use crate::types::{AnswerPolicy, Level, NormEvent, Size, SubjectConfig};

/// One seeded defect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mutant {
    None,
    /// Drops every 997th byte.
    StreamDropEvery997th,
    /// DECSTBM (`CSI r`) is ignored.
    StreamIgnoreDecstbm,
    /// SU and SD are swapped.
    StreamSwapSuSd,
    /// CUF moves one column too few.
    StreamCufOffByOne,
    /// CUB moves one column too many: the cursor in pending wrap is treated as past the edge.
    StreamSkipPendingWrapClear,
    /// The last byte of an OSC payload is lost.
    StreamDropOscLastByte,
    /// DECRQM answers set as reset (and the reverse): the reply is rewritten.
    StreamDecrqmWrongState,
    /// HTS sets the stop one column to the right.
    StreamShiftTabStop,
    /// Wide characters in U+4E00..U+9FFF are replaced by `?`, so no spacer cell is made.
    StreamLoseWideSpacer,
    /// The first two replies of every feed swap places.
    StreamReorderReplies,
    /// One colour component of every explicit colour is flipped.
    DumpFlipColour,
    /// Bold and faint are swapped.
    DumpSwapBoldFaint,
    /// Hyperlinks lose their URI.
    DumpDropHyperlink,
    /// Row wrap flags are cleared.
    DumpClearRowWrap,
    /// The first history line is truncated by one character.
    DumpTruncateHistory,
    /// The title is dropped.
    DumpDropTitle,
    /// The saved cursor of the active screen is shifted one column.
    DumpShiftActiveSavedCursor,
    /// The charset probe string is altered.
    DumpChangeCharset,
    /// One cell of the inactive screen is changed.
    DumpChangeInactiveCell,
    /// The saved cursor of the inactive screen is shifted one row.
    DumpShiftInactiveSavedCursor,
}

/// The ten stream mutants.
pub const STREAM_MUTANTS: &[Mutant] = &[
    Mutant::StreamDropEvery997th,
    Mutant::StreamIgnoreDecstbm,
    Mutant::StreamSwapSuSd,
    Mutant::StreamCufOffByOne,
    Mutant::StreamSkipPendingWrapClear,
    Mutant::StreamDropOscLastByte,
    Mutant::StreamDecrqmWrongState,
    Mutant::StreamShiftTabStop,
    Mutant::StreamLoseWideSpacer,
    Mutant::StreamReorderReplies,
];

/// The ten dump mutants.
pub const DUMP_MUTANTS: &[Mutant] = &[
    Mutant::DumpFlipColour,
    Mutant::DumpSwapBoldFaint,
    Mutant::DumpDropHyperlink,
    Mutant::DumpClearRowWrap,
    Mutant::DumpTruncateHistory,
    Mutant::DumpDropTitle,
    Mutant::DumpShiftActiveSavedCursor,
    Mutant::DumpChangeCharset,
    Mutant::DumpChangeInactiveCell,
    Mutant::DumpShiftInactiveSavedCursor,
];

/// An oracle with one [`Mutant`] applied.
pub struct MutantSubject {
    inner: OracleSubject,
    mutant: Mutant,
    initial: Size,
    size: Size,
    cfg: SubjectConfig,
    journal: Journal,
    /// Bytes fed so far, for the every-997th rule.
    seen: usize,
}

impl MutantSubject {
    /// A mutated subject; [`Mutant::None`] behaves as the plain oracle.
    pub fn new(size: Size, cfg: &SubjectConfig, mutant: Mutant) -> Self {
        Self {
            inner: <OracleSubject as crate::subject::SubjectNew>::new(size, cfg),
            mutant,
            initial: size,
            size,
            cfg: cfg.clone(),
            journal: Journal::recording(),
            seen: 0,
        }
    }

    fn rewrite(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len());
        match self.mutant {
            Mutant::StreamDropEvery997th => {
                for &b in bytes {
                    self.seen += 1;
                    if !self.seen.is_multiple_of(997) {
                        out.push(b);
                    }
                }
                return out;
            }
            Mutant::StreamLoseWideSpacer => {
                // Replace each three-byte character in U+4E00..U+9FFF (E4..E9 lead) by '?'.
                let mut i = 0;
                while i < bytes.len() {
                    if (0xe4..=0xe9).contains(&bytes[i]) && i + 2 < bytes.len() {
                        out.push(b'?');
                        i += 3;
                    } else {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
                return out;
            }
            _ => {}
        }
        let scanned = scan(bytes);
        let mut at = 0;
        for s in scanned.seqs.iter().filter(|s| s.kind != Kind::C0) {
            out.extend_from_slice(&bytes[at..s.start]);
            at = s.end;
            let raw = &bytes[s.start..s.end];
            match (
                self.mutant,
                s.kind,
                s.final_byte,
                s.intro,
                s.inter.as_slice(),
            ) {
                (Mutant::StreamIgnoreDecstbm, Kind::Csi, b'r', 0, []) => {}
                (Mutant::StreamSwapSuSd, Kind::Csi, b'S', 0, []) => {
                    out.extend_from_slice(&swap_final(raw, b'T'))
                }
                (Mutant::StreamSwapSuSd, Kind::Csi, b'T', 0, []) if s.params.len() <= 1 => {
                    out.extend_from_slice(&swap_final(raw, b'S'));
                }
                (Mutant::StreamCufOffByOne, Kind::Csi, b'C', 0, []) => {
                    let n = s.param(0, 1).saturating_sub(1);
                    if n > 0 {
                        out.extend_from_slice(format!("\x1b[{n}C").as_bytes());
                    }
                }
                (Mutant::StreamDropOscLastByte, Kind::Osc, _, _, _) => {
                    let mut cut = raw.to_vec();
                    let term = if cut.ends_with(b"\x1b\\") { 2 } else { 1 };
                    if cut.len() > term + 3 {
                        cut.remove(cut.len() - term - 1);
                    }
                    out.extend_from_slice(&cut);
                }
                (Mutant::StreamSkipPendingWrapClear, Kind::Csi, b'D', 0, []) => {
                    out.extend_from_slice(format!("\x1b[{}D", s.param(0, 1) + 1).as_bytes());
                }
                (Mutant::StreamShiftTabStop, Kind::Esc, b'H', 0, []) => {
                    out.extend_from_slice(b"\x1b[C\x1bH\x1b[D");
                }
                _ => out.extend_from_slice(raw),
            }
        }
        out.extend_from_slice(&bytes[at..]);
        out
    }
}

fn swap_final(raw: &[u8], new: u8) -> Vec<u8> {
    let mut v = raw.to_vec();
    if let Some(last) = v.last_mut() {
        *last = new;
    }
    v
}

impl Subject for MutantSubject {
    fn feed(&mut self, bytes: &[u8]) {
        self.journal.record(Op::Feed(bytes.to_vec()));
        let rewritten = self.rewrite(bytes);
        self.inner.feed(&rewritten);
    }

    fn resize(&mut self, size: Size) -> Result<(), ()> {
        self.journal.record(Op::Resize(size));
        let r = self.inner.resize(size);
        if r.is_ok() {
            self.size = size;
        }
        r
    }

    fn answer_reads(&mut self, policy: AnswerPolicy) {
        self.journal.record(Op::Answer(policy.clone()));
        self.inner.answer_reads(policy);
    }

    fn replies(&mut self) -> Vec<Vec<u8>> {
        let mut replies = self.inner.replies();
        match self.mutant {
            Mutant::StreamReorderReplies if replies.len() >= 2 => replies.swap(0, 1),
            Mutant::StreamDecrqmWrongState => {
                for r in &mut replies {
                    let n = r.len();
                    if r.ends_with(b";1$y") {
                        r[n - 3] = b'2';
                    } else if r.ends_with(b";2$y") {
                        r[n - 3] = b'1';
                    }
                }
            }
            _ => {}
        }
        replies
    }

    fn events(&mut self) -> Vec<NormEvent> {
        self.inner.events()
    }

    fn size(&self) -> Size {
        self.size
    }

    fn read_state(&mut self, level: Level) -> StateDump {
        let mut d = self.inner.read_state(level);
        match self.mutant {
            Mutant::DumpFlipColour => {
                for row in &mut d.screen {
                    for c in &mut row.cells {
                        if let Colour::Rgb(r, g, b) = c.fg {
                            c.fg = Colour::Rgb(r ^ 1, g, b);
                        }
                    }
                }
            }
            Mutant::DumpSwapBoldFaint => {
                for row in &mut d.screen {
                    for c in &mut row.cells {
                        let (bold, dim) = (c.attrs & attr::BOLD != 0, c.attrs & attr::DIM != 0);
                        c.attrs &= !(attr::BOLD | attr::DIM);
                        if bold {
                            c.attrs |= attr::DIM;
                        }
                        if dim {
                            c.attrs |= attr::BOLD;
                        }
                    }
                }
            }
            Mutant::DumpDropHyperlink => {
                for row in &mut d.screen {
                    for c in &mut row.cells {
                        c.link = None;
                    }
                }
            }
            Mutant::DumpClearRowWrap => {
                for row in &mut d.screen {
                    row.wrapped = false;
                }
            }
            Mutant::DumpTruncateHistory => {
                if let Some(line) = d.history.first_mut() {
                    line.pop();
                }
            }
            Mutant::DumpDropTitle => d.title.clear(),
            _ => {}
        }
        d
    }

    fn fresh(&self) -> Self {
        Self::new(self.initial, &self.cfg, self.mutant)
    }

    fn journal(&self) -> &Journal {
        &self.journal
    }

    fn dump(&mut self, level: Level) -> StateDump {
        let mut d = default_dump(self, level);
        if let Some(p) = d.probes.as_mut() {
            match self.mutant {
                Mutant::DumpShiftActiveSavedCursor => {
                    if let Some((_, c)) = p.active.saved_cursor.as_mut() {
                        *c += 1;
                    }
                }
                Mutant::DumpChangeCharset => p.active.charsets.push('!'),
                Mutant::DumpChangeInactiveCell => {
                    if let Some(row) = p.inactive.cells.first_mut() {
                        row.text.push('~');
                    }
                }
                Mutant::DumpShiftInactiveSavedCursor => {
                    if let Some((r, _)) = p.inactive.saved_cursor.as_mut() {
                        *r += 1;
                    }
                }
                _ => {}
            }
        }
        d
    }
}

impl Mutant {
    /// The mutant whose variant name is `name` (as `{:?}` prints it).
    pub fn parse(name: &str) -> Option<Mutant> {
        STREAM_MUTANTS
            .iter()
            .chain(DUMP_MUTANTS)
            .copied()
            .find(|m| format!("{m:?}") == name)
    }
}
