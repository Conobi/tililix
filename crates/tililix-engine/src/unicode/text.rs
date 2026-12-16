//! The text layer: width and cluster boundaries of whole strings, by the printer's rules.
//! Storage calls it to segment frozen text exactly as the printer segmented it.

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

/// Whether every scalar is printable ASCII or in `U+00A0..=U+00FF`: one cell each, and no
/// scalar can join its neighbour, in either mode. Wide, combining and emoji text is never
/// simple, even when it happens to be narrow.
pub fn is_simple_width(text: &str) -> bool {
    text.chars()
        .all(|c| matches!(c, ' '..='~' | '\u{A0}'..='\u{FF}'))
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
