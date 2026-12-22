//! The persistent search copy: a pane's text as logical lines, chunked and
//! compressed, keyed by line id.
//!
//! Text is lowercased, soft wraps joined, one `\n` per line end; the store
//! never looks inside a line. A copy covers `[older)`, at most one gap, and
//! `[newest)` (see [`Coverage`]); the newest part ends in a plain *open*
//! chunk that grows until it is sealed. Everything is pure: compression
//! goes through [`Codec`], so the real implementation lives elsewhere.
//!
//! Chunk rules: a chunk is sealed at the first line end past
//! [`CHUNK_TARGET`] bytes; a single line is cut at [`CHUNK_CUT`], the cut
//! chunk `continues` and the next one records how many bytes of the line
//! came before it (`skip`). `bytes()` is the figure the memory ceiling is
//! checked against; the tail text and the codec's buffers are not counted.

use std::collections::VecDeque;
use std::mem;
use std::ops::Range;

use memchr::{memchr, memchr_iter, memrchr};

/// Stable name of a logical line: the count of line ends before it.
pub type LineId = u64;

/// The row of a line the history no longer holds (the marks drop it).
pub const ROW_PRUNED: u64 = u64::MAX;

/// A chunk is sealed at the first line end at or past this many bytes.
pub const CHUNK_TARGET: usize = 64 * 1024;
/// A single line is cut into chunks of at most this many bytes.
pub const CHUNK_CUT: usize = 512 * 1024;
/// Plain bytes kept after a continued chunk, so a match across the cut can
/// be found without decoding the next chunk.
pub const SEAM_HEAD: usize = 1024;
/// Bytes charged per chunk for its bookkeeping, on top of its frame.
pub const CHUNK_META_BYTES: usize = 100;

const _: () = assert!(SEAM_HEAD >= crate::search::MAX_NEEDLE_BYTES - 1);

/// Why a [`Codec`] call failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecError {
    /// Out of memory for the codec's context.
    Alloc,
    /// The frame does not decode to the recorded text.
    Corrupt,
}

/// Compression behind the store; implemented by the caller (zstd).
pub trait Codec {
    /// Appends the frame for `plain` to `out`.
    fn compress(&mut self, plain: &[u8], out: &mut Vec<u8>) -> Result<(), CodecError>;
    /// Appends the `plain_len` bytes `frame` decodes to onto `out`; a
    /// different length is treated as corruption by the store.
    fn decompress(
        &mut self,
        frame: &[u8],
        plain_len: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), CodecError>;
}

/// A chunk that could not be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// First failure: re-read its lines from the terminal and
    /// [`Store::splice`] them in; see [`Store::pending_reread`].
    Reread,
    /// It failed again after a re-read: its lines are given up.
    GivenUp,
}

/// Why [`Store::read_lines`] gave nothing.
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// The range is not (wholly) inside one covered part.
    Uncovered,
    /// A chunk needs a re-read first.
    Reread,
    /// A chunk was given up.
    GivenUp,
}

/// Why an edit of the copy was refused (the copy is unchanged).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejected {
    /// The text does not join the part it was meant for.
    NotContiguous,
    /// The text does not end in a line end.
    PartialLine,
    /// The text would not fit under the memory ceiling.
    Ceiling,
    /// The text reaches below the floor.
    BelowFloor,
    /// The range is not (wholly) inside one covered part.
    Uncovered,
    /// A chunk the edit needs could not be decoded.
    Unreadable,
}

enum Frame {
    Plain(Vec<u8>),
    Packed(Box<[u8]>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Health {
    Ok,
    /// Failed once; waiting for a re-read.
    Pending,
    GivenUp,
}

/// A sealed chunk: whole lines (or pieces of a cut line) of the copy.
pub struct Chunk {
    frame: Frame,
    plain_len: u32,
    first_line: LineId,
    lines: u32,
    skip: u32,
    continues: bool,
    head: Option<Box<[u8]>>,
    health: Health,
    /// A re-read already replaced it once: the next failure gives it up.
    reread: bool,
}

impl Chunk {
    /// Plain (decoded) size in bytes.
    #[cfg(test)]
    pub fn plain_len(&self) -> u32 {
        self.plain_len
    }

    /// Id of the line holding the chunk's first byte.
    pub fn first_line(&self) -> LineId {
        self.first_line
    }

    /// Line ends inside the chunk.
    pub fn lines(&self) -> u32 {
        self.lines
    }

    /// Bytes of its first line that lie in the chunk before this one.
    pub fn skip(&self) -> u32 {
        self.skip
    }

    /// Its last line goes on in the next chunk.
    pub fn continues(&self) -> bool {
        self.continues
    }

    /// The first [`SEAM_HEAD`] bytes, plain; kept only when the chunk
    /// before this one continues into it.
    pub fn head(&self) -> Option<&[u8]> {
        self.head.as_deref()
    }

    /// Whether the frame is compressed (false: kept plain, e.g. after an
    /// allocation failure).
    #[cfg(test)]
    pub fn is_packed(&self) -> bool {
        matches!(self.frame, Frame::Packed(_))
    }

    /// One past the last line id the chunk touches (a continued last line
    /// counts).
    fn span_end(&self) -> LineId {
        self.first_line + u64::from(self.lines) + u64::from(self.continues)
    }

    fn cost(&self) -> usize {
        let frame = match &self.frame {
            Frame::Plain(v) => v.len(),
            Frame::Packed(f) => f.len(),
        };
        frame + CHUNK_META_BYTES + self.head.as_ref().map_or(0, |h| h.len())
    }
}

/// The plain chunk being filled; becomes a [`Chunk`] when sealed.
struct Open {
    first_line: LineId,
    skip: u32,
    lines: u32,
    text: Vec<u8>,
}

impl Open {
    fn new(first_line: LineId) -> Self {
        Open {
            first_line,
            skip: 0,
            lines: 0,
            text: Vec::new(),
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        self.lines += memchr_iter(b'\n', bytes).count() as u32;
        self.text.extend_from_slice(bytes);
    }

    /// Seals the text so far as a plain chunk and starts the next one where
    /// it left off (inside the same line when the text did not end on a
    /// line end).
    fn seal(&mut self) -> Chunk {
        let text = mem::take(&mut self.text);
        let continues = text.last() != Some(&b'\n');
        let skip = self.skip;
        let lines = self.lines;
        let first_line = self.first_line;
        let tail_len = match memrchr(b'\n', &text) {
            Some(i) => text.len() - i - 1,
            None => text.len() + skip as usize,
        };
        self.first_line += u64::from(lines);
        self.skip = if continues {
            u32::try_from(tail_len).unwrap_or(u32::MAX)
        } else {
            0
        };
        self.lines = 0;
        let head = (skip > 0).then(|| text[..text.len().min(SEAM_HEAD)].into());
        Chunk {
            plain_len: text.len() as u32,
            frame: Frame::Plain(text),
            first_line,
            lines,
            skip,
            continues,
            head,
            health: Health::Ok,
            reread: false,
        }
    }
}

/// Feeds `text` into `open`, pushing each chunk it seals onto `sealed`:
/// at the first line end past the target, or at the cut size inside a line.
fn feed(open: &mut Open, mut text: &[u8], sealed: &mut Vec<Chunk>) {
    while !text.is_empty() {
        let room = CHUNK_CUT.saturating_sub(open.text.len());
        if room == 0 {
            sealed.push(open.seal());
            continue;
        }
        let from = CHUNK_TARGET.saturating_sub(open.text.len() + 1);
        let line_end = text
            .get(from..)
            .and_then(|t| memchr(b'\n', t))
            .map_or(text.len(), |p| from + p + 1);
        let (piece, rest) = text.split_at(line_end.min(room));
        open.push(piece);
        text = rest;
        if open.text.len() >= CHUNK_TARGET {
            sealed.push(open.seal());
        }
    }
}

/// Appends the plain text of `chunk` to `out`; `Corrupt` on any mismatch.
fn decode_plain(chunk: &Chunk, codec: &mut dyn Codec, out: &mut Vec<u8>) -> Result<(), CodecError> {
    match &chunk.frame {
        Frame::Plain(v) => out.extend_from_slice(v),
        Frame::Packed(f) => {
            let before = out.len();
            let done = codec.decompress(f, chunk.plain_len as usize, out);
            if done.is_err() || out.len() - before != chunk.plain_len as usize {
                out.truncate(before);
                return Err(CodecError::Corrupt);
            }
        }
    }
    Ok(())
}

/// Byte offset just after the `n`-th line end of `text` (0 for `n == 0`).
fn after_nth_line_end(text: &[u8], n: u64) -> Option<usize> {
    match n {
        0 => Some(0),
        _ => memchr_iter(b'\n', text)
            .nth(usize::try_from(n - 1).ok()?)
            .map(|i| i + 1),
    }
}

/// What the copy covers: `older`, then at most one gap, then `newest`
/// (the part that follows the terminal's end). With no gap, `older` is
/// empty and `newest` is the whole copy. Ranges are line ids.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Coverage {
    pub older: Range<LineId>,
    pub newest: Range<LineId>,
}

/// The open chunk as the scan sees it: plain text of whole lines (the
/// first one possibly continuing a cut line, `skip` bytes in).
#[derive(Debug, Clone, Copy)]
pub struct OpenView<'a> {
    pub first_line: LineId,
    pub skip: u32,
    pub lines: u32,
    pub text: &'a [u8],
}

/// The screen's text from its first incomplete line; replaced every turn
/// and never part of the chunks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tail {
    pub first_line: LineId,
    pub text: Vec<u8>,
}

/// Where a gap is open: the older part ends at `from` and the lines up to
/// the newest part's first line are missing.
#[derive(Clone, Copy)]
struct Gap {
    from: LineId,
    /// Chunks before the gap: the older part.
    older: usize,
}

/// The chunked copy of one pane's lines. See the module docs.
pub struct Store {
    /// Sealed chunks ordered by `(first_line, skip)`: the older part, the
    /// gap if any, then the newest part.
    chunks: VecDeque<Chunk>,
    /// [`Chunk::cost`] summed over `chunks`.
    chunk_bytes: usize,
    gap: Option<Gap>,
    open: Option<Open>,
    /// One past the newest part's last complete line.
    end: LineId,
    tail: Tail,
    floor: LineId,
    ceiling: usize,
    matches_bytes: usize,
    /// Some sealed chunk may be kept plain after a failed compression.
    may_be_unpacked: bool,
    scratch: Vec<u8>,
}

impl Store {
    /// An empty copy that evicts its oldest chunks past `ceiling_bytes`.
    pub fn new(ceiling_bytes: usize) -> Self {
        Store {
            chunks: VecDeque::new(),
            chunk_bytes: 0,
            gap: None,
            open: None,
            end: 0,
            tail: Tail::default(),
            floor: 0,
            ceiling: ceiling_bytes,
            matches_bytes: 0,
            may_be_unpacked: false,
            scratch: Vec::new(),
        }
    }

    /// Adds whole lines at the newest end; `first` must be the current end
    /// (any line, while the newest part is still empty and no gap is open;
    /// the gap's end while one is). Seals chunks as they fill, then evicts
    /// the oldest ones if the ceiling is passed.
    pub fn append_lines(
        &mut self,
        first: LineId,
        text: &[u8],
        codec: &mut dyn Codec,
    ) -> Result<(), Rejected> {
        whole_lines(text)?;
        self.push_text(first, text, codec)
    }

    /// [`Store::append_lines`] for text that may end inside a line, so a line
    /// too long to read at once is stored piece by piece. The line is not
    /// counted in the range until its line end arrives; the next call
    /// continues it with the same `first` (the id of the unfinished line).
    /// An edit, cut or gap while a line is unfinished leaves the copy
    /// unusable: clear it.
    pub fn append_piece(
        &mut self,
        first: LineId,
        text: &[u8],
        codec: &mut dyn Codec,
    ) -> Result<(), Rejected> {
        self.push_text(first, text, codec)
    }

    fn push_text(
        &mut self,
        first: LineId,
        text: &[u8],
        codec: &mut dyn Codec,
    ) -> Result<(), Rejected> {
        let empty = self.chunks.len() == self.older() && self.open.is_none();
        if empty && self.gap.is_none() {
            self.end = first;
        } else if first != self.end {
            return Err(Rejected::NotContiguous);
        }
        let mut open = self.open.take().unwrap_or_else(|| Open::new(first));
        let mut sealed = Vec::new();
        feed(&mut open, text, &mut sealed);
        self.end += memchr_iter(b'\n', text).count() as u64;
        // A chunk sealed mid-line leaves an empty open chunk that remembers
        // where in the line it is.
        self.open = (!open.text.is_empty() || open.skip > 0).then_some(open);
        if !sealed.is_empty() {
            self.retry_unpacked(codec);
            for chunk in self.pack_all(sealed, codec) {
                self.push_back(chunk);
            }
        }
        self.evict();
        Ok(())
    }

    /// Adds whole lines in front of the newest part (the backward fill):
    /// `text` holds the lines ending just before `end`, which must be the
    /// newest part's start. The caller reads in blocks of about a chunk;
    /// each call becomes at least one chunk. Refused under the ceiling or
    /// below the floor; nothing is changed then.
    pub fn prepend_lines(
        &mut self,
        end: LineId,
        text: &[u8],
        codec: &mut dyn Codec,
    ) -> Result<(), Rejected> {
        whole_lines(text)?;
        if end != self.newest_front() {
            return Err(Rejected::NotContiguous);
        }
        let count = memchr_iter(b'\n', text).count() as u64;
        let first = end.checked_sub(count).ok_or(Rejected::BelowFloor)?;
        if first < self.floor {
            return Err(Rejected::BelowFloor);
        }
        if self.gap.is_some_and(|g| first < g.from) {
            return Err(Rejected::NotContiguous);
        }
        if self.bytes() + text.len() > self.ceiling {
            return Err(Rejected::Ceiling);
        }
        let mut open = Open::new(first);
        let mut sealed = Vec::new();
        feed(&mut open, text, &mut sealed);
        if !open.text.is_empty() {
            sealed.push(open.seal());
        }
        self.retry_unpacked(codec);
        let at = self.older();
        for chunk in self.pack_all(sealed, codec).into_iter().rev() {
            self.chunk_bytes += chunk.cost();
            self.chunks.insert(at, chunk);
        }
        Ok(())
    }

    /// The terminal's lines below `first_live` are gone (pruned or erased):
    /// drops the chunks lying wholly below it, from every part, and raises
    /// the floor. A chunk that straddles it stays whole (if it begins inside
    /// a cut line, that first line is then only partly there). A gap shrinks
    /// from its start, and closes when the pruning passes it.
    pub fn drop_below(&mut self, first_live: LineId) {
        self.floor = self.floor.max(first_live);
        while self
            .chunks
            .front()
            .is_some_and(|c| c.span_end() <= first_live)
        {
            self.pop_front();
        }
        if self.chunks.len() == self.older()
            && self
                .open
                .as_ref()
                .is_some_and(|o| o.first_line + u64::from(o.lines) <= first_live)
        {
            self.open = None;
        }
        let front = self.newest_front();
        if let Some(gap) = self.gap.as_mut() {
            if gap.older == 0 {
                gap.from = gap.from.max(first_live.min(front));
            }
            if gap.from >= front {
                self.gap = None;
            }
        }
    }

    /// The terminal's end moved back to `new_end`: removes the lines from
    /// it on. A sealed chunk cut inside is decoded and kept plain as the
    /// open chunk; one that cannot be decoded is dropped whole and the end
    /// falls back to its first line (the caller re-appends). Cutting at or
    /// below the newest part's start removes that part and the gap.
    pub fn cut_end(&mut self, new_end: LineId, codec: &mut dyn Codec) {
        if new_end >= self.end {
            return;
        }
        if let Some(gap) = self.gap.filter(|_| new_end <= self.newest_front()) {
            self.chunks.truncate(gap.older);
            self.recount();
            self.open = None;
            self.end = gap.from;
            self.gap = None;
            if new_end >= self.end {
                return;
            }
        }
        let mut new_end = new_end;
        let start = self.newest_front();
        if let Some(open) = self.open.as_mut() {
            if open.first_line >= new_end {
                self.open = None;
            } else {
                let keep = new_end - open.first_line;
                let at = after_nth_line_end(&open.text, keep).unwrap_or(open.text.len());
                open.text.truncate(at);
                open.lines = keep as u32;
            }
        }
        if self.open.is_none() {
            while self.chunks.len() > self.older() {
                let Some(last) = self.chunks.back() else {
                    break;
                };
                if last.first_line >= new_end {
                    self.pop_back();
                    continue;
                }
                let keep = new_end - last.first_line;
                if keep == u64::from(last.lines) && !last.continues {
                    break;
                }
                let Some(chunk) = self.pop_back() else {
                    break;
                };
                let mut text = Vec::with_capacity(chunk.plain_len as usize);
                if decode_plain(&chunk, codec, &mut text).is_err() {
                    new_end = chunk.first_line;
                    continue;
                }
                let at = after_nth_line_end(&text, keep).unwrap_or(text.len());
                text.truncate(at);
                self.open = Some(Open {
                    first_line: chunk.first_line,
                    skip: chunk.skip,
                    lines: keep as u32,
                    text,
                });
                break;
            }
        }
        self.end = new_end.max(start);
    }

    /// Replaces the lines `old` of one part by `new_text`, which must hold
    /// as many whole lines (`NotContiguous` otherwise): only the chunks `old`
    /// touches are decoded and rebuilt, and no id moves. A chunk waiting for
    /// a re-read that is replaced here keeps the "already re-read once" mark,
    /// so a second failure gives it up. The open chunk is sealed first.
    pub fn splice(
        &mut self,
        old: Range<LineId>,
        new_text: &[u8],
        codec: &mut dyn Codec,
    ) -> Result<(), Rejected> {
        whole_lines(new_text)?;
        if old.is_empty() {
            return Err(Rejected::Uncovered);
        }
        if memchr_iter(b'\n', new_text).count() as u64 != old.end - old.start {
            return Err(Rejected::NotContiguous);
        }
        let held = |r: &Range<LineId>| old.start >= r.start && old.end <= r.end;
        let cov = self.coverage();
        let in_older = self.gap.is_some() && held(&cov.older);
        if !in_older && !held(&cov.newest) {
            return Err(Rejected::Uncovered);
        }
        if !in_older {
            self.seal_open(codec);
        }
        let touched = self.touching(&old);
        if touched.is_empty() {
            return Err(Rejected::Uncovered);
        }
        let (lo, hi) = (touched.start, touched.end - 1);
        let (f_first, f_skip) = (self.chunks[lo].first_line, self.chunks[lo].skip);
        let (l_first, l_end) = (self.chunks[hi].first_line, self.chunks[hi].span_end());
        let first_line = f_first.min(old.start);
        let skip = if f_first < old.start { f_skip } else { 0 };
        let carry = self
            .chunks
            .range(lo..=hi)
            .any(|c| c.reread || c.health == Health::Pending);

        // Only a chunk holding lines outside `old` needs decoding: a chunk
        // being re-read because it is corrupt lies wholly inside it.
        let mut lo_text = Vec::new();
        let mut prefix = Vec::new();
        if f_first < old.start {
            self.decode_at(lo, codec, &mut lo_text)
                .map_err(|_| Rejected::Unreadable)?;
            let at = after_nth_line_end(&lo_text, old.start - f_first).unwrap_or(lo_text.len());
            prefix = lo_text[..at].to_vec();
        }
        let mut suffix = Vec::new();
        if l_end > old.end {
            let mut hi_text = Vec::new();
            let text = if lo == hi && f_first < old.start {
                &lo_text
            } else {
                self.decode_at(hi, codec, &mut hi_text)
                    .map_err(|_| Rejected::Unreadable)?;
                &hi_text
            };
            let from = after_nth_line_end(text, old.end - l_first).unwrap_or(text.len());
            suffix = text[from..].to_vec();
        }

        let mut all = prefix;
        all.extend_from_slice(new_text);
        all.extend_from_slice(&suffix);
        let mut open = Open::new(first_line);
        open.skip = skip;
        let mut sealed = Vec::new();
        feed(&mut open, &all, &mut sealed);
        if !open.text.is_empty() {
            sealed.push(open.seal());
        }
        let mut rebuilt = self.pack_all(sealed, codec);
        for c in &mut rebuilt {
            c.reread = carry;
        }
        if let Some(gap) = self.gap.as_mut().filter(|_| in_older) {
            gap.older = gap.older + rebuilt.len() - touched.len();
        }
        let mut later = self.chunks.split_off(hi + 1);
        self.chunks.truncate(lo);
        self.chunks.extend(rebuilt);
        self.chunks.append(&mut later);
        self.recount();
        Ok(())
    }

    /// Forgets everything: chunks, gap, tail and floor. A last resort; the
    /// ceiling stays.
    pub fn clear(&mut self) {
        let ceiling = self.ceiling;
        *self = Store::new(ceiling);
    }

    /// The terminal's end jumped to `newest_from` (a flood): lines from the
    /// current end up to it are not in the copy. What exists becomes the
    /// older part; a partial newest part from an earlier flood is dropped.
    /// Does nothing if `newest_from` is not past the end.
    pub fn open_gap(&mut self, newest_from: LineId) {
        if newest_from <= self.end {
            return;
        }
        match self.gap {
            Some(gap) => {
                self.chunks.truncate(gap.older);
                self.recount();
                self.open = None;
            }
            None => {
                if let Some(mut open) = self.open.take() {
                    self.push_back(open.seal());
                    self.may_be_unpacked = true;
                }
                self.gap = Some(Gap {
                    from: self.end,
                    older: self.chunks.len(),
                });
            }
        }
        self.end = newest_from;
    }

    /// Joins the older part and the newest part once the backward fill has
    /// reached it. False (nothing changes) while lines are still missing.
    pub fn close_gap(&mut self) -> bool {
        match self.gap {
            Some(gap) if gap.from == self.newest_front() => {
                self.gap = None;
                true
            }
            _ => false,
        }
    }

    /// The lines still missing between the two parts, if a gap is open.
    pub fn gap(&self) -> Option<Range<LineId>> {
        self.gap.map(|g| g.from..self.newest_front())
    }

    /// Replaces the tail (the screen's text) wholesale.
    pub fn set_tail(&mut self, first: LineId, text: &[u8]) {
        self.tail.first_line = first;
        self.tail.text.clear();
        self.tail.text.extend_from_slice(text);
    }

    /// The tail as last set.
    pub fn tail(&self) -> &Tail {
        &self.tail
    }

    /// The line ranges the copy holds.
    pub fn coverage(&self) -> Coverage {
        let newest = self.newest_front()..self.end;
        let older = match self.gap {
            None => newest.start..newest.start,
            Some(gap) => {
                let front = self.chunks.front().filter(|_| gap.older > 0);
                front.map_or(gap.from, |c| c.first_line)..gap.from
            }
        };
        Coverage { older, newest }
    }

    /// Sealed chunks, older part first. The open chunk is not one.
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// The `i`-th sealed chunk, older part first. Panics when out of range,
    /// like indexing.
    pub fn chunk(&self, i: usize) -> &Chunk {
        &self.chunks[i]
    }

    /// The newest part's first line is only partly there: pruning or the
    /// floor removed the start of a cut line.
    #[cfg(test)]
    pub fn starts_mid_line(&self) -> bool {
        match (self.chunks.get(self.older()), self.open.as_ref()) {
            (Some(c), _) => c.skip > 0,
            (None, Some(o)) => o.skip > 0,
            (None, None) => false,
        }
    }

    /// The open chunk's text, if any.
    pub fn open_view(&self) -> Option<OpenView<'_>> {
        self.open.as_ref().map(|o| OpenView {
            first_line: o.first_line,
            skip: o.skip,
            lines: o.lines,
            text: &o.text,
        })
    }

    /// Sealed chunks that sort before `(first_line, skip)`: chunks are
    /// ordered by that pair (a cut line's pieces share a first line).
    pub fn chunks_before(&self, first_line: LineId, skip: u32) -> usize {
        self.chunks
            .partition_point(|c| (c.first_line, c.skip) < (first_line, skip))
    }

    /// The first [`SEAM_HEAD`] plain bytes after sealed chunk `i`, when it
    /// continues: the next chunk's head, or the open chunk's start. `None`
    /// when `i` does not continue or nothing follows it.
    pub fn seam_after(&self, i: usize) -> Option<&[u8]> {
        if !self.chunk(i).continues {
            return None;
        }
        if i + 1 < self.chunks.len() {
            return self.chunk(i + 1).head();
        }
        let open = self.open.as_ref()?;
        Some(&open.text[..open.text.len().min(SEAM_HEAD)])
    }

    /// Plain bytes in the open chunk.
    pub fn open_bytes(&self) -> usize {
        self.open.as_ref().map_or(0, |o| o.text.len())
    }

    /// What the copy costs against the ceiling: every chunk's frame, its
    /// metadata and seam head, the open chunk's text, and the match sets as
    /// last charged.
    pub fn bytes(&self) -> usize {
        self.chunk_bytes + self.open_bytes() + self.matches_bytes
    }

    /// Sets what the match sets currently cost (a level, not an increment).
    pub fn charge_matches(&mut self, bytes: usize) {
        self.matches_bytes = bytes;
    }

    /// True when one more chunk of fill would not fit: the backward fill
    /// stops (and the progress shows "cannot complete"). Appends past the
    /// ceiling evict the oldest chunks instead.
    pub fn over_ceiling(&self) -> bool {
        self.bytes() + CHUNK_TARGET > self.ceiling
    }

    /// Lowest line id the copy may hold; raised by eviction and pruning.
    pub fn floor(&self) -> LineId {
        self.floor
    }

    /// Appends the text of lines `range` (inside one part) to `out`. Every
    /// chunk it touches is decoded; a failure is recorded on the chunk.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn read_lines(
        &mut self,
        range: Range<LineId>,
        codec: &mut dyn Codec,
        out: &mut Vec<u8>,
    ) -> Result<(), ReadError> {
        if range.is_empty() {
            return Ok(());
        }
        let held = |r: &Range<LineId>| range.start >= r.start && range.end <= r.end;
        let cov = self.coverage();
        let in_newest = held(&cov.newest);
        if !in_newest && (self.gap.is_none() || !held(&cov.older)) {
            return Err(ReadError::Uncovered);
        }
        let mut text = Vec::new();
        let mut base = None;
        for i in self.touching(&range) {
            base.get_or_insert(self.chunks[i].first_line);
            self.decode_at(i, codec, &mut text).map_err(|e| match e {
                DecodeError::Reread => ReadError::Reread,
                DecodeError::GivenUp => ReadError::GivenUp,
            })?;
        }
        if let Some(open) = self.open.as_ref().filter(|_| in_newest) {
            if open.first_line < range.end && open.first_line + u64::from(open.lines) > range.start
            {
                base.get_or_insert(open.first_line);
                text.extend_from_slice(&open.text);
            }
        }
        let base = base.ok_or(ReadError::Uncovered)?;
        let from = after_nth_line_end(&text, range.start.saturating_sub(base))
            .ok_or(ReadError::Uncovered)?;
        let to = after_nth_line_end(&text, range.end - base).ok_or(ReadError::Uncovered)?;
        out.extend_from_slice(&text[from..to]);
        Ok(())
    }

    /// Appends the plain text of sealed chunk `i` (see [`Store::chunk`]) to
    /// `out`. The first failure marks the chunk for a re-read
    /// ([`Store::pending_reread`]); after a re-read, the next gives it up.
    pub fn decode_chunk(
        &mut self,
        i: usize,
        codec: &mut dyn Codec,
        out: &mut Vec<u8>,
    ) -> Result<(), DecodeError> {
        self.decode_at(i, codec, out)
    }

    /// Breaks the compressed frame of sealed chunk `i`, so its next
    /// decode fails. False when the chunk is kept plain or does not exist.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn corrupt_frame(&mut self, i: usize) -> bool {
        match self.chunks.get_mut(i).map(|c| &mut c.frame) {
            Some(Frame::Packed(f)) if !f.is_empty() => {
                f[0] ^= 0xFF; // the frame magic: never decodes
                true
            }
            _ => false,
        }
    }

    /// The lines of the first chunk waiting for a re-read: read them from
    /// the terminal and [`Store::splice`] them over the same range.
    pub fn pending_reread(&self) -> Option<Range<LineId>> {
        self.chunks
            .iter()
            .find(|c| c.health == Health::Pending)
            .map(|c| c.first_line..c.span_end())
    }

    /// Lines in chunks that were given up; they leave the progress's
    /// backlog and are never found by a search.
    pub fn given_up_lines(&self) -> u64 {
        self.chunks
            .iter()
            .filter(|c| c.health == Health::GivenUp)
            .map(|c| u64::from(c.lines))
            .sum()
    }

    /// Chunks in the older part: before the gap.
    fn older(&self) -> usize {
        self.gap.map_or(0, |g| g.older)
    }

    /// First line of the newest part: its first chunk, else its open chunk,
    /// else where it ends.
    fn newest_front(&self) -> LineId {
        match (self.chunks.get(self.older()), self.open.as_ref()) {
            (Some(c), _) => c.first_line,
            (None, Some(o)) => o.first_line,
            (None, None) => self.end,
        }
    }

    fn push_back(&mut self, chunk: Chunk) {
        self.chunk_bytes += chunk.cost();
        self.chunks.push_back(chunk);
    }

    /// Removes the first chunk. Its successor no longer follows a chunk, so
    /// the seam head is useless.
    fn pop_front(&mut self) -> Option<Chunk> {
        let chunk = self.chunks.pop_front()?;
        self.chunk_bytes -= chunk.cost();
        if let Some(gap) = self.gap.as_mut().filter(|g| g.older > 0) {
            gap.older -= 1;
        }
        if let Some(head) = self.chunks.front_mut().and_then(|next| next.head.take()) {
            self.chunk_bytes -= head.len();
        }
        Some(chunk)
    }

    fn pop_back(&mut self) -> Option<Chunk> {
        let chunk = self.chunks.pop_back()?;
        self.chunk_bytes -= chunk.cost();
        Some(chunk)
    }

    fn recount(&mut self) {
        self.chunk_bytes = self.chunks.iter().map(Chunk::cost).sum();
    }

    /// Chunk indices whose lines intersect `range`.
    fn touching(&self, range: &Range<LineId>) -> Range<usize> {
        let lo = self.chunks.partition_point(|c| c.span_end() <= range.start);
        let hi = self.chunks.partition_point(|c| c.first_line < range.end);
        lo..hi.max(lo)
    }

    /// Decodes chunk `i` onto `out`, recording a failure on the chunk.
    fn decode_at(
        &mut self,
        i: usize,
        codec: &mut dyn Codec,
        out: &mut Vec<u8>,
    ) -> Result<(), DecodeError> {
        let chunk = &mut self.chunks[i];
        if chunk.health == Health::GivenUp {
            return Err(DecodeError::GivenUp);
        }
        if decode_plain(chunk, codec, out).is_ok() {
            return Ok(());
        }
        if chunk.reread {
            chunk.health = Health::GivenUp;
            Err(DecodeError::GivenUp)
        } else {
            chunk.health = Health::Pending;
            Err(DecodeError::Reread)
        }
    }

    /// Seals the open chunk as it is (packed), so edits see only chunks.
    fn seal_open(&mut self, codec: &mut dyn Codec) {
        if let Some(mut open) = self.open.take() {
            let sealed = vec![open.seal()];
            for chunk in self.pack_all(sealed, codec) {
                self.push_back(chunk);
            }
        }
    }

    /// Compresses each chunk, leaving it plain (and flagged for a retry at
    /// the next seal) if the codec cannot.
    fn pack_all(&mut self, chunks: Vec<Chunk>, codec: &mut dyn Codec) -> Vec<Chunk> {
        chunks
            .into_iter()
            .map(|mut c| {
                if !pack(&mut self.scratch, &mut c, codec) {
                    self.may_be_unpacked = true;
                }
                c
            })
            .collect()
    }

    /// Tries again to compress chunks left plain; stops at the first failure.
    fn retry_unpacked(&mut self, codec: &mut dyn Codec) {
        if !self.may_be_unpacked {
            return;
        }
        let scratch = &mut self.scratch;
        let mut all_packed = true;
        for chunk in self.chunks.iter_mut() {
            if matches!(chunk.frame, Frame::Plain(_)) && all_packed {
                all_packed = pack(scratch, chunk, codec);
            }
        }
        self.recount();
        self.may_be_unpacked = !all_packed;
    }

    /// Drops the oldest sealed chunks until the copy fits, raising the floor.
    fn evict(&mut self) {
        while self.bytes() > self.ceiling && self.pop_front().is_some() {
            self.floor = self.floor.max(self.coverage().older.start);
        }
    }

    /// Checks the structural invariants (tests only).
    #[cfg(test)]
    fn check(&self) {
        let sum: usize = self.chunks.iter().map(Chunk::cost).sum();
        assert_eq!(self.chunk_bytes, sum, "chunk bytes");
        let cov = self.coverage();
        let older = self.older();
        assert!(older <= self.chunks.len());
        let mut parts = vec![(
            older..self.chunks.len(),
            cov.newest.clone(),
            self.open.as_ref(),
        )];
        match self.gap {
            Some(_) => parts.push((0..older, cov.older.clone(), None)),
            None => assert_eq!(older, 0),
        }
        assert!(
            cov.older.end <= cov.newest.start,
            "the parts do not overlap"
        );
        for (chunks, range, open) in parts {
            let mut next = range.start;
            let mut prev: Option<&Chunk> = None;
            for c in self.chunks.range(chunks) {
                assert_eq!(c.first_line, next, "chunks are contiguous");
                if let Some(p) = prev {
                    assert_eq!(c.skip > 0, p.continues, "skip follows continues");
                }
                next += u64::from(c.lines);
                prev = Some(c);
            }
            if let Some(o) = open {
                assert_eq!(o.first_line, next, "open follows the chunks");
                assert_eq!(o.lines as usize, memchr_iter(b'\n', &o.text).count());
                next += u64::from(o.lines);
            }
            assert_eq!(next, range.end, "lines match the range");
        }
    }
}

/// `text` is empty or ends with a line end.
fn whole_lines(text: &[u8]) -> Result<(), Rejected> {
    match text.last() {
        None | Some(b'\n') => Ok(()),
        Some(_) => Err(Rejected::PartialLine),
    }
}

/// Compresses a plain chunk in place; false (chunk unchanged) on failure.
fn pack(scratch: &mut Vec<u8>, chunk: &mut Chunk, codec: &mut dyn Codec) -> bool {
    let Frame::Plain(plain) = &chunk.frame else {
        return true;
    };
    scratch.clear();
    if codec.compress(plain, scratch).is_err() {
        return false;
    }
    chunk.frame = Frame::Packed(scratch.as_slice().into());
    true
}

#[cfg(test)]
mod tests;
