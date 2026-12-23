//! The text layer: width and cluster boundaries of whole strings, by the printer's rules.
//! Storage calls it to segment frozen text exactly as the printer segmented it.

use core::fmt;
use core::iter::FusedIterator;

use super::cluster::{ClusterLimits, ScanCore, ScanStep};
use super::props::{print_width, props, Gb, Props};

/// Length of the leading run of printable ASCII (`0x20..=0x7E`) in `bytes`.
///
/// Eight bytes per step in plain `u64` arithmetic, so the hot text paths (parser, printer, grid writer)
/// share one scan that costs about one instruction per byte.
#[must_use]
pub fn printable_ascii_prefix(bytes: &[u8]) -> usize {
    const HIGH: u64 = 0x8080_8080_8080_8080;
    const LOW: u64 = 0x0101_0101_0101_0101;
    let mut done = 0usize;
    let mut words = bytes.chunks_exact(8);
    for chunk in &mut words {
        let mut word = [0u8; 8];
        word.copy_from_slice(chunk);
        let w = u64::from_le_bytes(word);
        // With every byte below 0x80 the adds below cannot carry into the next byte: `+ 0x60` sets bit 7
        // exactly from 0x20 up, `+ 0x01` sets it exactly for 0x7F.
        let printable = w & HIGH == 0
            && w.wrapping_add(LOW * 0x60) & HIGH == HIGH
            && w.wrapping_add(LOW) & HIGH == 0;
        if !printable {
            break;
        }
        done = done.saturating_add(8);
    }
    let tail = bytes.get(done..).unwrap_or_default();
    done.saturating_add(
        tail.iter()
            .take_while(|&&b| (0x20..=0x7E).contains(&b))
            .count(),
    )
}

/// Mode 2027 (grapheme clustering) at the time the text was written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WidthMode {
    /// Mode 2027 on: clusters follow the break step.
    Grapheme,
    /// Mode 2027 off: each width-1 or width-2 scalar starts a cell, zero-width ones attach.
    Legacy,
}

/// Whether a zero-width scalar `cp` attaches to a previous cluster that starts with
/// `prev_first`, in Legacy mode. A scalar with width 1 or 2 never attaches (it starts a
/// cell). `U+FE0E` and `U+FE0F` attach only after an Extended_Pictographic (the class, not
/// "has a variation sequence"). The caller drops the scalar when there is no previous cluster.
pub fn legacy_attaches(prev_first: u32, cp: u32) -> bool {
    print_width(cp) == 0
        && (!matches!(cp, 0xFE0E | 0xFE0F) || props(prev_first).gb() == Gb::ExtendedPictographic)
}

/// Width in cells of one stored cluster. Legacy: the first scalar's printer width.
/// Grapheme: the final width of scanning the string; a string that is not one cluster is
/// measured as its first cluster (a scalar with width 0 that breaks is dropped, as in
/// [`clusters`]; one with width 1 or more ends the measure). An empty string is 0.
pub fn str_width(cluster: &str, mode: WidthMode) -> u8 {
    let mut scalars = cluster.chars().map(u32::from);
    let Some(first) = scalars.next() else {
        return 0;
    };
    if mode == WidthMode::Legacy {
        return print_width(first);
    }
    let Some(second) = scalars.next() else {
        return print_width(first);
    };
    let mut scan = ScanCore::start(first, props(first));
    for cp in core::iter::once(second).chain(scalars) {
        if cp <= 0xFF {
            break;
        }
        let next = props(cp);
        if scan.push_with(cp, next, ClusterLimits::UNBOUNDED) == ScanStep::Break
            && next.cell_width() != 0
        {
            break;
        }
    }
    scan.width()
}

/// Whether `c` is one cell by itself and nothing can join it to a neighbour, in either mode: printable
/// ASCII, `U+00A0..=U+00FF`, or a scalar past that whose width is 1 and whose break class is `Other`
/// (controls included: they break on both sides). Marks, joiners, jamo, regional indicators, prepend
/// scalars, emoji and wide scalars are never lone.
pub fn is_lone_narrow(c: char) -> bool {
    if c <= '\u{FF}' {
        return matches!(c, ' '..='~' | '\u{A0}'..='\u{FF}');
    }
    let p = props(u32::from(c));
    p.cell_width() == 1 && p.gb() == Gb::Other
}

/// Whether every scalar is a lone narrow one ([`is_lone_narrow`]): one cell each, so a line's rows
/// at any width follow from its cell count. Wide, combining and emoji text is never lone.
pub fn is_simple_width(text: &str) -> bool {
    text.chars().all(is_lone_narrow)
}

/// A scalar read ahead that starts the next cluster: its span, value and properties.
#[derive(Clone, Copy, Debug)]
struct Start {
    start: usize,
    end: usize,
    cp: u32,
    props: Props,
}

/// How the next cluster begins.
enum Begin<'a> {
    /// A scalar up to U+00FF that nothing can join: the whole cluster.
    Lone(&'a str),
    /// A cluster that may grow past its first scalar.
    Open(Start),
}

/// The clusters the printer would have stored from a text; see [`clusters`].
#[derive(Clone, Debug)]
pub struct Clusters<'a> {
    text: &'a str,
    pos: usize,
    mode: WidthMode,
    limits: ClusterLimits,
    /// A scalar already read that starts the next cluster.
    carry: Option<Start>,
}

/// The clusters the printer stored when it printed `text` from column 0 in `mode`, as
/// `(slice, width)` with width 1 or 2, in order. Each slice runs from a cluster's first
/// stored scalar to its last. A scalar dropped between clusters or at the end (a zero-width
/// scalar that would start a cluster, a scalar past `limits`) leaves a gap; one dropped
/// between two stored scalars of a cluster stays inside the slice, so for text that came
/// from storage (stored clusters only) the slices are exact. O(n), no allocation.
pub fn clusters(text: &str, mode: WidthMode, limits: ClusterLimits) -> Clusters<'_> {
    Clusters {
        text,
        pos: 0,
        mode,
        limits,
        carry: None,
    }
}

impl<'a> Clusters<'a> {
    #[inline]
    fn slice(&self, start: usize, end: usize) -> &'a str {
        self.text.get(start..end).unwrap_or("")
    }

    /// The scalar at `pos` and its UTF-8 length; `None` at the end of the text.
    #[inline(always)]
    fn decode(&self) -> Option<(u32, usize)> {
        let bytes = self.text.as_bytes();
        let window = bytes.get(self.pos..self.pos.saturating_add(4));
        let &[lead, b1, b2, b3] = window.unwrap_or_default() else {
            return self.decode_tail();
        };
        let (b1, b2, b3) = (
            u32::from(b1 & 0x3F),
            u32::from(b2 & 0x3F),
            u32::from(b3 & 0x3F),
        );
        let lead = u32::from(lead);
        Some(if lead < 0x80 {
            (lead, 1)
        } else if lead < 0xE0 {
            (((lead & 0x1F) << 6) | b1, 2)
        } else if lead < 0xF0 {
            (((lead & 0x0F) << 12) | (b1 << 6) | b2, 3)
        } else {
            (((lead & 0x07) << 18) | (b1 << 12) | (b2 << 6) | b3, 4)
        })
    }

    /// [`decode`](Self::decode) within the last three bytes of the text.
    #[cold]
    fn decode_tail(&self) -> Option<(u32, usize)> {
        let ch = self.text.get(self.pos..)?.chars().next()?;
        Some((u32::from(ch), ch.len_utf8()))
    }

    /// Finds the first scalar of the next cluster: the carried one, else the next one that
    /// takes a cell (a zero-width scalar between clusters is dropped). A scalar up to U+00FF
    /// followed by one that is too (UTF-8 lead bytes below 0xC4) is a cluster by itself.
    #[inline(always)]
    fn begin(&mut self) -> Option<Begin<'a>> {
        if let Some(carried) = self.carry.take() {
            return Some(Begin::Open(carried));
        }
        loop {
            let (cp, len) = self.decode()?;
            let start = self.pos;
            let end = start.saturating_add(len);
            self.pos = end;
            if cp <= 0xFF {
                let may_join = self.text.as_bytes().get(end).is_some_and(|&b| b >= 0xC4);
                if !may_join {
                    return Some(Begin::Lone(self.slice(start, end)));
                }
                return Some(Begin::Open(Start {
                    start,
                    end,
                    cp,
                    props: props(cp),
                }));
            }
            let props = props(cp);
            if props.cell_width() != 0 {
                return Some(Begin::Open(Start {
                    start,
                    end,
                    cp,
                    props,
                }));
            }
        }
    }

    #[inline(always)]
    fn next_grapheme(&mut self) -> Option<(&'a str, u8)> {
        let first = match self.begin()? {
            Begin::Lone(slice) => return Some((slice, 1)),
            Begin::Open(first) => first,
        };
        let limits = self.limits;
        let mut scan = ScanCore::start(first.cp, first.props);
        let mut end = first.end;
        while let Some((cp, len)) = self.decode() {
            if cp <= 0xFF {
                break;
            }
            let start = self.pos;
            self.pos = start.saturating_add(len);
            let next = props(cp);
            match scan.push_with(cp, next, limits) {
                ScanStep::Join(_) => end = self.pos,
                ScanStep::Ignore | ScanStep::Full => {}
                ScanStep::Break if next.cell_width() == 0 => {}
                ScanStep::Break => {
                    self.carry = Some(Start {
                        start,
                        end: self.pos,
                        cp,
                        props: next,
                    });
                    break;
                }
            }
        }
        Some((self.slice(first.start, end), scan.width()))
    }

    #[inline(always)]
    fn next_legacy(&mut self) -> Option<(&'a str, u8)> {
        let first = match self.begin()? {
            Begin::Lone(slice) => return Some((slice, 1)),
            Begin::Open(first) => first,
        };
        let limits = self.limits;
        let mut scan = ScanCore::start(first.cp, first.props);
        let mut end = first.end;
        while let Some((cp, len)) = self.decode() {
            if cp <= 0xFF {
                break;
            }
            let start = self.pos;
            self.pos = start.saturating_add(len);
            let next = props(cp);
            if next.cell_width() != 0 {
                self.carry = Some(Start {
                    start,
                    end: self.pos,
                    cp,
                    props: next,
                });
                break;
            }
            if (!matches!(cp, 0xFE0E | 0xFE0F) || first.props.gb() == Gb::ExtendedPictographic)
                && scan.fits(cp, limits)
            {
                scan.absorb(cp);
                end = self.pos;
            }
        }
        Some((self.slice(first.start, end), scan.width()))
    }
}

impl<'a> Clusters<'a> {
    /// Everything but a printable ASCII scalar followed by one that cannot join it.
    #[inline(never)]
    fn next_cluster(&mut self) -> Option<(&'a str, u8)> {
        match self.mode {
            WidthMode::Grapheme => self.next_grapheme(),
            WidthMode::Legacy => self.next_legacy(),
        }
    }
}

impl<'a> Iterator for Clusters<'a> {
    type Item = (&'a str, u8);

    #[inline]
    fn next(&mut self) -> Option<(&'a str, u8)> {
        // An ASCII scalar before another scalar below U+0100 (lead byte under 0xC4) is a
        // cluster of one cell in either mode.
        let bytes = self.text.as_bytes();
        let start = self.pos;
        let end = start.saturating_add(1);
        if self.carry.is_none()
            && bytes.get(start).is_some_and(|&b| b < 0x80)
            && bytes.get(end).is_none_or(|&b| b < 0xC4)
        {
            self.pos = end;
            return Some((self.slice(start, end), 1));
        }
        self.next_cluster()
    }
}

impl FusedIterator for Clusters<'_> {}

/// A run of bytes known to be printable ASCII (`0x20..=0x7E`): the scanner and [`Printable::prefix_of`]
/// are the only ways to make one, so a writer that takes it never rescans.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Printable<'a>(&'a [u8]);

impl fmt::Debug for Printable<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Printable({:?})", String::from_utf8_lossy(self.0))
    }
}

impl<'a> Printable<'a> {
    /// No bytes.
    pub const EMPTY: Printable<'static> = Printable(&[]);

    /// The leading printable-ASCII run of `bytes` (possibly empty); never refuses.
    #[must_use]
    #[inline]
    pub fn prefix_of(bytes: &'a [u8]) -> Printable<'a> {
        // Long runs by 16-lane blocks, short ones by the word loop (measured cheaper below 16 bytes).
        let len = if bytes.len() >= 16 {
            printable_len_blocks(bytes)
        } else {
            printable_ascii_prefix(bytes)
        };
        Printable(bytes.get(..len).unwrap_or_default())
    }

    /// The bytes, all in `0x20..=0x7E`.
    #[must_use]
    pub const fn as_bytes(self) -> &'a [u8] {
        self.0
    }

    /// Number of bytes.
    #[must_use]
    pub const fn len(self) -> usize {
        self.0.len()
    }

    /// Whether there are no bytes.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    /// The first `n` bytes and the rest; `n` past the end gives everything and an empty rest.
    #[must_use]
    pub fn split_at(self, n: usize) -> (Printable<'a>, Printable<'a>) {
        let (head, tail) = self.0.split_at_checked(n).unwrap_or((self.0, &[]));
        (Printable(head), Printable(tail))
    }
}

/// The first scalar of valid UTF-8 `bytes` and its length, when it is one column wide and can neither join the
/// scalar before it nor be joined by another of this set: printable ASCII, U+00A0 to U+02FF (Latin),
/// U+0380 to U+047F (Greek, Cyrillic), the general punctuation U+2010 to U+2027, arrows, box drawing, blocks
/// and geometric shapes up to U+25FC.
// Inlined: the whole per-scalar cost of the narrow row writer.
#[inline(always)]
#[must_use]
pub fn narrow_lone(bytes: &[u8]) -> Option<(char, usize)> {
    match *bytes {
        [b @ 0x20..=0x7E, ..] => Some((char::from(b), 1)),
        [0xC2, b @ 0xA0..=0xBF, ..] => Some((char::from(b), 2)),
        // One range less the leads of U+0300 to U+037F (combining marks): two ranges cost box drawing a compare.
        [lead @ 0xC3..=0xD1, b @ 0x80..=0xBF, ..] if !matches!(lead, 0xCC | 0xCD) => {
            let cp = (u32::from(lead & 0x1F) << 6) | u32::from(b & 0x3F);
            char::from_u32(cp).map(|c| (c, 2))
        }
        [0xE2, m @ 0x80..=0xBF, l @ 0x80..=0xBF, ..] => {
            let cp = 0x2000 | (u32::from(m & 0x3F) << 6) | u32::from(l & 0x3F);
            matches!(cp, 0x2500..=0x25FC | 0x2010..=0x2027 | 0x2190..=0x21FF)
                .then(|| char::from_u32(cp).map(|c| (c, 3)))
                .flatten()
        }
        _ => None,
    }
}

/// The seven lowest lanes of a word.
const SEVEN: u64 = 0x00FF_FFFF_FFFF_FFFF;

/// Whether the first seven bytes of `bytes` are all printable ASCII; false when fewer remain.
// Inlined: one load and a few ALU ops where a span of printable ASCII may start inside a mixed run.
#[inline(always)]
#[must_use]
pub fn starts_with_seven_printable(bytes: &[u8]) -> bool {
    let w = match bytes.first_chunk::<8>() {
        Some(b) => u64::from_le_bytes(*b),
        None => {
            // Short tail of the text: fewer than seven bytes cannot pass, whatever the padding.
            let mut b = [0u8; 8];
            for (d, s) in b.iter_mut().zip(bytes) {
                *d = *s;
            }
            u64::from_le_bytes(b)
        }
    };
    not_printable(w) & SEVEN == 0 && bytes.len() >= 7
}

/// Lane masks over eight bytes, little-endian. No lane of `m` exceeds 0x7F, so neither add below carries.
const HIGH: u64 = 0x8080_8080_8080_8080;
const LOW7: u64 = 0x7F7F_7F7F_7F7F_7F7F;
const ONES: u64 = 0x0101_0101_0101_0101;
const FROM_20: u64 = 0x6060_6060_6060_6060;

/// The first eight bytes of `bytes` as a word; zero when there are fewer.
// Inlined: a single unaligned load that folds into the scanning loop of every caller.
#[inline(always)]
fn word(bytes: &[u8]) -> u64 {
    bytes
        .first_chunk::<8>()
        .map_or(0, |b| u64::from_le_bytes(*b))
}

/// Bit 7 of each lane that is not printable ASCII: below 0x20, DEL, or at least 0x80.
// Inlined: four word-wide ALU ops; a call would cost more than its body.
#[inline(always)]
fn not_printable(w: u64) -> u64 {
    let m = w & LOW7;
    (!m.wrapping_add(FROM_20) | m.wrapping_add(ONES) | w) & HIGH
}

/// Index of the lowest flagged lane of a nonzero mask.
// Inlined: one trailing-zeros and a shift on the scan's hot exit.
#[inline(always)]
fn lane(mask: u64) -> usize {
    mask.trailing_zeros().wrapping_shr(3) as usize
}

/// Index of the first non-printable byte of a 16-byte block, `None` when all are printable.
// Inlined: its all-printable fold must vectorise inside the block loop of its callers.
#[inline(always)]
fn first_unprintable16(block: &[u8]) -> Option<usize> {
    // The vectorised all-printable test first; exact positions only on a failure.
    if block
        .iter()
        .fold(true, |ok, &b| ok & (b.wrapping_sub(0x20) < 0x5F))
    {
        return None;
    }
    let lo = not_printable(word(block));
    if lo != 0 {
        return Some(lane(lo));
    }
    let hi = not_printable(word(block.get(8..).unwrap_or_default()));
    (hi != 0).then(|| 8usize.saturating_add(lane(hi)))
}

/// Length of the leading run of bytes in `0x20..=0x7E`: a scalar loop up to 7 bytes, two overlapping words up
/// to 15, then 16-lane blocks and one overlapping tail block.
fn printable_len(run: &[u8]) -> usize {
    let n = run.len();
    if n < 8 {
        return run
            .iter()
            .take_while(|&&b| b.wrapping_sub(0x20) < 0x5F)
            .count();
    }
    if n < 16 {
        let first = not_printable(word(run));
        if first != 0 {
            return lane(first);
        }
        let start = n.saturating_sub(8);
        let second = not_printable(word(run.get(start..).unwrap_or_default()));
        return if second == 0 {
            n
        } else {
            start.saturating_add(lane(second))
        };
    }
    printable_len_blocks(run)
}

/// [`printable_len`] for a run of 16 bytes or more: 16-lane blocks and one overlapping tail block.
// Inlined: the one long-run path of `printable_len`, so its block loop shares the caller's registers.
#[inline(always)]
fn printable_len_blocks(run: &[u8]) -> usize {
    let n = run.len();
    let mut done = 0usize;
    for block in run.chunks_exact(16) {
        if let Some(at) = first_unprintable16(block) {
            return done.saturating_add(at);
        }
        done = done.saturating_add(16);
    }
    if done < n {
        // The tail block overlaps bytes already known printable, so its first failure is the run's.
        let start = n.saturating_sub(16);
        if let Some(at) = first_unprintable16(run.get(start..).unwrap_or_default()) {
            return start.saturating_add(at);
        }
    }
    n
}

const C2S: u64 = 0xC2C2_C2C2_C2C2_C2C2;

/// One word of a run known to hold a byte `>= 0x80` somewhere before it or in it: the lane of its first
/// control or DEL, and whether a `0xC2` lies before that lane (anywhere in the word without a control).
// Inlined: runs once per word of a non-ASCII-bearing run, and a call would cost more than its body.
#[inline(always)]
fn word_scan(w: u64) -> (Option<usize>, bool) {
    let m = w & LOW7;
    // Controls only: below 0x20 or DEL, in lanes whose own bit 7 is clear.
    let ctl = (!m.wrapping_add(FROM_20) | m.wrapping_add(ONES)) & !w & HIGH;
    let x = w ^ C2S;
    // Exact for the lowest zero lane: any borrow only reaches lanes above it.
    let c2 = x.wrapping_sub(ONES) & !x & HIGH;
    if ctl == 0 {
        return (None, c2 != 0);
    }
    let at = lane(ctl);
    (Some(at), c2 != 0 && lane(c2) < at)
}

/// With a byte `>= 0x80` at `from`: the first control or DEL after it (or the run end), and whether a
/// `0xC2` (the lead of every C1 scalar) comes before that control.
fn rest_end(run: &[u8], from: usize) -> (usize, bool) {
    let rest = run.get(from..).unwrap_or_default();
    let mut c2 = false;
    let mut done = 0usize;
    if rest.len() >= 32 {
        let mut blocks = rest.chunks_exact(16);
        for block in &mut blocks {
            let (ctl, has) = block.iter().fold((false, false), |(c, x), &b| {
                (c | (b < 0x20) | (b == 0x7F), x | (b == 0xC2))
            });
            if ctl {
                break;
            }
            c2 |= has;
            done = done.saturating_add(16);
        }
    }
    // Words from `done`; a final word overlaps bytes already known free of controls, whose C2 bytes are
    // already in `c2`.
    while done < rest.len() {
        let left = rest.len().saturating_sub(done);
        if left < 8 && rest.len() < 8 {
            for (i, &b) in rest.iter().enumerate().skip(done) {
                if b < 0x20 || b == 0x7F {
                    return (from.saturating_add(i), c2);
                }
                c2 |= b == 0xC2;
            }
            break;
        }
        let start = if left < 8 {
            rest.len().saturating_sub(8)
        } else {
            done
        };
        let (ctl, has) = word_scan(word(rest.get(start..).unwrap_or_default()));
        if let Some(at) = ctl {
            return (from.saturating_add(start).saturating_add(at), c2 | has);
        }
        c2 |= has;
        done = start.saturating_add(8);
    }
    (run.len(), c2)
}

/// What one pass over a text run found: where it ends, how much of it is printable ASCII, and whether a
/// C1 scalar can hide in the rest.
#[derive(Clone, Copy, Debug)]
pub struct Scanned<'a> {
    run: &'a [u8],
    ctl: usize,
    ascii: usize,
    maybe_c1: bool,
}

impl<'a> Scanned<'a> {
    /// Index of the first byte below 0x20 or equal to 0x7F, or the run length: where the text ends.
    #[must_use]
    pub fn ctl(&self) -> usize {
        self.ctl
    }

    /// Length of the printable-ASCII prefix: the first byte `>= 0x80`, at most [`Scanned::ctl`].
    #[must_use]
    pub fn ascii_len(&self) -> usize {
        self.ascii
    }

    /// Whether a `0xC2` byte occurs in `[ascii_len, ctl)`: only then can the text hold a C1 scalar.
    #[must_use]
    pub fn maybe_c1(&self) -> bool {
        self.maybe_c1
    }

    /// The printable-ASCII prefix as a [`Printable`].
    #[must_use]
    pub fn printable(&self) -> Printable<'a> {
        Printable(self.run.get(..self.ascii).unwrap_or_default())
    }
}

/// Scans `run` once: the end of the text (first control or DEL), the printable-ASCII prefix and the C1 flag.
/// O(`run`), no allocation.
#[must_use]
pub fn scan(run: &[u8]) -> Scanned<'_> {
    let ascii = printable_len(run);
    let (ctl, maybe_c1) = match run.get(ascii) {
        Some(&b) if b >= 0x80 => rest_end(run, ascii),
        _ => (ascii, false),
    };
    Scanned {
        run,
        ctl,
        ascii,
        maybe_c1,
    }
}

/// A text piece for the printer: valid UTF-8 whose first bytes are known printable ASCII.
///
/// Holds the whole piece, the length of that prefix, and the validated rest, so a piece that is pure ASCII
/// was never validated as UTF-8 and the printer never rescans the prefix. The prefix is a lower bound on the
/// piece's printable-ASCII run, not necessarily all of it.
#[derive(Clone, Copy)]
pub struct Text<'a> {
    whole: &'a [u8],
    ascii: usize,
    rest: &'a str,
}

impl<'a> Text<'a> {
    /// A piece from a `&str`, scanning its printable-ASCII prefix.
    #[must_use]
    pub fn new(text: &'a str) -> Text<'a> {
        let ascii = printable_ascii_prefix(text.as_bytes());
        Text {
            whole: text.as_bytes(),
            ascii,
            rest: text.get(ascii..).unwrap_or_default(),
        }
    }

    /// A piece with no trusted prefix: the printer scans it as it goes.
    #[must_use]
    pub fn untrusted(text: &'a str) -> Text<'a> {
        Text {
            whole: text.as_bytes(),
            ascii: 0,
            rest: text,
        }
    }

    /// The parser's constructor: `whole` is valid UTF-8, starts with `prefix` and ends with `rest`.
    pub(crate) fn from_parts(whole: &'a [u8], prefix: Printable<'a>, rest: &'a str) -> Text<'a> {
        debug_assert!(whole.len() == prefix.len().saturating_add(rest.len()));
        debug_assert!(whole.starts_with(prefix.as_bytes()) && whole.ends_with(rest.as_bytes()));
        Text {
            whole,
            ascii: prefix.len(),
            rest,
        }
    }

    /// The trusted printable-ASCII prefix.
    #[must_use]
    pub fn printable(&self) -> Printable<'a> {
        Printable(self.whole.get(..self.ascii).unwrap_or_default())
    }

    /// Everything after the prefix, validated.
    #[must_use]
    pub fn tail(&self) -> &'a str {
        self.rest
    }

    /// The whole piece as bytes (a slice of the parser's input).
    #[must_use]
    pub fn as_bytes(&self) -> &'a [u8] {
        self.whole
    }

    /// The whole piece as text. Validates again: for tests and slow paths, never for the hot printer.
    #[must_use]
    pub fn as_str(&self) -> &'a str {
        core::str::from_utf8(self.whole).unwrap_or_default()
    }

    /// Bytes in the piece.
    #[must_use]
    pub fn len(&self) -> usize {
        self.whole.len()
    }

    /// Whether the piece is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.whole.is_empty()
    }
}

impl PartialEq for Text<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.whole == other.whole
    }
}

impl Eq for Text<'_> {}

impl PartialEq<str> for Text<'_> {
    fn eq(&self, other: &str) -> bool {
        self.whole == other.as_bytes()
    }
}

impl PartialEq<&str> for Text<'_> {
    fn eq(&self, other: &&str) -> bool {
        self.whole == other.as_bytes()
    }
}

impl fmt::Debug for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
