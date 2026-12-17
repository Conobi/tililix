//! The encoding side of a block: interning, the byte buffers, `finish`.

use std::collections::BTreeMap;

use super::format::{LineFlags, LinkOwned, PaletteEntry, FORMAT_VERSION};
use super::varint::encode_varint;
use crate::storage::cell::Semantic;
use crate::storage::style::{Color, LinkId, Style};

fn color_key(c: Color) -> u32 {
    match c {
        Color::Default => 0,
        Color::Palette(n) => u32::from_be_bytes([1, 0, 0, n]),
        Color::Rgb(r, g, b) => u32::from_be_bytes([2, r, g, b]),
    }
}

fn put_color(out: &mut Vec<u8>, c: Color) {
    match c {
        Color::Default => out.push(0),
        Color::Palette(n) => out.extend_from_slice(&[1, n]),
        Color::Rgb(r, g, b) => out.extend_from_slice(&[2, r, g, b]),
    }
}

fn semantic_byte(s: Semantic) -> u8 {
    match s {
        Semantic::None => 0,
        Semantic::Prompt => 1,
        Semantic::Input => 2,
        Semantic::Output => 3,
    }
}

/// Style ids below this many memo keys (`id * 4 + mark`) are memoised densely.
const MEMO_KEYS: usize = 65_536;

/// Accumulates one block: closed lines plus the bytes of at most one open line at the end.
#[derive(Default, Debug)]
pub struct BlockWriter {
    links_enc: Vec<u8>,
    link_count: u32,
    link_index: BTreeMap<(Option<String>, String, u32), u32>,
    palette_enc: Vec<u8>,
    palette_count: u32,
    palette_index: BTreeMap<[u32; 6], u32>,
    line_table: Vec<u8>,
    text: Vec<u8>,
    runs: Vec<u8>,
    cells: Vec<u32>,
    flags: Vec<LineFlags>,
    closed_text: usize,
    closed_runs: usize,
    // Decoded twins and per-line end offsets: the open tail reads its closed lines from here.
    link_list: Vec<LinkOwned>,
    palette_list: Vec<PaletteEntry>,
    text_ends: Vec<u32>,
    run_ends: Vec<u32>,
    run_counts: Vec<u32>,
    /// `((palette index << 1) | linked) + 1` by `style id * 4 + mark`; 0 means unknown.
    memo: Vec<u32>,
    memo_epoch: u64,
}

/// One closed line of a writer, borrowed from its buffers.
#[derive(Clone, Copy, Debug)]
pub struct WriterLine<'a> {
    /// The text bytes (valid UTF-8 by construction).
    pub text: &'a [u8],
    /// Cells of the unwrapped line.
    pub cells: u32,
    /// The line flags.
    pub flags: LineFlags,
    /// The encoded runs (delta, index varint pairs).
    pub run_bytes: &'a [u8],
    /// Number of runs encoded in `run_bytes`.
    pub run_count: u32,
    /// The block's palette (entry `i` is index `i + 1`).
    pub palette: &'a [PaletteEntry],
    /// The block's links (entry `i` is index `i + 1`).
    pub links: &'a [LinkOwned],
}

impl BlockWriter {
    /// An empty writer.
    pub fn new() -> BlockWriter {
        BlockWriter::default()
    }

    /// The memoised `(palette index, has link)` of `(style, mark)` under table epoch `epoch`.
    pub(crate) fn memo_get(&self, style: u16, mark: Semantic, epoch: u64) -> Option<(u32, bool)> {
        if self.memo_epoch != epoch {
            return None;
        }
        let key = usize::from(style)
            .wrapping_mul(4)
            .wrapping_add(usize::from(semantic_byte(mark)));
        let v = self
            .memo
            .get(key)
            .copied()
            .filter(|&v| v != 0)?
            .wrapping_sub(1);
        Some((v.wrapping_shr(1), v & 1 == 1))
    }

    /// Remembers it; a new epoch clears the memo, and ids past the cap are not memoised.
    pub(crate) fn memo_set(
        &mut self,
        style: u16,
        mark: Semantic,
        epoch: u64,
        index: u32,
        linked: bool,
    ) {
        if self.memo_epoch != epoch {
            self.memo.clear();
            self.memo_epoch = epoch;
        }
        let key = usize::from(style)
            .wrapping_mul(4)
            .wrapping_add(usize::from(semantic_byte(mark)));
        if key >= MEMO_KEYS {
            return;
        }
        if self.memo.len() <= key {
            self.memo.resize(key.saturating_add(1), 0);
        }
        if let Some(slot) = self.memo.get_mut(key) {
            *slot = index
                .wrapping_shl(1)
                .wrapping_add(u32::from(linked))
                .wrapping_add(1);
        }
    }

    /// Block-local link index (1-based) of `(id, uri)`, adding it on first use; links without an
    /// id merge by URI (see [`BlockWriter::intern_link_from`]).
    pub fn intern_link(&mut self, id: Option<&str>, uri: &str) -> u32 {
        self.intern_link_from(id, uri, 0)
    }

    /// Like [`BlockWriter::intern_link`]. A link without an
    /// id is its own link: `source` (the table's link id, 0 when unknown) keeps two such links
    /// with one URI apart; with an id, `(id, uri)` alone names the link.
    pub fn intern_link_from(&mut self, id: Option<&str>, uri: &str, source: u32) -> u32 {
        let key = (
            id.map(str::to_owned),
            uri.to_owned(),
            if id.is_some() { 0 } else { source },
        );
        if let Some(&i) = self.link_index.get(&key) {
            return i;
        }
        self.link_count = self.link_count.saturating_add(1);
        match id {
            None => self.links_enc.push(0),
            Some(id) => {
                self.links_enc.push(1);
                encode_varint(
                    u32::try_from(id.len()).unwrap_or(u32::MAX),
                    &mut self.links_enc,
                );
                self.links_enc.extend_from_slice(id.as_bytes());
            }
        }
        encode_varint(
            u32::try_from(uri.len()).unwrap_or(u32::MAX),
            &mut self.links_enc,
        );
        self.links_enc.extend_from_slice(uri.as_bytes());
        self.link_list.push(LinkOwned::new(id, uri));
        self.link_index.insert(key, self.link_count);
        self.link_count
    }

    /// Palette index of `(style, link, semantic)`: 0 for the all-default entry, else 1-based,
    /// adding it on first use. `style.link` is ignored (the link is the block-local `link`).
    pub fn intern_style(&mut self, style: Style, link: u32, semantic: Semantic) -> u32 {
        let key = [
            color_key(style.fg),
            color_key(style.bg),
            color_key(style.underline_color),
            u32::from(style.attrs.bits()),
            link,
            u32::from(semantic_byte(semantic)),
        ];
        if key == [0; 6] {
            return 0;
        }
        if let Some(&i) = self.palette_index.get(&key) {
            return i;
        }
        self.palette_count = self.palette_count.saturating_add(1);
        put_color(&mut self.palette_enc, style.fg);
        put_color(&mut self.palette_enc, style.bg);
        put_color(&mut self.palette_enc, style.underline_color);
        encode_varint(u32::from(style.attrs.bits()), &mut self.palette_enc);
        encode_varint(link, &mut self.palette_enc);
        self.palette_enc.push(semantic_byte(semantic));
        self.palette_list.push(PaletteEntry {
            style: Style {
                link: LinkId::NONE,
                ..style
            },
            link,
            semantic,
        });
        self.palette_index.insert(key, self.palette_count);
        self.palette_count
    }

    /// The text blob; the open line's bytes are everything after the last closed line.
    pub fn text_mut(&mut self) -> &mut Vec<u8> {
        &mut self.text
    }

    /// Bytes of the open line's text so far.
    pub fn open_text_len(&self) -> usize {
        self.text.len().saturating_sub(self.closed_text)
    }

    /// Bytes of the open line's runs so far.
    pub fn open_run_bytes(&self) -> usize {
        self.runs.len().saturating_sub(self.closed_runs)
    }

    /// Appends one run (start delta from the previous run, palette index) to the open line.
    #[inline]
    pub fn push_run_raw(&mut self, delta: u32, idx: u32) {
        encode_varint(delta, &mut self.runs);
        encode_varint(idx, &mut self.runs);
    }

    /// The open line's run bytes, for carrying them into a new writer at a seal.
    pub fn open_run_bytes_slice(&self) -> &[u8] {
        self.runs.get(self.closed_runs..).unwrap_or(&[])
    }

    /// The block-local palette and link tables, for resolving the open line's runs.
    pub fn tables(&self) -> (&[PaletteEntry], &[LinkOwned]) {
        (&self.palette_list, &self.link_list)
    }

    /// The open line's text bytes.
    pub fn open_text_slice(&self) -> &[u8] {
        self.text.get(self.closed_text..).unwrap_or(&[])
    }

    /// Cuts the open line back to `text_len` text bytes and `run_bytes` run bytes.
    pub fn truncate_open(&mut self, text_len: usize, run_bytes: usize) {
        self.text
            .truncate(self.closed_text.saturating_add(text_len));
        self.runs
            .truncate(self.closed_runs.saturating_add(run_bytes));
    }

    /// Closes the open line with its resident facts and run count.
    pub fn close_line(&mut self, cells: u32, flags: LineFlags, run_count: u32) {
        let text_len = self.text.len().saturating_sub(self.closed_text);
        encode_varint(
            u32::try_from(text_len).unwrap_or(u32::MAX),
            &mut self.line_table,
        );
        encode_varint(run_count, &mut self.line_table);
        self.cells.push(cells);
        self.flags.push(flags);
        self.closed_text = self.text.len();
        self.closed_runs = self.runs.len();
        self.text_ends
            .push(u32::try_from(self.closed_text).unwrap_or(u32::MAX));
        self.run_ends
            .push(u32::try_from(self.closed_runs).unwrap_or(u32::MAX));
        self.run_counts.push(run_count);
    }

    /// Closed line `i`, read straight from the buffers.
    pub fn closed_line(&self, i: usize) -> Option<WriterLine<'_>> {
        let end = usize::try_from(*self.text_ends.get(i)?).ok()?;
        let rend = usize::try_from(*self.run_ends.get(i)?).ok()?;
        let (start, rstart) = match i.checked_sub(1) {
            None => (0, 0),
            Some(p) => (
                usize::try_from(*self.text_ends.get(p)?).ok()?,
                usize::try_from(*self.run_ends.get(p)?).ok()?,
            ),
        };
        Some(WriterLine {
            text: self.text.get(start..end)?,
            cells: *self.cells.get(i)?,
            flags: *self.flags.get(i)?,
            run_bytes: self.runs.get(rstart..rend)?,
            run_count: *self.run_counts.get(i)?,
            palette: &self.palette_list,
            links: &self.link_list,
        })
    }

    /// Text bytes of the closed lines.
    pub fn closed_text_bytes(&self) -> u64 {
        u64::try_from(self.closed_text).unwrap_or(u64::MAX)
    }

    /// Closed lines so far.
    pub fn closed_lines(&self) -> usize {
        self.cells.len()
    }

    /// Cells of closed line `i`.
    pub fn closed_cells(&self, i: usize) -> Option<u32> {
        self.cells.get(i).copied()
    }

    fn sections_len(&self) -> usize {
        // version + three counts (5 bytes each at worst) + encoded sections
        1_usize
            .saturating_add(15)
            .saturating_add(self.links_enc.len())
            .saturating_add(self.palette_enc.len())
            .saturating_add(self.line_table.len())
    }

    /// Payload size if finished now, closed lines only (the seal trigger).
    pub fn closed_payload_len(&self) -> usize {
        self.sections_len()
            .saturating_add(self.closed_text)
            .saturating_add(self.closed_runs)
    }

    /// Payload size including the open line (an upper bound of the finished size).
    pub fn payload_len(&self) -> usize {
        self.sections_len()
            .saturating_add(self.text.len())
            .saturating_add(self.runs.len())
    }

    /// Bytes held by the buffers (capacity), for the open-tail usage figure.
    pub fn held_bytes(&self) -> u64 {
        let n = [
            self.links_enc.capacity(),
            self.palette_enc.capacity(),
            self.line_table.capacity(),
            self.text.capacity(),
            self.runs.capacity(),
            self.cells.capacity().saturating_mul(4),
            self.flags.capacity().saturating_mul(2),
            self.text_ends.capacity().saturating_mul(4),
            self.run_ends.capacity().saturating_mul(4),
            self.run_counts.capacity().saturating_mul(4),
            self.palette_list.capacity().saturating_mul(48),
        ]
        .into_iter()
        .fold(0, usize::saturating_add);
        u64::try_from(n).unwrap_or(u64::MAX)
    }

    /// The finished payload and its resident table. Open-line bytes are dropped: close the
    /// line first.
    pub(super) fn into_parts(mut self) -> (Vec<u8>, Vec<u32>, Vec<LineFlags>, u64) {
        self.text.truncate(self.closed_text);
        self.runs.truncate(self.closed_runs);
        let mut out = Vec::with_capacity(self.closed_payload_len());
        out.push(FORMAT_VERSION);
        encode_varint(self.link_count, &mut out);
        out.extend_from_slice(&self.links_enc);
        encode_varint(self.palette_count, &mut out);
        out.extend_from_slice(&self.palette_enc);
        encode_varint(
            u32::try_from(self.cells.len()).unwrap_or(u32::MAX),
            &mut out,
        );
        out.extend_from_slice(&self.line_table);
        out.extend_from_slice(&self.text);
        out.extend_from_slice(&self.runs);
        let text_bytes = u64::try_from(self.text.len()).unwrap_or(u64::MAX);
        (out, self.cells, self.flags, text_bytes)
    }
}

/// A [`LinkOwned`] view helper for tests and the freezer.
impl LinkOwned {
    /// Builds an owned link.
    pub fn new(id: Option<&str>, uri: &str) -> LinkOwned {
        LinkOwned {
            id: id.map(str::to_owned),
            uri: uri.to_owned(),
        }
    }
}
