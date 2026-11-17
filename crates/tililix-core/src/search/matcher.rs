//! Finding a needle in the copy, chunk by chunk, newest first.
//!
//! The copy is already lowercased, and so is the needle (the caller's
//! job); overlapping matches are reported, as in Ghostty: after a hit at
//! `p` the next search starts at `p + 1`. No needle holds `\n`, so a match
//! never crosses a line end; the only seams are inside a line cut across
//! chunks, bridged with the next chunk's kept head. Matches are named by
//! [`Key`]: line id and byte in line, counted while scanning.
//!
//! A scan is one thread in short steps ([`scan_step`]): a step decodes a
//! few chunks, returns the matches it found (all older than any earlier
//! step's) and the lines it covered, and can be stopped between chunks.

use memchr::{memchr_iter, memmem};

use super::store::{Codec, DecodeError, LineId, Store, Tail};
use super::MAX_NEEDLE_BYTES;

/// Decoded bytes a step aims to cover before returning (about 2 ms at
/// zstd's measured decode and memmem speeds).
pub const STEP_BYTES: usize = 2 * 1024 * 1024;

/// A match: the line holding its start and the byte in that line. Totally
/// ordered: older matches sort first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub line: LineId,
    pub byte: u32,
}

/// A lowercased needle and its forward finder (`memmem`, SIMD).
pub struct Scanner {
    finder: memmem::Finder<'static>,
    len: usize,
}

impl Scanner {
    /// `None` if the needle is empty, longer than [`MAX_NEEDLE_BYTES`] (the
    /// seam window is sized for it) or holds a line end.
    pub fn new(needle_lc: &[u8]) -> Option<Self> {
        if needle_lc.is_empty() || needle_lc.len() > MAX_NEEDLE_BYTES || needle_lc.contains(&b'\n')
        {
            return None;
        }
        Some(Scanner {
            finder: memmem::Finder::new(needle_lc).into_owned(),
            len: needle_lc.len(),
        })
    }
}

/// Where a decoded chunk sits in the copy (see the store's chunk fields).
#[derive(Debug, Clone, Copy)]
pub struct ChunkBase {
    pub first_line: LineId,
    /// Bytes of its first line that lie in earlier chunks.
    pub skip: u32,
    /// Its last line goes on in the next chunk.
    pub continues: bool,
}

/// How many history matches a scan still wants. Chunks are scanned newest
/// first and keep their newest matches, so the total is exactly the newest
/// `cap`.
#[derive(Debug, Clone)]
pub struct ScanBudget {
    room: usize,
    capped: bool,
}

impl ScanBudget {
    /// Wants at most `cap` matches.
    pub fn new(cap: usize) -> Self {
        ScanBudget {
            room: cap,
            capped: false,
        }
    }

    /// An older match exists that the cap left out ("+" on the counter).
    /// Not set by finding exactly `cap` matches and nothing older.
    pub fn capped(&self) -> bool {
        self.capped
    }
}

/// Matches starting at the byte offsets of `hay`, overlapping, ascending.
fn overlapping(finder: &memmem::Finder<'_>, hay: &[u8], mut hit: impl FnMut(usize)) {
    let mut at = 0;
    while at < hay.len() {
        let Some(p) = finder.find(&hay[at..]) else {
            break;
        };
        hit(at + p);
        at += p + 1;
    }
}

/// Offsets in `decoded` of matches that start in its last `n - 1` bytes and
/// end in `seam` (the next chunk's head). They cannot lie inside `decoded`,
/// so none is found twice.
fn seam_hits(s: &Scanner, decoded: &[u8], seam: &[u8]) -> Vec<usize> {
    let tail = decoded.len().min(s.len - 1);
    let head = seam.len().min(s.len - 1);
    if tail == 0 || head == 0 {
        return Vec::new();
    }
    let mut window = Vec::with_capacity(tail + head);
    window.extend_from_slice(&decoded[decoded.len() - tail..]);
    window.extend_from_slice(&seam[..head]);
    let mut hits = Vec::new();
    overlapping(&s.finder, &window, |p| {
        if p < tail {
            hits.push(decoded.len() - tail + p);
        }
    });
    hits
}

/// Appends to `out` (ascending) the keys of the newest matches in one
/// decoded chunk, as many as the budget wants. `seam_in` is the plain start
/// of the next chunk, given when `base.continues`: matches across the cut
/// are found here, never in the next chunk. Past the budget the oldest
/// matches of the chunk are dropped and the budget is marked capped; with
/// no room left, the first match found only marks it capped.
pub fn scan_chunk(
    s: &Scanner,
    decoded: &[u8],
    base: ChunkBase,
    seam_in: Option<&[u8]>,
    budget: &mut ScanBudget,
    out: &mut Vec<Key>,
) {
    let seam = match (base.continues, seam_in) {
        (true, Some(seam)) => seam_hits(s, decoded, seam),
        _ => Vec::new(),
    };
    let room = budget.room;
    if room == 0 {
        budget.capped |= !seam.is_empty() || s.finder.find(decoded).is_some();
        return;
    }
    // A chunk of `aa…` has ~512K matches: keep a rolling window of the newest.
    let trim_at = room.saturating_mul(2).max(64);
    let mut found: Vec<usize> = Vec::new();
    let mut dropped = false;
    overlapping(&s.finder, decoded, |p| {
        found.push(p);
        if found.len() >= trim_at {
            found.drain(..found.len() - room);
            dropped = true;
        }
    });
    found.extend(seam);
    if found.len() > room {
        found.drain(..found.len() - room);
        dropped = true;
    }
    budget.capped |= dropped;
    budget.room -= found.len();

    let (mut line, mut line_start, mut pos) = (base.first_line, None, 0usize);
    for p in found {
        for nl in memchr_iter(b'\n', &decoded[pos..p]) {
            line += 1;
            line_start = Some(pos + nl + 1);
        }
        pos = p;
        let byte = match line_start {
            Some(start) => p - start,
            None => base.skip as usize + p,
        };
        out.push(Key {
            line,
            byte: u32::try_from(byte).unwrap_or(u32::MAX),
        });
    }
}

/// Appends to `out` (ascending) every match in the tail, keyed by the
/// tail's own line ids. The tail is never capped.
pub fn scan_tail(s: &Scanner, tail: &Tail, out: &mut Vec<Key>) {
    let base = ChunkBase {
        first_line: tail.first_line,
        skip: 0,
        continues: false,
    };
    scan_chunk(
        s,
        &tail.text,
        base,
        None,
        &mut ScanBudget::new(usize::MAX),
        out,
    );
}

/// Where a newest-first scan of the store has got to. Positions are chunk
/// keys (first line, skip), not indices, so edits between steps do not
/// confuse it.
#[derive(Debug, Clone)]
pub struct ScanCursor {
    until: (LineId, u32),
    open_done: bool,
    done: bool,
}

impl ScanCursor {
    /// Starts before the newest text.
    pub fn new() -> Self {
        ScanCursor {
            until: (LineId::MAX, u32::MAX),
            open_done: false,
            done: false,
        }
    }
}

impl ScanCursor {
    /// True once a step has run: from then on the scan has seen the newest
    /// text, so text added at the end later must be matched by the caller.
    pub fn started(&self) -> bool {
        self.open_done
    }

    /// Every chunk is scanned (or the cap was reached).
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Key `(first line, skip)` of the oldest chunk scanned so far; `None`
    /// before the first one. Everything from its first line up is scanned.
    pub fn reached(&self) -> Option<(LineId, u32)> {
        (self.until != (LineId::MAX, u32::MAX)).then_some(self.until)
    }
}

impl Default for ScanCursor {
    fn default() -> Self {
        Self::new()
    }
}

/// Why a step returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Its byte budget is spent; call again.
    More,
    /// Everything is scanned, or the cap was reached.
    Done,
    /// `live()` said no; call again to resume.
    Stopped,
    /// A chunk failed to decode and needs a re-read (see the store); call
    /// again after splicing it. A given-up chunk is skipped, not reported.
    Blocked(DecodeError),
}

/// What one step did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepResult {
    pub step: Step,
    /// Lines of the chunks scanned in this step, for the progress tracker.
    /// A chunk cut short by the cap counts whole.
    pub lines: u64,
}

/// Scans the open chunk, then sealed chunks newest first, until about
/// `step_bytes` decoded bytes are done (at least one chunk). `live` is
/// asked before each chunk. Appends the step's matches to `out`, ascending,
/// all older than those of earlier steps. `scratch` is the reused decode
/// buffer. The tail is scanned separately ([`scan_tail`]).
#[allow(clippy::too_many_arguments)]
pub fn scan_step(
    s: &Scanner,
    store: &mut Store,
    codec: &mut dyn Codec,
    cursor: &mut ScanCursor,
    budget: &mut ScanBudget,
    step_bytes: usize,
    live: &mut dyn FnMut() -> bool,
    scratch: &mut Vec<u8>,
    out: &mut Vec<Key>,
) -> StepResult {
    let mut groups: Vec<Vec<Key>> = Vec::new();
    let (mut lines, mut spent) = (0u64, 0usize);
    let step = loop {
        if cursor.done {
            break Step::Done;
        }
        if !live() {
            break Step::Stopped;
        }
        if spent >= step_bytes && !groups.is_empty() {
            break Step::More;
        }
        let mut keys = Vec::new();
        if !cursor.open_done {
            cursor.open_done = true;
            if let Some(open) = store.open_view() {
                let base = ChunkBase {
                    first_line: open.first_line,
                    skip: open.skip,
                    continues: false,
                };
                scan_chunk(s, open.text, base, None, budget, &mut keys);
                cursor.until = (open.first_line, open.skip);
                lines += u64::from(open.lines);
                spent += open.text.len();
                groups.push(keys);
            }
        } else {
            let Some(i) = store
                .chunks_before(cursor.until.0, cursor.until.1)
                .checked_sub(1)
            else {
                cursor.done = true;
                continue;
            };
            let chunk = store.chunk(i);
            let key = (chunk.first_line(), chunk.skip());
            let base = ChunkBase {
                first_line: key.0,
                skip: key.1,
                continues: chunk.continues(),
            };
            let chunk_lines = u64::from(chunk.lines());
            scratch.clear();
            match store.decode_chunk(i, codec, scratch) {
                Ok(()) => {}
                Err(DecodeError::GivenUp) => {
                    cursor.until = key;
                    continue;
                }
                Err(e) => break Step::Blocked(e),
            }
            scan_chunk(s, scratch, base, store.seam_after(i), budget, &mut keys);
            cursor.until = key;
            lines += chunk_lines;
            spent += scratch.len();
            groups.push(keys);
        }
        if budget.capped {
            cursor.done = true;
        }
    };
    out.extend(groups.into_iter().rev().flatten());
    StepResult { step, lines }
}

#[cfg(test)]
mod tests;
