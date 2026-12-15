//! A reference printer for the cluster model, and the scalar alphabet the tests and the
//! libghostty differential draw from. Uses only `tililix_engine::unicode` and `std`, so the
//! conformance harness can include it with `#[path]`.
#![allow(dead_code)]

/// One scalar per grapheme-break and width class that matters, plus the controls of the
/// deviations (zero-width space, soft hyphen) and the Latin-1 pictographic `©`.
pub const ALPHABET: &[u32] = &[
    0x61, 0x62, 0xE9, 0xA9, 0x20, // ASCII, Latin-1, Latin-1 pictographic, space
    0x301, 0x302, 0x200D, 0x200C, 0x200B, 0xAD, // marks, ZWJ, ZWNJ, ZWSP, soft hyphen
    0xFE0F, 0xFE0E, 0x20E3, 0x23, // selectors, keycap, number sign
    0x2764, 0x231A, 0x261D, 0x1F600, 0x1F469, 0x1F466, 0x1F44D, 0x1F3FB, // emoji
    0x1F1E6, 0x1F1E7, // regional indicators
    0x600, 0x903, // Prepend, SpacingMark
    0x1100, 0x1161, 0x11A8, 0xAC00, 0xAC01, // Hangul L V T LV LVT
    0x915, 0x94D, 0x924, 0x1CF5, // Indic consonant, virama, consonant, linker-other
    0x4E00, 0x3000, 0x1F3F4, 0x2620, // wide scalars
];
use tililix_engine::unicode::{
    legacy_attaches, print_width, ClusterLimits, ClusterScan, ScanStep, WidthEffect, WidthMode,
};

/// One stored cell cluster: its scalars, its width, and the byte span of the text it came
/// from (first stored scalar to last; a dropped scalar between two stored ones is inside).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Stored {
    pub scalars: Vec<u32>,
    pub width: u8,
    pub span: (usize, usize),
}

/// The printer of a one-row, never-wrapping terminal, reduced to what decides cluster
/// cells. Like Ghostty's printer it keeps no scan between prints: it replays the previous
/// cell from scratch (`start`, `absorb`, `push`) for every scalar above U+00FF.
pub struct Printer {
    cells: Vec<Stored>,
    offset: usize,
    mode: WidthMode,
    limits: ClusterLimits,
}

impl Printer {
    pub fn new(mode: WidthMode, limits: ClusterLimits) -> Printer {
        Printer {
            cells: Vec::new(),
            offset: 0,
            mode,
            limits,
        }
    }

    /// Prints `text` after what was printed before; spans count from the first feed.
    pub fn feed(&mut self, text: &str) {
        for ch in text.chars() {
            let span = (self.offset, self.offset + ch.len_utf8());
            self.offset = span.1;
            let cp = u32::from(ch);
            match self.mode {
                WidthMode::Grapheme => self.grapheme(cp, span),
                WidthMode::Legacy => self.legacy(cp, span),
            }
        }
    }

    pub fn cells(&self) -> &[Stored] {
        &self.cells
    }

    fn grapheme(&mut self, cp: u32, span: (usize, usize)) {
        if cp > 0xFF {
            if let Some(prev) = self.cells.last_mut() {
                let mut scan = ClusterScan::start(prev.scalars[0], self.limits);
                for &stored in &prev.scalars[1..] {
                    scan.absorb(stored);
                }
                match scan.push(cp) {
                    ScanStep::Join(effect) => {
                        prev.scalars.push(cp);
                        prev.span.1 = span.1;
                        match effect {
                            WidthEffect::Wide => prev.width = 2,
                            WidthEffect::Narrow => prev.width = 1,
                            WidthEffect::Ignore | WidthEffect::NoChange => {}
                        }
                        return;
                    }
                    ScanStep::Ignore | ScanStep::Full => return,
                    ScanStep::Break => {}
                }
            }
        }
        let width = print_width(cp);
        if width == 0 {
            return; // mode 2027 drops a zero-width scalar that would start a cell
        }
        self.cells.push(Stored {
            scalars: vec![cp],
            width,
            span,
        });
    }

    fn legacy(&mut self, cp: u32, span: (usize, usize)) {
        let width = print_width(cp);
        if width >= 1 {
            self.cells.push(Stored {
                scalars: vec![cp],
                width,
                span,
            });
            return;
        }
        let Some(prev) = self.cells.last_mut() else {
            return;
        };
        if !legacy_attaches(prev.scalars[0], cp) {
            return;
        }
        let bytes = |s: u32| char::from_u32(s).map_or(4, char::len_utf8);
        let used: usize = prev.scalars.iter().map(|&s| bytes(s)).sum();
        if prev.scalars.len() + 1 > self.limits.max_scalars
            || used + bytes(cp) > self.limits.max_bytes
        {
            return;
        }
        prev.scalars.push(cp);
        prev.span.1 = span.1;
    }
}

/// What the printer stores for `text`.
pub fn print(text: &str, mode: WidthMode, limits: ClusterLimits) -> Vec<Stored> {
    let mut printer = Printer::new(mode, limits);
    printer.feed(text);
    printer.cells
}
