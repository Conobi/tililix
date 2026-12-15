//! The validating decoder. Every size is checked against the bytes that remain, against the
//! resident table the budget was charged with, and against format limits, before anything is
//! allocated from it.

use super::format::{
    LineFlags, LinkOwned, PaletteEntry, FORMAT_VERSION, MAX_BLOCK_LINES, MAX_BLOCK_PAYLOAD_BYTES,
    MAX_LINE_BYTES,
};
use super::varint::read_varint;
use crate::storage::budget::{MAX_LINK_ID_BYTES, MAX_URI_BYTES};
use crate::storage::cell::Semantic;
use crate::storage::codec::CodecError;
use crate::storage::style::{Attrs, Color, LinkId, Style};

/// One style change inside a line: from cell `start`, palette entry `idx` (0 is default).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Run {
    /// First cell of the run.
    pub start: u32,
    /// Palette index; 0 is the default style.
    pub idx: u32,
}

/// A run with its style and link resolved.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StyledRun {
    /// First cell of the run.
    pub start: u32,
    /// Colours and attributes (`link` is `NONE`; see `link`).
    pub style: Style,
    /// OSC 133 mark.
    pub semantic: Semantic,
    /// The hyperlink, if any.
    pub link: Option<LinkOwned>,
}

#[derive(Clone, Copy, Debug)]
struct LineSpan {
    text_start: u32,
    text_len: u32,
    run_start: u32,
    run_count: u32,
}

/// A decoded block: owned text, spans and tables. Lines borrow from it.
#[derive(Debug)]
pub struct DecodedBlock {
    text: String,
    spans: Vec<LineSpan>,
    cells: Vec<u32>,
    flags: Vec<LineFlags>,
    runs: Vec<Run>,
    palette: Vec<PaletteEntry>,
    links: Vec<LinkOwned>,
}

/// One line of a decoded block.
#[derive(Clone, Copy, Debug)]
pub struct LineView<'a> {
    /// The line text (controls already replaced).
    pub text: &'a str,
    /// Cells of the unwrapped line.
    pub cells: u32,
    /// The line flags.
    pub flags: LineFlags,
    /// Style changes in increasing cell order.
    pub runs: &'a [Run],
    palette: &'a [PaletteEntry],
    links: &'a [LinkOwned],
}

impl LineView<'_> {
    /// The runs with styles and links resolved.
    pub fn styled_runs(&self) -> Vec<StyledRun> {
        self.runs
            .iter()
            .map(|r| resolve_one(r.start, r.idx, self.palette, self.links))
            .collect()
    }
}

impl DecodedBlock {
    /// Lines in the block.
    pub fn line_count(&self) -> usize {
        self.spans.len()
    }

    /// Line `i`.
    pub fn line(&self, i: usize) -> Option<LineView<'_>> {
        let s = self.spans.get(i)?;
        let t = usize::try_from(s.text_start).ok()?;
        let end = t.checked_add(usize::try_from(s.text_len).ok()?)?;
        let r = usize::try_from(s.run_start).ok()?;
        let rend = r.checked_add(usize::try_from(s.run_count).ok()?)?;
        Some(LineView {
            text: self.text.get(t..end)?,
            cells: *self.cells.get(i)?,
            flags: *self.flags.get(i)?,
            runs: self.runs.get(r..rend)?,
            palette: &self.palette,
            links: &self.links,
        })
    }

    /// Heap bytes held, for the decoded-block cache budget.
    pub fn heap_bytes(&self) -> u64 {
        let links: usize = self
            .links
            .iter()
            .map(|l| {
                l.uri
                    .capacity()
                    .saturating_add(l.id.as_ref().map_or(0, String::capacity))
                    .saturating_add(48)
            })
            .fold(0, usize::saturating_add);
        let n = [
            self.text.capacity(),
            self.spans.capacity().saturating_mul(size_of::<LineSpan>()),
            self.cells.capacity().saturating_mul(4),
            self.flags.capacity().saturating_mul(2),
            self.runs.capacity().saturating_mul(size_of::<Run>()),
            self.palette
                .capacity()
                .saturating_mul(size_of::<PaletteEntry>()),
            links,
        ]
        .into_iter()
        .fold(0, usize::saturating_add);
        u64::try_from(n).unwrap_or(u64::MAX)
    }
}

/// Decoded heap allowed per payload byte; a fixed slack covers the small tables of a tiny block.
const HEAP_FACTOR: usize = 20;
const HEAP_SLACK: usize = 4096;

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    /// Heap the decode has committed to so far, charged from declared counts before reserving.
    heap: usize,
    /// `HEAP_FACTOR x payload + HEAP_SLACK`.
    heap_cap: usize,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a [u8] {
        self.buf.get(self.pos..).unwrap_or(&[])
    }
    fn byte(&mut self) -> Result<u8, CodecError> {
        let b = *self.rest().first().ok_or(CodecError::Truncated)?;
        self.pos = self.pos.saturating_add(1);
        Ok(b)
    }
    fn varint(&mut self) -> Result<u32, CodecError> {
        let rest = self.rest();
        match read_varint(rest) {
            Some((v, n)) => {
                self.pos = self.pos.saturating_add(n);
                Ok(v)
            }
            None if rest.is_empty() => Err(CodecError::Truncated),
            None => Err(CodecError::Corrupt),
        }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], CodecError> {
        let out = self.rest().get(..n).ok_or(CodecError::Truncated)?;
        self.pos = self.pos.saturating_add(n);
        Ok(out)
    }
    /// A declared entry count, refused unless `count * min_entry` bytes remain and the decoded
    /// form (`count * heap_each` bytes, charged here) stays inside the heap cap. Nothing is
    /// reserved before this returns, so a lying count costs no allocation.
    fn count(&mut self, min_entry: usize, heap_each: usize) -> Result<usize, CodecError> {
        let n = usize::try_from(self.varint()?).map_err(|_| CodecError::Corrupt)?;
        let need = n.checked_mul(min_entry).ok_or(CodecError::Corrupt)?;
        if need > self.rest().len() {
            return Err(CodecError::Corrupt);
        }
        self.charge(n, heap_each)?;
        Ok(n)
    }
    /// Adds `n * each` bytes to the heap total; over the cap is `Corrupt`.
    fn charge(&mut self, n: usize, each: usize) -> Result<(), CodecError> {
        let total = n
            .checked_mul(each)
            .and_then(|b| b.checked_add(self.heap))
            .ok_or(CodecError::Corrupt)?;
        if total > self.heap_cap {
            return Err(CodecError::Corrupt);
        }
        self.heap = total;
        Ok(())
    }
    fn color(&mut self) -> Result<Color, CodecError> {
        Ok(match self.byte()? {
            0 => Color::Default,
            1 => Color::Palette(self.byte()?),
            2 => Color::Rgb(self.byte()?, self.byte()?, self.byte()?),
            _ => return Err(CodecError::Corrupt),
        })
    }
}

fn utf8(bytes: &[u8]) -> Result<&str, CodecError> {
    simdutf8::compat::from_utf8(bytes).map_err(|_| CodecError::Corrupt)
}

fn reserve<T>(v: &mut Vec<T>, n: usize) -> Result<(), CodecError> {
    v.try_reserve_exact(n).map_err(|_| CodecError::NoMemory)
}

/// One run record from the front of `buf`: `prev` is the start of the previous run of the
/// line. Fails unless the start is strictly increasing and below `cells` and the palette index
/// is at most `palette_len`.
pub(crate) fn parse_run(
    buf: &[u8],
    prev: Option<u32>,
    cells: u32,
    palette_len: u32,
) -> Option<(Run, usize)> {
    let (delta, a) = read_varint(buf)?;
    let (idx, b) = read_varint(buf.get(a..)?)?;
    let start = match prev {
        None => delta,
        Some(p) if delta >= 1 => p.checked_add(delta)?,
        Some(_) => return None,
    };
    (start < cells && idx <= palette_len).then_some((Run { start, idx }, a.checked_add(b)?))
}

/// Validates and decodes `payload` against the resident table (`cells`, `flags`, `text_bytes`).
pub fn decode_payload(
    payload: &[u8],
    cells: &[u32],
    flags: &[LineFlags],
    text_bytes: u64,
) -> Result<DecodedBlock, CodecError> {
    if payload.len() > MAX_BLOCK_PAYLOAD_BYTES {
        return Err(CodecError::BadLength);
    }
    if cells.len() != flags.len() || cells.len() > MAX_BLOCK_LINES {
        return Err(CodecError::Corrupt);
    }
    let mut r = Reader {
        buf: payload,
        pos: 0,
        heap: 0,
        heap_cap: payload
            .len()
            .saturating_mul(HEAP_FACTOR)
            .saturating_add(HEAP_SLACK),
    };
    // The resident table is charged first: cells, flags, spans and the line-meta scratch.
    r.charge(
        cells.len(),
        size_of::<u32>()
            .saturating_add(size_of::<LineFlags>())
            .saturating_add(size_of::<LineSpan>())
            .saturating_add(8),
    )?;
    if r.byte()? != FORMAT_VERSION {
        return Err(CodecError::Corrupt);
    }
    // Links: at least has_id + uri_len = 2 bytes each.
    let n_links = r.count(2, size_of::<LinkOwned>())?;
    let mut links = Vec::new();
    reserve(&mut links, n_links)?;
    for _ in 0..n_links {
        let id = match r.byte()? {
            0 => None,
            1 => {
                let len = usize::try_from(r.varint()?).map_err(|_| CodecError::Corrupt)?;
                if len > MAX_LINK_ID_BYTES {
                    return Err(CodecError::Corrupt);
                }
                r.charge(len, 1)?;
                Some(utf8(r.take(len)?)?.to_owned())
            }
            _ => return Err(CodecError::Corrupt),
        };
        let len = usize::try_from(r.varint()?).map_err(|_| CodecError::Corrupt)?;
        if len > MAX_URI_BYTES {
            return Err(CodecError::Corrupt);
        }
        r.charge(len, 1)?;
        let uri = utf8(r.take(len)?)?.to_owned();
        links.push(LinkOwned { id, uri });
    }
    // Palette: at least 3 colour tags + attrs + link + semantic = 6 bytes each.
    let n_pal = r.count(6, size_of::<PaletteEntry>())?;
    let mut palette = Vec::new();
    reserve(&mut palette, n_pal)?;
    for _ in 0..n_pal {
        let fg = r.color()?;
        let bg = r.color()?;
        let underline_color = r.color()?;
        let attrs = u16::try_from(r.varint()?)
            .ok()
            .and_then(Attrs::from_bits)
            .ok_or(CodecError::Corrupt)?;
        let link = r.varint()?;
        if usize::try_from(link).map_or(true, |l| l > links.len()) {
            return Err(CodecError::Corrupt);
        }
        let semantic = match r.byte()? {
            0 => Semantic::None,
            1 => Semantic::Prompt,
            2 => Semantic::Input,
            3 => Semantic::Output,
            _ => return Err(CodecError::Corrupt),
        };
        palette.push(PaletteEntry {
            style: Style {
                fg,
                bg,
                underline_color,
                attrs,
                link: LinkId::NONE,
            },
            link,
            semantic,
        });
    }
    // Line table.
    let n_lines = usize::try_from(r.varint()?).map_err(|_| CodecError::Corrupt)?;
    if n_lines != cells.len() {
        return Err(CodecError::Corrupt);
    }
    let mut metas: Vec<(u32, u32)> = Vec::new();
    reserve(&mut metas, n_lines)?;
    let (mut sum_text, mut sum_runs) = (0_u64, 0_u64);
    for &c in cells {
        let tl = r.varint()?;
        let rc = r.varint()?;
        let within = usize::try_from(tl).is_ok_and(|t| t <= MAX_LINE_BYTES);
        if !within || (tl == 0) != (c == 0) || c > tl || rc > c {
            return Err(CodecError::Corrupt);
        }
        sum_text = sum_text
            .checked_add(u64::from(tl))
            .ok_or(CodecError::Corrupt)?;
        sum_runs = sum_runs
            .checked_add(u64::from(rc))
            .ok_or(CodecError::Corrupt)?;
        metas.push((tl, rc));
    }
    if sum_text != text_bytes {
        return Err(CodecError::Corrupt);
    }
    let text_len = usize::try_from(sum_text).map_err(|_| CodecError::Corrupt)?;
    r.charge(text_len, 1)?;
    let text = utf8(r.take(text_len)?)?;
    // Runs: at least two bytes each, and the blob must end the payload.
    let min_runs = usize::try_from(sum_runs.saturating_mul(2)).unwrap_or(usize::MAX);
    if min_runs > r.rest().len() {
        return Err(CodecError::Truncated);
    }
    let n_runs = usize::try_from(sum_runs).map_err(|_| CodecError::Corrupt)?;
    r.charge(n_runs, size_of::<Run>())?;
    let mut spans = Vec::new();
    reserve(&mut spans, n_lines)?;
    let mut runs = Vec::new();
    reserve(&mut runs, n_runs)?;
    let (mut t_off, mut r_off) = (0_u32, 0_u32);
    let palette_len = u32::try_from(palette.len()).unwrap_or(u32::MAX);
    for (&(tl, rc), &c) in metas.iter().zip(cells) {
        let start = usize::try_from(t_off).map_err(|_| CodecError::Corrupt)?;
        let end = start.checked_add(tl as usize).ok_or(CodecError::Corrupt)?;
        if !text.is_char_boundary(end) {
            return Err(CodecError::Corrupt);
        }
        let mut prev = None;
        for _ in 0..rc {
            let (run, used) =
                parse_run(r.rest(), prev, c, palette_len).ok_or(CodecError::Corrupt)?;
            r.pos = r.pos.saturating_add(used);
            prev = Some(run.start);
            runs.push(run);
        }
        spans.push(LineSpan {
            text_start: t_off,
            text_len: tl,
            run_start: r_off,
            run_count: rc,
        });
        t_off = t_off.checked_add(tl).ok_or(CodecError::Corrupt)?;
        r_off = r_off.checked_add(rc).ok_or(CodecError::Corrupt)?;
    }
    if r.pos != payload.len() {
        return Err(CodecError::Corrupt);
    }
    let mut owned = String::new();
    owned
        .try_reserve_exact(text.len())
        .map_err(|_| CodecError::NoMemory)?;
    owned.push_str(text);
    Ok(DecodedBlock {
        text: owned,
        spans,
        cells: cells.to_vec(),
        flags: flags.to_vec(),
        runs,
        palette,
        links,
    })
}
fn resolve_one(start: u32, idx: u32, palette: &[PaletteEntry], links: &[LinkOwned]) -> StyledRun {
    let entry = usize::try_from(idx)
        .ok()
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| palette.get(i));
    let link = entry
        .and_then(|e| usize::try_from(e.link).ok())
        .and_then(|l| l.checked_sub(1))
        .and_then(|l| links.get(l))
        .cloned();
    StyledRun {
        start,
        style: entry.map_or(Style::default(), |e| e.style),
        semantic: entry.map_or(Semantic::None, |e| e.semantic),
        link,
    }
}

/// Resolves a writer's encoded run bytes (start delta, palette index pairs) of one line.
pub fn resolve_run_bytes(
    bytes: &[u8],
    count: u32,
    palette: &[PaletteEntry],
    links: &[LinkOwned],
) -> Vec<StyledRun> {
    let (mut pos, mut start) = (0_usize, 0_u32);
    let mut out = Vec::new();
    for n in 0..count {
        let Some((delta, a)) = bytes.get(pos..).and_then(read_varint) else {
            break;
        };
        pos = pos.saturating_add(a);
        let Some((idx, b)) = bytes.get(pos..).and_then(read_varint) else {
            break;
        };
        pos = pos.saturating_add(b);
        start = if n == 0 {
            delta
        } else {
            start.saturating_add(delta)
        };
        out.push(resolve_one(start, idx, palette, links));
    }
    out
}
