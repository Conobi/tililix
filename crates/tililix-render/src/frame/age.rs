//! Cell age: when and how each cell's character appeared, for Tililix shaders. Pure
//! bookkeeping (no GL, no clock, no I/O), driven once per repack by `CellGrid`.
//!
//! Births live in the grid's texels: word 3 is the birth in cell-clock ms (0 = unknown) and
//! bits 29–31 of word 2 hold the cause − 1. Births follow characters, never colours, and a
//! birth is only ever carried between equal keys: row ids and shift votes are hints that can
//! cost a birth or a search, never carry one across different characters.

use std::cmp::Reverse;
use std::collections::hash_map::RandomState;
use std::collections::{BinaryHeap, HashMap};
use std::hash::{BuildHasher, BuildHasherDefault, Hasher};

use tililix_vt::{Cell, CellFlags};

use super::grid::GRID_TEXEL_BYTES as TEXEL;
use crate::types::{CauseSet, CellCause};

/// Differing cells that send a row with an id-matched shift to the search: fewer are in-place
/// edits (a typed word, a clock), which the id's shift already explains.
pub const SEARCH_MIN: usize = 8;
/// Shortest run of cells that carries births under a second shift (one side of a split): a
/// shorter one is too likely to match by chance.
pub const SPAN_MIN: usize = 8;
/// Carried non-blank cells a run needs: a lone character in blanks is no evidence.
pub const RUN_EQUAL_MIN: usize = 2;
/// Columns per chunk, the unit of shift votes; a grid narrower than one chunk never votes.
pub const CHUNK: usize = 8;
/// Non-blank cells a chunk needs to vote: `}`, `~`, `fi` are too common to be evidence.
pub const CHUNK_NON_BLANK_MIN: usize = 3;
/// Most-voted non-zero shifts tried per frame; 0 and the user-scroll shift come on top
/// (k ≤ 5), which bounds the key compares of a searched cell.
pub const VOTED: usize = 3;
/// A key-path write this recent (ms) before the frame opens the typed path: covers the
/// program's echo after the key.
pub const TYPED_WINDOW_MS: i64 = 250;
/// Longest typed path, in row-major cells: further cursor jumps are not typing.
pub const TYPED_PATH_MAX: usize = 32;
/// Entries of the typed list: the length of the shader's `tililixTypedCells` array.
pub const TYPED_LIST_LEN: usize = 16;
/// A sweep clears births at least this old (ms): a quarter of the 2³² ms cell clock, so every
/// kept birth stays under half a period old and its wrapping age is exact.
pub const RETIRE_MS: u32 = 1 << 30;
/// First bit of the stored cause in texel word 2, above the flag byte's used bits.
pub const CAUSE_SHIFT: u32 = 29;
/// Width of the stored cause: cause − 1 for the five causes (0–4); 5–7 read as unknown.
pub const CAUSE_BITS: u32 = 3;
/// Key bit of a wide character's first half (above every code point).
pub const KEY_WIDE: u32 = 1 << 21;
/// Key of a wide character's second half.
pub const KEY_SPACER: u32 = 1 << 22;
/// Key of a spacer head: the last column of a row whose wide character wrapped to the next
/// row. A spacer for alignment, but with no first half on its left to copy.
pub const KEY_SPACER_HEAD: u32 = KEY_SPACER | 1;
/// Key tag of a grapheme cluster; the low 31 bits hash its code points.
pub const KEY_GRAPHEME: u32 = 1 << 31;

/// The cell's character as a 32-bit key: its code point (plus `KEY_WIDE` for a wide first
/// half), `KEY_SPACER` for a wide second half (`KEY_SPACER_HEAD` for a spacer head), or `KEY_GRAPHEME` plus a 31-bit FNV-1a hash
/// of every code point and the wide flag. Read from the cell itself, so concealment and
/// redaction never change it; 0 and 32 are the blank characters.
pub fn cell_key(cell: &Cell) -> u32 {
    if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER_HEAD) {
        return KEY_SPACER_HEAD;
    }
    if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
        return KEY_SPACER;
    }
    let wide = cell.flags.contains(CellFlags::WIDE_CHAR);
    match &cell.extra {
        Some(extra) if cell.flags.contains(CellFlags::HAS_EXTRA) => {
            let hash = extra
                .iter()
                .flat_map(|&c| u32::from(c).to_le_bytes())
                .chain([u8::from(wide)])
                .fold(0x811c_9dc5_u32, |h, b| {
                    (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
                });
            KEY_GRAPHEME | (hash & !KEY_GRAPHEME)
        }
        _ if wide => u32::from(cell.c) | KEY_WIDE,
        _ => u32::from(cell.c),
    }
}

/// The cell clock: `at_us` in ms, wrapping at 2³², with 0 read as 1 (a birth of 0 means
/// unknown).
pub fn cell_clock_ms(at_us: i64) -> u32 {
    (at_us.div_euclid(1000) as u32).max(1)
}

/// Gtk-known inputs of one frame. Instants are monotonic µs (`glib::monotonic_time`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AgeClock {
    /// This frame's instant; `CellAge::begin` raises one earlier than the previous frame's.
    pub now_us: i64,
    /// The last key-path write to the PTY (key press, key repeat, IME commit); never a paste.
    pub typed_key_us: Option<i64>,
    /// Tililix's paste window is open at this frame.
    pub paste_open: bool,
    /// Bumped once per real viewport move: a change since the last frame means the user scrolled.
    pub viewport_moves: u64,
    /// That move's shift when known: new viewport offset − old offset (negative = toward
    /// history), so new row r shows old row r + delta.
    pub scroll_delta: Option<i32>,
}

/// The cursor as the typed path reads it: its cell, and whether it has a pending wrap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AgeCursor {
    pub row: usize,
    pub col: usize,
    /// The last print filled the last column: the cursor stays on that cell, but the next
    /// character goes after it.
    pub pending_wrap: bool,
}

impl AgeCursor {
    /// Where the next character goes, row-major: the cursor cell, or the one after it with
    /// a pending wrap (column `cols` stands for the next row's first cell).
    fn next_cell(self) -> (usize, usize) {
        (self.row, self.col + usize::from(self.pending_wrap))
    }
}

/// What the grid must pack this frame besides its own dirty rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FramePlan {
    /// A reveal frame (first frame, size or screen change): every row.
    pub pack_all: bool,
    /// A sweep frame: the rows holding births the sweep may clear, ascending.
    pub rows: Vec<usize>,
}

/// Work one frame did, checked against the cost bounds (hostile output stays linear).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AgeWork {
    pub rewritten_cells: usize,
    pub copied_cells: usize,
    pub searched_rows: usize,
    pub searched_cells: usize,
    /// k = |C| on a searched frame, else 0.
    pub candidates: usize,
    pub key_compares: usize,
    pub chunk_hashes: usize,
    pub map_inserts: usize,
}

impl AgeWork {
    /// The cost bounds for a grid of `cells` cells: k ≤ 5, key compares ≤ rewritten × (1 + k),
    /// chunk hashes ≤ cells/8 + searched/8, map inserts ≤ cells/8, copies ≤ rewritten.
    pub fn within_bounds(&self, cells: usize) -> bool {
        self.candidates <= VOTED + 2
            && self.key_compares <= self.rewritten_cells * (1 + self.candidates)
            && self.chunk_hashes <= cells / CHUNK + self.searched_cells / CHUNK
            && self.map_inserts <= cells / CHUNK
            && self.copied_cells <= self.rewritten_cells
    }
}

/// A typed cell of the typed list: its viewport position and birth (cell-clock ms).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TypedCell {
    pub col: u32,
    pub row: u32,
    pub birth_ms: u32,
}

/// The youngest visible typed cells, at most `TYPED_LIST_LEN`, newest first (birth
/// descending, then row, then column descending). Never holds pasted cells or spacers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TypedList {
    cells: [TypedCell; TYPED_LIST_LEN],
    len: usize,
}

impl TypedList {
    /// The valid entries.
    pub fn as_slice(&self) -> &[TypedCell] {
        &self.cells[..self.len]
    }

    /// Entries held, at most `TYPED_LIST_LEN`.
    pub fn len(&self) -> usize {
        self.len
    }

    /// No typed cell is visible.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Appends `cell` unless the list is full.
    fn push(&mut self, cell: TypedCell) {
        if let Some(slot) = self.cells.get_mut(self.len) {
            *slot = cell;
            self.len += 1;
        }
    }
}

/// What one frame of bookkeeping reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameAges {
    /// Causes stamped on cells born this frame (carried causes are not reported).
    pub births: CauseSet,
    pub typed: TypedList,
    pub work: AgeWork,
}

/// The stored cause's bits in texel word 2.
const CAUSE_MASK: u32 = ((1 << CAUSE_BITS) - 1) << CAUSE_SHIFT;
/// Flag 16 (scheme background) of texel word 2's flag byte.
const SCHEME_BACKGROUND: u32 = 16 << 24;
/// Clock gaps (µs) that sweep: clear births at least `RETIRE_MS` old, or every birth.
const SWEEP_OLD_US: i64 = RETIRE_MS as i64 * 1000;
const SWEEP_ALL_US: i64 = 2 * SWEEP_OLD_US;

/// Why every row is stamped afresh this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reveal {
    /// The state's first frame: every birth unknown.
    Unknown,
    /// The size or the screen changed: every non-blank cell is born now as swap.
    Swap,
}

/// What this frame's clock sweep clears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sweep {
    None,
    /// Births at least `RETIRE_MS` old.
    Old,
    /// Every birth.
    All,
}

/// One frame's facts, fixed by `begin`.
#[derive(Debug, Clone, Copy)]
struct Frame {
    clock: AgeClock,
    now_ms: u32,
    /// This frame's instant in ms, unwrapped.
    now_abs_ms: i64,
    reveal: Option<Reveal>,
    sweep: Sweep,
    /// The viewport moved since the last frame.
    scrolled: bool,
    /// The old and new cursors' next cells (`AgeCursor::next_cell`).
    old_cursor: Option<(usize, usize)>,
    cursor: Option<(usize, usize)>,
}

/// How a rewritten row lines up with the old frame: new row r shows old row r + shift.
#[derive(Debug, Clone, Copy, Default)]
struct RowAlign {
    rewritten: bool,
    d0: i32,
    from_id: bool,
    fast: bool,
    /// d₀ on the fast path, else d*; None when no shift explains the row.
    shift: Option<i32>,
    /// Bit i: a qualifying run under candidate i.
    runs: u8,
}

/// An old cell, read from scratch (its row was rewritten this frame) or the live buffers.
#[derive(Debug, Clone, Copy)]
struct OldCell {
    key: u32,
    text: u32,
    back: u32,
    birth: u32,
}

impl OldCell {
    /// The old cell held in `texel` with key `key`.
    fn at(texel: &[u8; TEXEL], key: u32) -> Self {
        Self {
            key,
            text: texel_word(texel, 1),
            back: texel_word(texel, 2),
            birth: texel_word(texel, 3),
        }
    }
}

/// One row's youngest typed cells (spacers excluded), `(birth, column)`, youngest first,
/// then later columns: the row's share of every typed list until it is stamped again. Ages
/// keep their order between frames (every kept birth is under half a clock period old), so
/// an unstamped row's entries stay valid.
#[derive(Debug, Clone, Copy, Default)]
struct RowTyped {
    cells: [(u32, u32); TYPED_LIST_LEN],
    len: usize,
}

/// A row's next entry in the typed-list merge: ((age, row reversed, column reversed), row,
/// index in the row's list), smallest first.
type TypedHead = Reverse<((u32, Reverse<usize>, Reverse<u32>), usize, usize)>;

/// What a cell is for alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Key 0 or 32, no extras, scheme background: nothing to animate, birth 0.
    Blank,
    /// A wide character's second half or a spacer head: neither blank nor non-blank; a
    /// second half copies its first half, a head is never born.
    Spacer,
    Text,
}

/// One pane's cell-age state between frames, plus the frame being built. Dropping it forgets
/// every birth (ages off, pane hidden, context lost): the next frame is all unknown.
#[derive(Debug, Default)]
pub struct CellAge {
    /// (cols, rows) of the last frame; None before the first.
    size: Option<(usize, usize)>,
    alt_screen: bool,
    /// The last frame's cursor next cell.
    cursor: Option<(usize, usize)>,
    viewport_moves: u64,
    last_sweep_us: i64,
    /// The last frame's instant, after clamping.
    last_now_us: i64,
    /// The previous frame's row ids; this frame's after `end`.
    old_ids: Vec<[u64; 2]>,
    ids: Vec<[u64; 2]>,
    /// Per row: its youngest typed cells, so the typed list never rescans the screen.
    typed_rows: Vec<RowTyped>,
    /// Scratch of `note_row`: the row's typed cells as `typed_entry` keys.
    row_typed: Vec<u64>,
    /// Scratch of `collect_typed`: its heap's storage.
    typed_heads: Vec<TypedHead>,
    /// Per row: its earliest birth in unwrapped cell-clock ms; `i64::MAX` = none.
    oldest_ms: Vec<i64>,
    typed: TypedList,
    typed_dirty: bool,
    frame: Option<Frame>,
    rows: Vec<RowAlign>,
    /// Per row: old texels and keys copied to scratch this frame.
    saved: Vec<bool>,
    scratch_texels: Vec<u8>,
    scratch_keys: Vec<u32>,
    /// Per cell of a fast-path row: carried under d₀.
    eq0: Vec<bool>,
    /// Per cell of a searched row: bit i = carried under candidate i.
    cand_eq: Vec<u8>,
    /// Per cell of a searched row: the run shift that carries it. Only searched rows are
    /// written and read, so `begin` never resets it (no per-frame O(cells) clear).
    run_shift: Vec<Option<i32>>,
    /// Per column of the row being searched: bit i = equal or blank in both under candidate i.
    run_ok: Vec<u8>,
    /// Per column of the row being searched: the best run covering it (length, candidate).
    run_best: Vec<Option<(usize, usize)>>,
    candidates: Vec<i32>,
    /// Old id → its row, None when several old rows hold it; built on first need, its
    /// allocation kept across frames.
    id_rows: HashMap<[u64; 2], Option<usize>>,
    id_rows_built: bool,
    /// Votes per shift Δ, at index Δ + rows (every voted shift maps a row onto the grid).
    votes: Vec<u32>,
    /// Old voting chunk (its `ChunkSeed` hash) → its row, None when several hold it; its
    /// allocation kept across frames.
    chunks: HashMap<u64, Option<u32>, BuildHasherDefault<PassThrough>>,
    seed: ChunkSeed,
    out: Vec<(u32, u32)>,
    births: CauseSet,
    work: AgeWork,
    /// Per cell: the old cell its carried birth came from, kept only when a test asks
    /// (ground-truth tests check every carry; measurements leave it off).
    #[cfg(test)]
    sources: Option<Vec<Option<usize>>>,
}

impl CellAge {
    /// Starts a frame on a `cols × rows` grid: `ids` are the snapshot's row ids, `cursor` the
    /// cursor when on screen. Decides a reveal (the state's first frame: unknown; a
    /// size or screen change: swap) and the clock sweep, and lists what the grid must pack
    /// besides its own dirty rows. An empty grid drops the state. Pre: `ids.len() == rows`.
    /// A `clock.now_us` earlier than the previous frame's counts as the previous frame's.
    pub fn begin(
        &mut self,
        ids: &[[u64; 2]],
        cols: usize,
        rows: usize,
        alt_screen: bool,
        cursor: Option<AgeCursor>,
        clock: AgeClock,
    ) -> FramePlan {
        let cursor = cursor.map(AgeCursor::next_cell);
        if cols == 0 || rows == 0 {
            *self = Self::default();
            return FramePlan::default();
        }
        let first = self.size.is_none();
        // A frame instant earlier than the last one (a lagging frame clock) counts as the
        // last: births never go back in time.
        let clock = match first {
            true => clock,
            false => AgeClock {
                now_us: clock.now_us.max(self.last_now_us),
                ..clock
            },
        };
        self.last_now_us = clock.now_us;
        let reveal = if first {
            Some(Reveal::Unknown)
        } else if self.size != Some((cols, rows)) || self.alt_screen != alt_screen {
            Some(Reveal::Swap)
        } else {
            None
        };
        if first {
            self.last_sweep_us = clock.now_us;
        }
        let gap = clock.now_us.saturating_sub(self.last_sweep_us);
        let sweep = if gap >= SWEEP_ALL_US {
            Sweep::All
        } else if gap >= SWEEP_OLD_US {
            Sweep::Old
        } else {
            Sweep::None
        };
        if sweep != Sweep::None {
            self.last_sweep_us = clock.now_us;
        }
        let frame = Frame {
            clock,
            now_ms: cell_clock_ms(clock.now_us),
            now_abs_ms: clock.now_us.div_euclid(1000),
            reveal,
            sweep,
            scrolled: !first && clock.viewport_moves != self.viewport_moves,
            old_cursor: if reveal.is_some() { None } else { self.cursor },
            cursor,
        };
        let cells = cols * rows;
        if reveal.is_some() {
            self.old_ids.clear();
            self.typed_rows = vec![RowTyped::default(); rows];
            self.oldest_ms = vec![i64::MAX; rows];
            self.typed_dirty = true;
        }
        self.ids.clear();
        self.ids.extend(ids.iter().take(rows));
        self.ids.resize(rows, [0, 0]);
        self.rows.clear();
        self.rows.resize(rows, RowAlign::default());
        self.saved.clear();
        self.saved.resize(rows, false);
        self.scratch_texels.resize(cells * TEXEL, 0);
        self.scratch_keys.resize(cells, 0);
        self.eq0.resize(cells, false);
        self.cand_eq.resize(cells, 0);
        self.run_shift.resize(cells, None);
        self.candidates.clear();
        self.id_rows_built = false;
        self.votes.clear();
        self.votes.resize(2 * rows, 0);
        self.births = CauseSet::EMPTY;
        self.work = AgeWork::default();
        #[cfg(test)]
        if let Some(sources) = self.sources.as_mut() {
            sources.clear();
            sources.resize(cells, None);
        }
        self.size = Some((cols, rows));
        self.alt_screen = alt_screen;
        self.cursor = cursor;
        self.viewport_moves = clock.viewport_moves;
        self.frame = Some(frame);
        FramePlan {
            pack_all: reveal.is_some(),
            rows: self.swept_rows(&frame),
        }
    }

    /// Copies row `row`'s old texels and keys to scratch, just before the grid packs it
    /// (`texels`, `keys`: the grid's whole live buffers). Every packed row goes through
    /// here, then `align_row`, top to bottom. Reveal frames copy nothing.
    pub fn save_old_row(&mut self, row: usize, texels: &[u8], keys: &[u32]) {
        let (Some(frame), Some((cols, rows))) = (self.frame, self.size) else {
            return;
        };
        if row >= rows {
            return;
        }
        self.rows[row].rewritten = true;
        self.work.rewritten_cells += cols;
        if frame.reveal.is_some() {
            return;
        }
        let cells = row * cols..(row + 1) * cols;
        let bytes = cells.start * TEXEL..cells.end * TEXEL;
        if let (Some(t), Some(k)) = (texels.get(bytes.clone()), keys.get(cells.clone())) {
            self.scratch_texels[bytes].copy_from_slice(t);
            self.scratch_keys[cells].copy_from_slice(k);
            self.saved[row] = true;
            self.work.copied_cells += cols;
        }
    }

    /// Lines row `row` up just after the grid packed it (whole live buffers): its id shift
    /// d₀, and whether the fast path keeps it — D, the cells non-blank in either frame whose
    /// characters differ under d₀, is 0 or under `SEARCH_MIN` (d₀ from a matched id) or
    /// under min(`SEARCH_MIN`, ⌈N/2⌉) (no id). Searching waits for `stamp`.
    pub fn align_row(&mut self, row: usize, texels: &[u8], keys: &[u32]) {
        let (Some(frame), Some((cols, rows))) = (self.frame, self.size) else {
            return;
        };
        if frame.reveal.is_some() || row >= rows {
            return;
        }
        let id = self.ids[row];
        let (d0, from_id) = if id == [0, 0] {
            (0, false)
        } else if self.old_ids.get(row) == Some(&id) {
            (0, true)
        } else {
            match self.id_row(id) {
                Some(old) => (old as i32 - row as i32, true),
                None => (0, false),
            }
        };
        // Field borrows (not `old_buffers`), so `eq0` can be written below.
        let old = self.old_row(row, d0).and_then(|o| {
            let (texels, keys) = if self.saved.get(o) == Some(&true) {
                (&self.scratch_texels[..], &self.scratch_keys[..])
            } else {
                (texels, keys)
            };
            Some((
                row_texels(texels, o, cols)?,
                keys.get(o * cols..(o + 1) * cols)?,
            ))
        });
        let new = row_texels(texels, row, cols).zip(keys.get(row * cols..(row + 1) * cols));
        let Some((new_texels, new_keys)) = new else {
            return;
        };
        let (mut non_blank, mut differ, mut compares) = (0, 0, 0);
        let eq0 = &mut self.eq0[row * cols..(row + 1) * cols];
        for col in 0..cols {
            let key = new_keys[col];
            let new = kind(key, texel_word(&new_texels[col], 2));
            if new == Kind::Spacer {
                continue;
            }
            compares += 1;
            let (eq, old_text, agree) = match old {
                Some((old_texels, old_keys)) => {
                    let old = OldCell::at(&old_texels[col], old_keys[col]);
                    let old_text = kind(old.key, old.back) == Kind::Text;
                    (carries(key, new, old), old_text, agrees(key, old))
                }
                None => (false, false, false),
            };
            eq0[col] = eq;
            if new == Kind::Text || old_text {
                non_blank += 1;
                if !agree {
                    differ += 1;
                }
            }
        }
        self.work.key_compares += compares;
        let limit = if from_id {
            SEARCH_MIN
        } else {
            SEARCH_MIN.min(usize::div_ceil(non_blank, 2))
        };
        let fast = differ == 0 || differ < limit;
        let align = &mut self.rows[row];
        align.d0 = d0;
        align.from_id = from_id;
        align.fast = fast;
        align.shift = fast.then_some(d0);
        if from_id {
            self.vote(d0);
        }
    }

    /// Writes word 3 and the cause bits of every row passed to `save_old_row`; every other
    /// byte stays as it was. `keys` is the grid's whole key buffer.
    pub fn stamp(&mut self, texels: &mut [u8], keys: &[u32]) {
        let (Some(frame), Some((_, rows))) = (self.frame, self.size) else {
            return;
        };
        if frame.reveal.is_none() && self.rows.iter().any(|a| a.rewritten && !a.fast) {
            self.search(texels, keys, &frame);
        }
        let path = self.typed_path(&frame);
        for row in 0..rows {
            if !self.rows[row].rewritten {
                continue;
            }
            match frame.reveal {
                Some(reveal) => self.stamp_reveal(row, reveal, frame.now_ms, texels, keys),
                None if self.rows[row].fast
                    && self.stamp_fast_row(row, &frame, path, texels, keys) =>
                {
                    continue;
                }
                None => self.stamp_row(row, &frame, path, texels, keys),
            }
            self.note_row(row, &frame, texels, keys);
        }
        if self.typed_dirty {
            self.typed = self.collect_typed(&frame);
            self.typed_dirty = false;
        }
    }

    /// Closes the frame: the causes stamped, the typed list, the work done. This frame's
    /// row ids become the next frame's old ids.
    pub fn end(&mut self) -> FrameAges {
        if self.frame.take().is_none() {
            return FrameAges::default();
        }
        std::mem::swap(&mut self.old_ids, &mut self.ids);
        FrameAges {
            births: self.births,
            typed: self.typed,
            work: self.work,
        }
    }

    /// Aligns every rewritten row the fast path left: the old chunk map (every old voting
    /// chunk), chunk votes, the candidates C, then each searched row top to bottom so
    /// `shift_above` sees final shifts.
    fn search(&mut self, texels: &[u8], keys: &[u32], frame: &Frame) {
        let (cols, rows) = (self.width(), self.height());
        let chunks = cols / CHUNK;
        let mut map = std::mem::take(&mut self.chunks);
        map.clear();
        let mut inserts = 0;
        for o in 0..rows {
            let (old_texels, old_keys) = self.old_buffers(texels, keys, o);
            for j in 0..chunks {
                let start = o * cols + j * CHUNK;
                if !voting_chunk(old_texels, old_keys, start) {
                    continue;
                }
                inserts += 1;
                map.entry(self.seed.chunk(j, &old_keys[start..start + CHUNK]))
                    .and_modify(|held| *held = None)
                    .or_insert(Some(o as u32));
            }
        }
        self.work.chunk_hashes += inserts;
        self.work.map_inserts += inserts;
        for r in 0..rows {
            let align = self.rows[r];
            if !align.rewritten || align.fast {
                continue;
            }
            for j in 0..chunks {
                let start = r * cols + j * CHUNK;
                if !voting_chunk(texels, keys, start) {
                    continue;
                }
                self.work.chunk_hashes += 1;
                let hash = self.seed.chunk(j, &keys[start..start + CHUNK]);
                if let Some(&Some(o)) = map.get(&hash) {
                    self.vote(o as i32 - r as i32);
                }
            }
        }
        self.chunks = map;
        self.candidates = self.pick_candidates(frame);
        self.work.candidates = self.candidates.len();
        for r in 0..rows {
            let align = self.rows[r];
            if align.rewritten && !align.fast {
                self.search_row(r, texels, keys);
            }
        }
    }

    /// C: the `VOTED` most-voted non-zero shifts (ties: smaller |Δ|, then smaller Δ), then 0,
    /// which never takes a voted slot, then the user-scroll shift when the view moved,
    /// without duplicates.
    fn pick_candidates(&self, frame: &Frame) -> Vec<i32> {
        let rows = self.height() as i32;
        let mut ranked: Vec<(i32, u32)> = (self.votes.iter().enumerate())
            .filter(|&(i, &v)| v > 0 && i as i32 != rows)
            .map(|(i, &v)| (i as i32 - rows, v))
            .collect();
        ranked.sort_unstable_by_key(|&(d, v)| (Reverse(v), d.unsigned_abs(), d));
        let mut chosen: Vec<i32> = ranked.iter().take(VOTED).map(|&(d, _)| d).collect();
        chosen.push(0);
        if let (true, Some(delta)) = (frame.scrolled, frame.clock.scroll_delta) {
            if !chosen.contains(&delta) {
                chosen.push(delta);
            }
        }
        chosen
    }

    /// Scores row `r` under every candidate and keeps d*: the candidate carrying the most
    /// non-blank cells, when that is at least half (and not none) of the row's non-blank
    /// cells under it; ties follow `tie_rank`; a shift that maps the row off the grid never qualifies. Cells d*
    /// does not explain carry under another candidate inside a run of ≥ `SPAN_MIN` cells,
    /// each carried or blank in both frames, holding ≥ `RUN_EQUAL_MIN` carried non-blank
    /// cells (longest run first, then `tie_rank`). Spacers neither count nor vote.
    fn search_row(&mut self, r: usize, texels: &[u8], keys: &[u32]) {
        let cols = self.width();
        let candidates = std::mem::take(&mut self.candidates);
        let mut run_ok = std::mem::take(&mut self.run_ok);
        let mut run_best = std::mem::take(&mut self.run_best);
        run_ok.clear();
        run_best.clear();
        run_best.resize(cols, None);
        let mut carried = [0usize; VOTED + 2];
        let mut non_blank = [0usize; VOTED + 2];
        self.work.searched_rows += 1;
        self.work.searched_cells += cols;
        for col in 0..cols {
            let cell = r * cols + col;
            let key = key_at(keys, cell);
            let new = kind(key, word(texels, cell, 2));
            let (mut eq, mut ok) = (0u8, 0u8);
            for (i, &delta) in candidates.iter().enumerate() {
                let Some(o) = self.old_row(r, delta) else {
                    continue;
                };
                let old = self.old(texels, keys, o * cols + col);
                let old_kind = kind(old.key, old.back);
                self.work.key_compares += 1;
                if carries(key, new, old) {
                    eq |= 1 << i;
                    ok |= 1 << i;
                    if new == Kind::Text {
                        carried[i] += 1;
                    }
                } else if new == Kind::Blank && old_kind == Kind::Blank {
                    ok |= 1 << i;
                }
                if new == Kind::Text || (new == Kind::Blank && old_kind == Kind::Text) {
                    non_blank[i] += 1;
                }
            }
            self.cand_eq[cell] = eq;
            run_ok.push(ok);
        }
        let above = self.shift_above(r);
        let d0 = self.rows[r].d0;
        let rank = |i: usize| self.tie_rank(candidates[i], above, d0);
        // A shift off the grid maps no cell, and one with no non-blank cell explains
        // nothing: neither can be d*.
        let best = (0..candidates.len())
            .filter(|&i| self.old_row(r, candidates[i]).is_some())
            .filter(|&i| non_blank[i] > 0 && carried[i] >= non_blank[i].div_ceil(2))
            .min_by_key(|&i| (Reverse(carried[i]), rank(i)));
        let mut runs = 0u8;
        for i in (0..candidates.len()).filter(|&i| Some(i) != best) {
            let bit = 1u8 << i;
            let mut col = 0;
            while col < cols {
                if run_ok[col] & bit == 0 {
                    col += 1;
                    continue;
                }
                let start = col;
                let mut equal = 0;
                while col < cols && run_ok[col] & bit != 0 {
                    let cell = r * cols + col;
                    let text = kind(key_at(keys, cell), word(texels, cell, 2)) == Kind::Text;
                    if text && self.cand_eq[cell] & bit != 0 {
                        equal += 1;
                    }
                    col += 1;
                }
                let len = col - start;
                if len < SPAN_MIN || equal < RUN_EQUAL_MIN {
                    continue;
                }
                runs |= bit;
                for slot in &mut run_best[start..col] {
                    let better = match *slot {
                        None => true,
                        Some((held, j)) => len > held || (len == held && rank(i) < rank(j)),
                    };
                    if better {
                        *slot = Some((len, i));
                    }
                }
            }
        }
        for (col, slot) in run_best.iter().enumerate() {
            let cell = r * cols + col;
            let explained = best.is_some_and(|b| self.cand_eq[cell] & (1 << b) != 0);
            self.run_shift[cell] = match *slot {
                Some((_, i)) if !explained && self.cand_eq[cell] & (1 << i) != 0 => {
                    Some(candidates[i])
                }
                _ => None,
            };
        }
        self.rows[r].shift = best.map(|i| candidates[i]);
        self.rows[r].runs = runs;
        self.candidates = candidates;
        self.run_ok = run_ok;
        self.run_best = run_best;
    }

    /// The shift of the nearest row above `r` that has one; a clean row counts as 0.
    fn shift_above(&self, r: usize) -> Option<i32> {
        self.rows[..r]
            .iter()
            .rev()
            .find_map(|a| if a.rewritten { a.shift } else { Some(0) })
    }

    /// Tie order among shifts, smallest first: the band above, then d₀, then more votes,
    /// then smaller |Δ|, then smaller Δ.
    fn tie_rank(
        &self,
        delta: i32,
        above: Option<i32>,
        d0: i32,
    ) -> (bool, bool, Reverse<u32>, u32, i32) {
        let votes = self.votes_for(delta);
        (
            above != Some(delta),
            delta != d0,
            Reverse(votes),
            delta.unsigned_abs(),
            delta,
        )
    }

    /// The typed path, `[lo, hi)` in this frame's row-major cells, between the old cursor's
    /// next cell (its row mapped) and the new one's: only when a key-path write went out
    /// within `TYPED_WINDOW_MS`, the cursor is on screen in both frames, its old row maps to a
    /// new row and the two cells are at most `TYPED_PATH_MAX` apart. A next cell is the one
    /// after the cursor when it has a pending wrap, so a key written into the last column is
    /// on the path although the cursor stays there. Equal next cells give that one cell.
    fn typed_path(&self, frame: &Frame) -> Option<(usize, usize)> {
        let key_us = frame.clock.typed_key_us?;
        if frame.clock.now_us.saturating_sub(key_us) > TYPED_WINDOW_MS * 1000 {
            return None;
        }
        let ((old_row, old_col), (row, col)) = (frame.old_cursor?, frame.cursor?);
        let cols = self.width();
        let from = self.map_old_row(old_row)? * cols + old_col;
        let to = row * cols + col;
        if from == to {
            return Some((from, from + 1));
        }
        (from.abs_diff(to) <= TYPED_PATH_MAX).then_some((from.min(to), from.max(to)))
    }

    /// The new row showing old row `old`: a row whose shift points at it (a clean row shows
    /// itself) wins over one mapped by a run; then the topmost.
    fn map_old_row(&self, old: usize) -> Option<usize> {
        let shifted = |(r, a): (usize, &RowAlign)| {
            if a.rewritten {
                a.shift.and_then(|s| self.old_row(r, s)) == Some(old)
            } else {
                r == old
            }
        };
        let by_run = |(r, a): (usize, &RowAlign)| {
            a.rewritten
                && self
                    .candidates
                    .iter()
                    .enumerate()
                    .any(|(i, &d)| a.runs & (1 << i) != 0 && self.old_row(r, d) == Some(old))
        };
        self.rows
            .iter()
            .enumerate()
            .position(shifted)
            .or_else(|| self.rows.iter().enumerate().position(by_run))
    }

    /// The `TYPED_LIST_LEN` youngest typed cells on screen, spacers excluded: youngest first,
    /// then lower rows, then later columns. Merges the rows' own youngest cells (`RowTyped`):
    /// the list never holds more than a row's `TYPED_LIST_LEN` cells from any row.
    fn collect_typed(&mut self, frame: &Frame) -> TypedList {
        // A k-way merge of the rows' sorted lists: a min-heap of each row's next entry.
        let key = |row: usize, (birth, col): (u32, u32)| {
            (frame.now_ms.wrapping_sub(birth), Reverse(row), Reverse(col))
        };
        let mut heads = std::mem::take(&mut self.typed_heads);
        heads.clear();
        heads.extend((self.typed_rows.iter().enumerate()).filter_map(|(row, t)| {
            let &first = t.cells[..t.len].first()?;
            Some(Reverse((key(row, first), row, 0)))
        }));
        let mut heap = BinaryHeap::from(heads);
        let mut list = TypedList::default();
        while list.len() < TYPED_LIST_LEN {
            let Some(Reverse((_, row, at))) = heap.pop() else {
                break;
            };
            let t = &self.typed_rows[row];
            let (birth_ms, col) = t.cells[at];
            list.push(TypedCell {
                col,
                row: row as u32,
                birth_ms,
            });
            if let Some(&next) = t.cells[..t.len].get(at + 1) {
                heap.push(Reverse((key(row, next), row, at + 1)));
            }
        }
        self.typed_heads = heap.into_vec();
        list
    }

    /// Columns of the current frame; 0 before the first.
    fn width(&self) -> usize {
        self.size.map_or(0, |(cols, _)| cols)
    }

    /// Rows of the current frame; 0 before the first.
    fn height(&self) -> usize {
        self.size.map_or(0, |(_, rows)| rows)
    }

    /// The old row that new row `row` shows under `shift`, when on the grid.
    fn old_row(&self, row: usize, shift: i32) -> Option<usize> {
        let old = row as i64 + i64::from(shift);
        (0..self.height() as i64)
            .contains(&old)
            .then_some(old as usize)
    }

    /// Old cell `cell` (row-major): scratch when its row was saved this frame, else live.
    fn old(&self, texels: &[u8], keys: &[u32], cell: usize) -> OldCell {
        let row = cell / self.width().max(1);
        let (texels, keys) = self.old_buffers(texels, keys, row);
        OldCell {
            key: key_at(keys, cell),
            text: word(texels, cell, 1),
            back: word(texels, cell, 2),
            birth: word(texels, cell, 3),
        }
    }

    /// The old row holding `id`; None when no old row or several hold it.
    fn id_row(&mut self, id: [u64; 2]) -> Option<usize> {
        if !self.id_rows_built {
            self.id_rows_built = true;
            self.id_rows.clear();
            for (row, &old) in self.old_ids.iter().enumerate() {
                if old != [0, 0] {
                    self.id_rows
                        .entry(old)
                        .and_modify(|held| *held = None)
                        .or_insert(Some(row));
                }
            }
        }
        self.id_rows.get(&id).copied().flatten()
    }

    /// Counts one vote for shift `delta`; one off the grid maps no row and is dropped.
    fn vote(&mut self, delta: i32) {
        let at = i64::from(delta) + self.height() as i64;
        if let Some(votes) = usize::try_from(at)
            .ok()
            .and_then(|at| self.votes.get_mut(at))
        {
            *votes += 1;
        }
    }

    /// Votes for shift `delta` this frame.
    fn votes_for(&self, delta: i32) -> u32 {
        let at = i64::from(delta) + self.height() as i64;
        usize::try_from(at)
            .ok()
            .and_then(|at| self.votes.get(at))
            .copied()
            .unwrap_or(0)
    }

    /// The buffers old row `row` is read from: scratch when it was saved this frame, else live.
    fn old_buffers<'a>(
        &'a self,
        texels: &'a [u8],
        keys: &'a [u32],
        row: usize,
    ) -> (&'a [u8], &'a [u32]) {
        if self.saved.get(row) == Some(&true) {
            (&self.scratch_texels, &self.scratch_keys)
        } else {
            (texels, keys)
        }
    }

    /// Stamps a row of a reveal frame: text born now as swap, or unknown on the first frame.
    fn stamp_reveal(
        &mut self,
        row: usize,
        reveal: Reveal,
        now_ms: u32,
        texels: &mut [u8],
        keys: &[u32],
    ) {
        let cols = self.width();
        let mut prev = (0, 0);
        for col in 0..cols {
            let cell = row * cols + col;
            let key = key_at(keys, cell);
            let stamp = match kind(key, word(texels, cell, 2)) {
                Kind::Blank => (0, 0),
                Kind::Spacer => spacer_stamp(key, prev),
                Kind::Text if reveal == Reveal::Swap => {
                    self.births.insert(CellCause::Swap);
                    (now_ms, CellCause::Swap.index() as u32)
                }
                Kind::Text => (0, 0),
            };
            write_stamp(texels, cell, stamp);
            prev = stamp;
        }
    }

    /// Stamps rewritten row `row` of a non-reveal frame: blank cells and spacer heads get 0,
    /// spacers copy their first half, text cells carry their mapped old cell's birth and cause (a colour
    /// change on the typed path, outside a paste, is a typed birth) or are born now.
    fn stamp_row(
        &mut self,
        row: usize,
        frame: &Frame,
        path: Option<(usize, usize)>,
        texels: &mut [u8],
        keys: &[u32],
    ) {
        let cols = self.width();
        let align = self.rows[row];
        let mut out = std::mem::take(&mut self.out);
        out.clear();
        let mut prev = (0, 0);
        for col in 0..cols {
            let cell = row * cols + col;
            let key = key_at(keys, cell);
            let stamp = match kind(key, word(texels, cell, 2)) {
                Kind::Blank => (0, 0),
                Kind::Spacer => spacer_stamp(key, prev),
                Kind::Text => {
                    let on_path = path.is_some_and(|(lo, hi)| (lo..hi).contains(&cell));
                    match self.source(row, col, &align) {
                        Some(src) => {
                            #[cfg(test)]
                            self.note_source(cell, src);
                            let old = self.old(texels, keys, src);
                            let recoloured = old.text != word(texels, cell, 1);
                            if on_path && recoloured && !frame.clock.paste_open {
                                self.born(CellCause::Typed, frame)
                            } else {
                                (frame.retire(old.birth), stored_cause(old.back))
                            }
                        }
                        None => {
                            let cause = born_cause(frame, align.shift.is_none(), on_path);
                            self.born(cause, frame)
                        }
                    }
                }
            };
            out.push(stamp);
            prev = stamp;
        }
        for (col, &stamp) in out.iter().enumerate() {
            write_stamp(texels, row * cols + col, stamp);
        }
        self.out = out;
    }

    /// The old cell a new text cell maps to: under its row's shift when it carries there,
    /// else under the run covering it (searched rows only: other rows' `run_shift` is stale).
    fn source(&self, row: usize, col: usize, align: &RowAlign) -> Option<usize> {
        let cols = self.width();
        let cell = row * cols + col;
        let run = || match align.fast {
            true => None,
            false => self.run_shift.get(cell).copied().flatten(),
        };
        let shift = align
            .shift
            .filter(|&s| self.carries_under(cell, align, s))
            .or_else(run)?;
        Some(self.old_row(row, shift)? * cols + col)
    }

    /// Whether `cell` carries under `shift`: the fast path's d₀ test, or the search's bit.
    fn carries_under(&self, cell: usize, align: &RowAlign, shift: i32) -> bool {
        if align.fast {
            return self.eq0.get(cell) == Some(&true);
        }
        self.candidates
            .iter()
            .position(|&d| d == shift)
            .is_some_and(|i| self.cand_eq.get(cell).is_some_and(|eq| eq & (1 << i) != 0))
    }

    /// A birth now with `cause`, recorded for the frame's report.
    fn born(&mut self, cause: CellCause, frame: &Frame) -> (u32, u32) {
        self.births.insert(cause);
        (frame.now_ms, cause.index() as u32)
    }

    /// Rows holding a birth this frame's sweep may clear (one ms of slack for the clock's
    /// 0 → 1 mapping: never too few).
    fn swept_rows(&self, frame: &Frame) -> Vec<usize> {
        if frame.reveal.is_some() {
            return Vec::new();
        }
        let clears = |oldest: i64| match frame.sweep {
            Sweep::None => false,
            Sweep::All => oldest != i64::MAX,
            Sweep::Old => {
                oldest != i64::MAX && frame.now_abs_ms - oldest >= i64::from(RETIRE_MS) - 1
            }
        };
        (0..self.oldest_ms.len())
            .filter(|&row| clears(self.oldest_ms[row]))
            .collect()
    }

    /// Refreshes row `row`'s youngest typed cells and earliest birth after it was stamped.
    fn note_row(&mut self, row: usize, frame: &Frame, texels: &[u8], keys: &[u32]) {
        let cols = self.width();
        let typed_cause = CellCause::Typed.index() as u32;
        let mut oldest = i64::MAX;
        let mut found = std::mem::take(&mut self.row_typed);
        found.clear();
        for cell in row * cols..(row + 1) * cols {
            let birth = word(texels, cell, 3);
            if birth == 0 {
                continue;
            }
            let age = frame.now_ms.wrapping_sub(birth);
            oldest = oldest.min(frame.now_abs_ms - i64::from(age));
            if stored_cause(word(texels, cell, 2)) == typed_cause
                && key_at(keys, cell) != KEY_SPACER
            {
                found.push(typed_entry(age, (cell - row * cols) as u32));
            }
        }
        self.finish_row(row, frame, oldest, found);
    }

    /// Keeps row `row`'s earliest birth `oldest` (unwrapped ms) and the youngest of its typed
    /// cells `found` (`typed_entry` keys, any order; its storage is kept for reuse).
    fn finish_row(&mut self, row: usize, frame: &Frame, oldest: i64, mut found: Vec<u64>) {
        if found.len() > TYPED_LIST_LEN {
            found.select_nth_unstable(TYPED_LIST_LEN - 1);
            found.truncate(TYPED_LIST_LEN);
        }
        found.sort_unstable();
        let mut youngest = RowTyped::default();
        for (slot, &entry) in youngest.cells.iter_mut().zip(&found) {
            let (age, col) = ((entry >> 32) as u32, u32::MAX - entry as u32);
            *slot = (frame.now_ms.wrapping_sub(age), col);
        }
        youngest.len = found.len();
        if youngest.len > 0 || self.typed_rows[row].len > 0 {
            self.typed_dirty = true;
        }
        self.typed_rows[row] = youngest;
        self.oldest_ms[row] = oldest;
        self.row_typed = found;
    }

    /// `stamp_row` and `note_row` in one pass for a fast-path row (shift d₀, carries in
    /// `eq0`), reading the old row through slices. False, with nothing written, when the
    /// buffers do not hold the row or its old row is the row itself unsaved: the general
    /// path then runs.
    fn stamp_fast_row(
        &mut self,
        row: usize,
        frame: &Frame,
        path: Option<(usize, usize)>,
        texels: &mut [u8],
        keys: &[u32],
    ) -> bool {
        let cols = self.width();
        let align = self.rows[row];
        let old_row = align.shift.and_then(|s| self.old_row(row, s));
        let saved = |r: usize| self.saved.get(r) == Some(&true);
        if old_row.is_some_and(|o| o == row && !saved(o)) {
            return false;
        }
        let (all, _) = texels.as_chunks_mut::<TEXEL>();
        let Some(new_keys) = keys.get(row * cols..(row + 1) * cols) else {
            return false;
        };
        // The new row, mutable, and the old row: scratch when saved, else live (another row).
        let (new_texels, old_texels): (&mut [[u8; TEXEL]], Option<&[[u8; TEXEL]]>) = match old_row {
            Some(o) if saved(o) => (
                match all.get_mut(row * cols..(row + 1) * cols) {
                    Some(t) => t,
                    None => return false,
                },
                self.scratch_texels
                    .as_chunks::<TEXEL>()
                    .0
                    .get(o * cols..(o + 1) * cols),
            ),
            Some(o) => {
                let (lo, hi) = all.split_at_mut(row.max(o) * cols);
                let (new, old) = if o < row {
                    (hi.get_mut(..cols), lo.get(o * cols..(o + 1) * cols))
                } else {
                    (lo.get_mut(row * cols..(row + 1) * cols), hi.get(..cols))
                };
                match new {
                    Some(t) => (t, old),
                    None => return false,
                }
            }
            None => match all.get_mut(row * cols..(row + 1) * cols) {
                Some(t) => (t, None),
                None => return false,
            },
        };
        if old_row.is_some() && old_texels.is_none() {
            return false;
        }
        let eq0 = &self.eq0[row * cols..(row + 1) * cols];
        // Everything that is the same for the whole row, out of the loop. Stamps are
        // (birth, cause bits in place).
        let bits = |cause: CellCause| (cause.index() as u32) << CAUSE_SHIFT & CAUSE_MASK;
        let typed_bits = bits(CellCause::Typed);
        let (path_lo, path_hi) = path.map_or((0, 0), |(lo, hi)| {
            let start = row * cols;
            (
                lo.clamp(start, start + cols) - start,
                hi.clamp(start, start + cols) - start,
            )
        });
        let unmapped = align.shift.is_none();
        let born_off = born_cause(frame, unmapped, false);
        let born_on = born_cause(frame, unmapped, true);
        let retyped = !frame.clock.paste_open;
        let sweep = frame.sweep;
        let mut found = std::mem::take(&mut self.row_typed);
        found.clear();
        let (mut max_age, mut any, mut prev) = (0u32, false, (0, 0));
        let mut births = self.births;
        for col in 0..cols {
            let key = new_keys[col];
            let texel = &mut new_texels[col];
            let back = texel_word(texel, 2);
            let (birth, cause_bits) = match kind(key, back) {
                Kind::Blank => (0, 0),
                Kind::Spacer => spacer_stamp(key, prev),
                Kind::Text => {
                    let on_path = (path_lo..path_hi).contains(&col);
                    match (old_row, old_texels) {
                        (Some(o), Some(old)) if eq0[col] => {
                            // The old row only feeds test-only source tracking here.
                            #[cfg(not(test))]
                            let _ = o;
                            #[cfg(test)]
                            if let Some(slot) =
                                (self.sources.as_mut()).and_then(|s| s.get_mut(row * cols + col))
                            {
                                *slot = Some(o * cols + col);
                            }
                            let old = OldCell::at(&old[col], 0);
                            if on_path && retyped && old.text != texel_word(texel, 1) {
                                births.insert(CellCause::Typed);
                                (frame.now_ms, typed_bits)
                            } else {
                                let birth = match sweep {
                                    Sweep::None => old.birth,
                                    _ => frame.retire(old.birth),
                                };
                                (birth, if birth == 0 { 0 } else { old.back & CAUSE_MASK })
                            }
                        }
                        _ => {
                            let cause = if on_path { born_on } else { born_off };
                            births.insert(cause);
                            (frame.now_ms, bits(cause))
                        }
                    }
                }
            };
            prev = (birth, cause_bits);
            set_texel_word(texel, 2, (back & !CAUSE_MASK) | cause_bits);
            set_texel_word(texel, 3, birth);
            if birth != 0 {
                let age = frame.now_ms.wrapping_sub(birth);
                (max_age, any) = (max_age.max(age), true);
                if cause_bits == typed_bits && key != KEY_SPACER {
                    found.push(typed_entry(age, col as u32));
                }
            }
        }
        let oldest = if any {
            frame.now_abs_ms - i64::from(max_age)
        } else {
            i64::MAX
        };
        self.births = births;
        self.finish_row(row, frame, oldest, found);
        true
    }

    /// Records that `cell` carried from old cell `src`, when a test tracks sources.
    #[cfg(test)]
    fn note_source(&mut self, cell: usize, src: usize) {
        if let Some(slot) = self.sources.as_mut().and_then(|s| s.get_mut(cell)) {
            *slot = Some(src);
        }
    }
}

impl Frame {
    /// `birth` after this frame's sweep: 0 when the sweep clears it.
    fn retire(&self, birth: u32) -> u32 {
        match self.sweep {
            Sweep::All => 0,
            Sweep::Old if self.now_ms.wrapping_sub(birth) >= RETIRE_MS => 0,
            _ => birth,
        }
    }
}

/// The cause of a cell born now on a non-reveal frame: scrolled (the view moved and the cell
/// has no mapped old cell) > pasted (the paste window is open) > typed (on the typed path) >
/// written. Swap is decided earlier, by the reveal.
fn born_cause(frame: &Frame, unmapped: bool, on_path: bool) -> CellCause {
    if frame.scrolled && unmapped {
        CellCause::Scrolled
    } else if frame.clock.paste_open {
        CellCause::Pasted
    } else if on_path {
        CellCause::Typed
    } else {
        CellCause::Written
    }
}

/// Word `w` of texel `cell`; 0 past the buffer.
fn word(texels: &[u8], cell: usize, w: usize) -> u32 {
    let at = cell * TEXEL + w * 4;
    texels
        .get(at..at + 4)
        .map_or(0, |b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
}

/// Sets word `w` of texel `cell`; nothing past the buffer.
fn set_word(texels: &mut [u8], cell: usize, w: usize, value: u32) {
    let at = cell * TEXEL + w * 4;
    if let Some(bytes) = texels.get_mut(at..at + 4) {
        bytes.copy_from_slice(&value.to_ne_bytes());
    }
}

/// Word `w` (0–3) of one texel.
fn texel_word(texel: &[u8; TEXEL], w: usize) -> u32 {
    let at = w * 4;
    u32::from_ne_bytes([texel[at], texel[at + 1], texel[at + 2], texel[at + 3]])
}

/// Sets word `w` (0–3) of one texel.
fn set_texel_word(texel: &mut [u8; TEXEL], w: usize, value: u32) {
    let at = w * 4;
    texel[at..at + 4].copy_from_slice(&value.to_ne_bytes());
}

/// Row `row`'s texels when the buffer holds them.
fn row_texels(texels: &[u8], row: usize, cols: usize) -> Option<&[[u8; TEXEL]]> {
    texels
        .as_chunks::<TEXEL>()
        .0
        .get(row * cols..(row + 1) * cols)
}

/// A typed cell of age `age` (ms) in column `col` as one sortable key: younger first, then
/// later columns.
fn typed_entry(age: u32, col: u32) -> u64 {
    u64::from(age) << 32 | u64::from(u32::MAX - col)
}

/// Key of `cell`; 0 past the buffer.
fn key_at(keys: &[u32], cell: usize) -> u32 {
    keys.get(cell).copied().unwrap_or(0)
}

/// Whether the chunk of `CHUNK` cells from `start` votes: ≥ `CHUNK_NON_BLANK_MIN` text cells.
/// False past the buffer.
fn voting_chunk(texels: &[u8], keys: &[u32], start: usize) -> bool {
    let Some(chunk) = keys.get(start..start + CHUNK) else {
        return false;
    };
    let text = (chunk.iter().enumerate())
        .filter(|&(i, &key)| kind(key, word(texels, start + i, 2)) == Kind::Text)
        .count();
    text >= CHUNK_NON_BLANK_MIN
}

/// Per-state random keys of the chunk hash. Chunk keys come from terminal output, so a fixed
/// hash would let output pick colliding chunks and turn the chunk map quadratic; random keys
/// (the folded-multiply construction of foldhash) keep that out of reach at a few multiplies
/// per chunk, where SipHash over the keys cost several times more.
#[derive(Debug, Clone, Copy)]
struct ChunkSeed([u64; 4]);

impl Default for ChunkSeed {
    fn default() -> Self {
        let state = RandomState::new();
        Self(std::array::from_fn(|i| state.hash_one(i)))
    }
}

impl ChunkSeed {
    /// A 64-bit hash of chunk column `j` and its `CHUNK` keys. A collision only costs a vote:
    /// carries always compare keys.
    fn chunk(&self, j: usize, keys: &[u32]) -> u64 {
        let [s0, s1, s2, s3] = self.0;
        let pair = |i: usize| {
            let lo = keys.get(2 * i).copied().unwrap_or(0);
            let hi = keys.get(2 * i + 1).copied().unwrap_or(0);
            u64::from(lo) | u64::from(hi) << 32
        };
        let a = folded_multiply(pair(0) ^ s0, pair(1) ^ s1);
        let b = folded_multiply(pair(2) ^ s2, pair(3) ^ s3);
        folded_multiply(a ^ s1 ^ j as u64, b ^ s2)
    }
}

/// The 128-bit product of `x` and `y`, its halves xored.
fn folded_multiply(x: u64, y: u64) -> u64 {
    let full = u128::from(x) * u128::from(y);
    full as u64 ^ (full >> 64) as u64
}

/// Hashes a `u64` that is already a keyed hash to itself.
#[derive(Debug, Default, Clone, Copy)]
struct PassThrough(u64);

impl Hasher for PassThrough {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = n;
    }
}

/// The stored cause (cause − 1) in a texel's word 2.
fn stored_cause(back: u32) -> u32 {
    (back & CAUSE_MASK) >> CAUSE_SHIFT
}

/// What a cell with key `key` and texel word 2 `back` is for alignment.
fn kind(key: u32, back: u32) -> Kind {
    if key == KEY_SPACER || key == KEY_SPACER_HEAD {
        Kind::Spacer
    } else if (key == 0 || key == 32) && back & SCHEME_BACKGROUND != 0 {
        Kind::Blank
    } else {
        Kind::Text
    }
}

/// A spacer's stamp: its first half's, `prev`, or none for a spacer head (its first half
/// wrapped to the next row).
fn spacer_stamp(key: u32, prev: (u32, u32)) -> (u32, u32) {
    if key == KEY_SPACER_HEAD {
        (0, 0)
    } else {
        prev
    }
}

/// Alignment evidence: the same character. A coloured space over a plain one agrees.
fn agrees(new_key: u32, old: OldCell) -> bool {
    new_key == old.key
}

/// A carry: the same character, and not a blank old cell under a non-blank new one.
fn carries(new_key: u32, new: Kind, old: OldCell) -> bool {
    new_key == old.key && !(new == Kind::Text && kind(old.key, old.back) == Kind::Blank)
}

/// Writes `(birth, stored cause)` into texel `cell`; a birth of 0 stores cause bits 0.
fn write_stamp(texels: &mut [u8], cell: usize, (birth, cause): (u32, u32)) {
    let back = word(texels, cell, 2) & !CAUSE_MASK;
    let cause = if birth == 0 {
        0
    } else {
        (cause << CAUSE_SHIFT) & CAUSE_MASK
    };
    set_word(texels, cell, 2, back | cause);
    set_word(texels, cell, 3, birth);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tililix_vt::cell::{CellAttributes, Color};

    fn cell(c: char, flags: CellFlags, extra: Option<&[char]>) -> Cell {
        Cell {
            c,
            flags,
            attrs: CellAttributes::default(),
            extra: extra.map(|e| Arc::new(e.to_vec())),
        }
    }

    #[test]
    fn keys_tell_characters_apart_but_not_colours() {
        let plain = cell('a', CellFlags::empty(), None);
        assert_eq!(cell_key(&plain), u32::from('a'));
        assert_eq!(cell_key(&cell(' ', CellFlags::empty(), None)), 32);
        assert_eq!(cell_key(&cell('\0', CellFlags::empty(), None)), 0);
        let mut styled = plain.clone();
        styled.attrs.bold = true;
        styled.attrs.fg = Color::Rgb(1, 2, 3);
        styled.attrs.invisible = true;
        assert_eq!(
            cell_key(&styled),
            cell_key(&plain),
            "colour, style, concealment"
        );
        assert_eq!(
            cell_key(&cell('中', CellFlags::WIDE_CHAR, None)),
            0x4E2D | KEY_WIDE
        );
        assert_eq!(
            cell_key(&cell('\0', CellFlags::WIDE_CHAR_SPACER, None)),
            KEY_SPACER
        );
        let head = CellFlags::WIDE_CHAR_SPACER | CellFlags::WIDE_CHAR_SPACER_HEAD;
        assert_eq!(cell_key(&cell('\0', head, None)), KEY_SPACER_HEAD);
        assert_eq!(KEY_SPACER_HEAD & KEY_GRAPHEME, 0, "never a grapheme key");
    }

    #[test]
    fn keys_hash_every_code_point_of_a_grapheme() {
        let grapheme = |mark: char, flags: CellFlags| {
            cell_key(&cell('e', CellFlags::HAS_EXTRA | flags, Some(&['e', mark])))
        };
        let acute = grapheme('\u{301}', CellFlags::empty());
        assert_eq!(acute & KEY_GRAPHEME, KEY_GRAPHEME);
        assert_ne!(
            acute,
            grapheme('\u{300}', CellFlags::empty()),
            "another mark"
        );
        assert_ne!(acute, u32::from('e'));
        assert_ne!(
            acute,
            grapheme('\u{301}', CellFlags::WIDE_CHAR),
            "the wide flag counts"
        );
        assert_eq!(acute, grapheme('\u{301}', CellFlags::empty()), "stable");
    }

    #[test]
    fn the_cell_clock_is_ms_wrapping_and_never_zero() {
        assert_eq!(cell_clock_ms(0), 1);
        assert_eq!(cell_clock_ms(999), 1);
        assert_eq!(cell_clock_ms(2_000), 2);
        assert_eq!(cell_clock_ms(5_000_123), 5_000);
        assert_eq!(
            cell_clock_ms((1i64 << 32) * 1000),
            1,
            "wraps to 0, read as 1"
        );
        assert_eq!(cell_clock_ms((1i64 << 32) * 1000 + 7_000), 7);
        assert_eq!(cell_clock_ms(-1), u32::MAX);
    }

    #[test]
    fn work_bounds_follow_the_cost_model() {
        let fine = AgeWork {
            rewritten_cells: 100,
            copied_cells: 100,
            searched_rows: 1,
            searched_cells: 16,
            candidates: 5,
            key_compares: 600,
            chunk_hashes: 1000 / CHUNK + 16 / CHUNK,
            map_inserts: 1000 / CHUNK,
        };
        assert!(fine.within_bounds(1000));
        assert!(!AgeWork {
            key_compares: 601,
            ..fine
        }
        .within_bounds(1000));
        assert!(!AgeWork {
            copied_cells: 101,
            ..fine
        }
        .within_bounds(1000));
        assert!(!AgeWork {
            map_inserts: 1000 / CHUNK + 1,
            ..fine
        }
        .within_bounds(1000));
        assert!(!AgeWork {
            chunk_hashes: fine.chunk_hashes + 1,
            ..fine
        }
        .within_bounds(1000));
        assert!(!AgeWork {
            candidates: VOTED + 3,
            key_compares: 0,
            ..fine
        }
        .within_bounds(1000));
        assert!(AgeWork::default().within_bounds(0));
    }

    #[test]
    fn chunk_hashes_see_every_key_and_the_column() {
        let seed = ChunkSeed::default();
        let keys: [u32; CHUNK] = std::array::from_fn(|i| 0x61 + i as u32);
        let base = seed.chunk(3, &keys);
        assert_eq!(base, seed.chunk(3, &keys), "stable within a state");
        assert_ne!(base, seed.chunk(4, &keys), "the column counts");
        for i in 0..CHUNK {
            let mut other = keys;
            other[i] ^= 1;
            assert_ne!(base, seed.chunk(3, &other), "key {i} counts");
        }
        assert_ne!(
            base,
            ChunkSeed::default().chunk(3, &keys),
            "every state draws its own keys"
        );
    }

    #[test]
    fn a_typed_list_holds_at_most_its_length() {
        let mut list = TypedList::default();
        assert!(list.is_empty());
        for i in 0..20 {
            list.push(TypedCell {
                col: i,
                row: 0,
                birth_ms: 100 - i,
            });
        }
        assert_eq!(list.len(), TYPED_LIST_LEN);
        assert_eq!(
            list.as_slice()[0],
            TypedCell {
                col: 0,
                row: 0,
                birth_ms: 100
            }
        );
        assert_eq!(list.as_slice()[TYPED_LIST_LEN - 1].col, 15);
    }
    /// A test cell as the grid packs it: key, text word (colour and style), scheme background,
    /// concealed.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct C {
        key: u32,
        text: u32,
        scheme: bool,
        hidden: bool,
    }

    const PLAIN: u32 = 0x00ca_c9c8;
    const GREY: u32 = 0x0080_8080;
    const W: Option<CellCause> = Some(CellCause::Written);
    const T: Option<CellCause> = Some(CellCause::Typed);
    const P: Option<CellCause> = Some(CellCause::Pasted);
    const SWAP: Option<CellCause> = Some(CellCause::Swap);

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Screen {
        cols: usize,
        rows: usize,
        cells: Vec<C>,
    }

    impl Screen {
        fn cell(&mut self, row: usize, col: usize) -> &mut C {
            &mut self.cells[row * self.cols + col]
        }
    }

    /// CJK ideographs are the wide characters of these tests.
    fn wide(c: char) -> bool {
        ('\u{4e00}'..='\u{9fff}').contains(&c)
    }

    /// `lines` on a `cols`-wide screen, one row each, plain blanks after the text.
    fn screen(cols: usize, lines: &[&str]) -> Screen {
        let blank = C {
            key: 32,
            text: PLAIN,
            scheme: true,
            hidden: false,
        };
        let mut cells = Vec::with_capacity(cols * lines.len());
        for line in lines {
            let mut row = Vec::with_capacity(cols);
            for ch in line.chars() {
                if wide(ch) {
                    row.push(C {
                        key: u32::from(ch) | KEY_WIDE,
                        ..blank
                    });
                    row.push(C {
                        key: KEY_SPACER,
                        ..blank
                    });
                } else {
                    row.push(C {
                        key: u32::from(ch),
                        ..blank
                    });
                }
            }
            row.resize(cols, blank);
            row.truncate(cols);
            cells.extend(row);
        }
        Screen {
            cols,
            rows: lines.len(),
            cells,
        }
    }

    /// Packs row `row` of `screen` as `pack_cell` does: hidden cells and spacers lose their
    /// code point, word 3 and the cause bits are 0.
    fn pack(texels: &mut [u8], keys: &mut [u32], screen: &Screen, row: usize) {
        for col in 0..screen.cols {
            let cell = row * screen.cols + col;
            let c = screen.cells[cell];
            let spacer = c.key == KEY_SPACER || c.key == KEY_SPACER_HEAD;
            let code = if c.hidden || spacer || c.key & KEY_GRAPHEME != 0 {
                0
            } else {
                c.key & !KEY_WIDE
            };
            let flags = (if c.scheme { 16 } else { 0 }) | (if spacer { 4 } else { 0 });
            for (w, value) in [code, c.text, 0x0010_1010 | flags << 24, 0]
                .into_iter()
                .enumerate()
            {
                set_word(texels, cell, w, value);
            }
            keys[cell] = c.key;
        }
    }

    /// The grid side of the bookkeeping: texels and keys, repacked the way `CellGrid` does.
    #[derive(Default)]
    struct Pane {
        age: CellAge,
        texels: Vec<u8>,
        keys: Vec<u32>,
        shown: Option<Screen>,
        cursor: Option<(usize, usize)>,
        last_cursor: Option<(usize, usize)>,
        alt: bool,
        key_ms: Option<i64>,
        paste: bool,
        moves: u64,
        /// Set before a frame the user scrolled: that move's shift when known.
        scroll: Option<Option<i32>>,
        /// Rows packed next frame even when unchanged (a snapshot rewrite).
        force: Vec<usize>,
        /// The cursor has a pending wrap.
        pending: bool,
    }

    impl Pane {
        /// The cursor as `begin` takes it.
        fn age_cursor(&self) -> Option<AgeCursor> {
            self.cursor.map(|(row, col)| AgeCursor {
                row,
                col,
                pending_wrap: self.pending,
            })
        }

        /// Shows `screen` at `ms` with row ids `ids` (0 = none), packing the changed rows,
        /// the old and new cursor rows when the cursor moved, forced rows and the plan's rows.
        fn show(&mut self, screen: &Screen, ids: &[u64], ms: i64) -> FrameAges {
            let (cols, rows) = (screen.cols, screen.rows);
            let ids: Vec<[u64; 2]> = ids
                .iter()
                .map(|&id| if id == 0 { [0, 0] } else { [id, 1] })
                .collect();
            let delta = match self.scroll.take() {
                Some(delta) => {
                    self.moves += 1;
                    delta
                }
                None => None,
            };
            let clock = AgeClock {
                now_us: ms * 1000,
                typed_key_us: self.key_ms.map(|k| k * 1000),
                paste_open: self.paste,
                viewport_moves: self.moves,
                scroll_delta: delta,
            };
            self.age.sources.get_or_insert_with(Vec::new);
            let plan = self
                .age
                .begin(&ids, cols, rows, self.alt, self.age_cursor(), clock);
            let resized = self
                .shown
                .as_ref()
                .is_none_or(|s| (s.cols, s.rows) != (cols, rows));
            if resized {
                self.texels = vec![0; cols * rows * TEXEL];
                self.keys = vec![0; cols * rows];
            }
            let moved = self.cursor != self.last_cursor;
            for row in 0..rows {
                let span = row * cols..(row + 1) * cols;
                let changed = self
                    .shown
                    .as_ref()
                    .is_none_or(|s| s.cells.get(span.clone()) != screen.cells.get(span.clone()));
                let cursor_row = moved
                    && [self.cursor, self.last_cursor]
                        .iter()
                        .flatten()
                        .any(|c| c.0 == row);
                if resized
                    || changed
                    || cursor_row
                    || plan.pack_all
                    || plan.rows.contains(&row)
                    || self.force.contains(&row)
                {
                    self.age.save_old_row(row, &self.texels, &self.keys);
                    pack(&mut self.texels, &mut self.keys, screen, row);
                    self.age.align_row(row, &self.texels, &self.keys);
                }
            }
            self.age.stamp(&mut self.texels, &self.keys);
            self.shown = Some(screen.clone());
            self.last_cursor = self.cursor;
            self.force.clear();
            self.age.end()
        }

        /// (birth, cause) of a cell as a shader reads them.
        fn at(&self, row: usize, col: usize) -> (u32, Option<CellCause>) {
            let cols = self.shown.as_ref().map_or(0, |s| s.cols);
            let cell = row * cols + col;
            let birth = word(&self.texels, cell, 3);
            let stored = stored_cause(word(&self.texels, cell, 2)) as usize;
            (
                birth,
                (birth != 0)
                    .then(|| CellCause::from_index(stored))
                    .flatten(),
            )
        }
    }

    /// The birth a frame shown at `ms` stamps.
    fn at_ms(ms: i64) -> u32 {
        cell_clock_ms(ms * 1000)
    }

    #[test]
    fn the_first_frame_reports_every_cell_unknown() {
        let mut pane = Pane::default();
        let ages = pane.show(&screen(4, &["ab", "c"]), &[1, 2], 10);
        for (row, col) in [(0, 0), (0, 1), (1, 0), (1, 3)] {
            assert_eq!(pane.at(row, col), (0, None), "({row}, {col})");
        }
        assert!(ages.births.is_empty());
        assert_eq!(ages.work.rewritten_cells, 8);
        assert_eq!(ages.work.copied_cells, 0, "a reveal copies nothing");
    }

    #[test]
    fn a_screen_switch_reveals_every_visible_cell_as_swap() {
        let mut pane = Pane::default();
        pane.show(&screen(4, &["ab", "cd"]), &[1, 2], 10);
        pane.alt = true;
        let alt = screen(4, &["ab", "x"]);
        let ages = pane.show(&alt, &[1, 2], 20);
        assert_eq!(pane.at(0, 0), (20, SWAP), "even an unchanged character");
        assert_eq!(pane.at(1, 0), (20, SWAP));
        assert_eq!(pane.at(1, 1), (0, None), "blank");
        assert_eq!(ages.births, CauseSet::EMPTY.with(CellCause::Swap));
        let ages = pane.show(&alt, &[1, 2], 30);
        assert_eq!(pane.at(0, 0), (20, SWAP), "same screen next frame: no swap");
        assert!(ages.births.is_empty());
    }

    #[test]
    fn a_resize_reveals_every_visible_cell_as_swap() {
        let mut pane = Pane::default();
        pane.show(&screen(4, &["ab"]), &[1], 10);
        pane.show(&screen(5, &["ab", "c中"]), &[1, 2], 20);
        assert_eq!(pane.at(0, 0), (20, SWAP));
        assert_eq!(pane.at(1, 1), (20, SWAP), "wide first half");
        assert_eq!(pane.at(1, 2), (20, SWAP), "its spacer copies it");
        assert_eq!(pane.at(1, 3), (0, None));
    }
    /// A 1-row pane that showed "a" at 10 (unknown) and "ab" at 20: 'b' born at 20.
    fn ab() -> Pane {
        let mut pane = Pane::default();
        pane.show(&screen(6, &["a"]), &[1], 10);
        pane.show(&screen(6, &["ab"]), &[1], 20);
        pane
    }

    #[test]
    fn a_changed_character_is_born_now_as_written() {
        let mut pane = ab();
        assert_eq!(pane.at(0, 1), (20, W));
        assert_eq!(pane.at(0, 0), (0, None), "unknown carries as unknown");
        let ages = pane.show(&screen(6, &["ax"]), &[1], 30);
        assert_eq!(pane.at(0, 1), (30, W));
        assert_eq!(pane.at(0, 0), (0, None));
        assert_eq!(ages.births, CauseSet::EMPTY.with(CellCause::Written));
    }

    #[test]
    fn a_frame_instant_earlier_than_the_last_counts_as_the_last() {
        let mut pane = ab();
        pane.show(&screen(6, &["ax"]), &[1], 30);
        pane.show(&screen(6, &["axy"]), &[1], 25);
        assert_eq!(pane.at(0, 2), (30, W), "never born before an earlier frame");
        pane.show(&screen(6, &["axyz"]), &[1], 40);
        assert_eq!(pane.at(0, 3), (40, W), "later instants move on");
    }

    #[test]
    fn a_colour_or_style_only_change_keeps_the_birth() {
        let mut pane = ab();
        let mut s = screen(6, &["ab"]);
        s.cell(0, 1).text = GREY;
        pane.show(&s, &[1], 30);
        assert_eq!(pane.at(0, 1), (20, W), "text colour or style");
        s.cell(0, 1).scheme = false;
        let ages = pane.show(&s, &[1], 40);
        assert_eq!(pane.at(0, 1), (20, W), "background");
        assert!(ages.births.is_empty());
    }

    #[test]
    fn a_coloured_cell_over_a_blank_is_born() {
        let mut pane = ab();
        let mut s = screen(6, &["ab"]);
        s.cell(0, 4).scheme = false;
        pane.show(&s, &[1], 30);
        assert_eq!(pane.at(0, 4), (30, W), "a coloured space over a plain one");
        assert_eq!(pane.at(0, 3), (0, None), "still blank");
    }

    #[test]
    fn a_changed_combining_mark_is_a_birth() {
        let key = |mark: char| {
            cell_key(&Cell {
                c: 'e',
                flags: CellFlags::HAS_EXTRA,
                attrs: Default::default(),
                extra: Some(std::sync::Arc::new(vec!['e', mark])),
            })
        };
        let mut pane = ab();
        let mut s = screen(6, &["ab"]);
        s.cell(0, 2).key = key('\u{301}');
        pane.show(&s, &[1], 30);
        assert_eq!(pane.at(0, 2), (30, W));
        s.cell(0, 2).key = key('\u{300}');
        pane.show(&s, &[1], 40);
        assert_eq!(pane.at(0, 2), (40, W), "another mark: another character");
    }

    #[test]
    fn concealing_or_redacting_text_is_not_a_birth() {
        let mut pane = ab();
        let mut s = screen(6, &["ab"]);
        s.cell(0, 1).hidden = true;
        pane.show(&s, &[1], 30);
        assert_eq!(word(&pane.texels, 1, 0), 0, "the shader sees no character");
        assert_eq!(pane.at(0, 1), (20, W));
        s.cell(0, 1).hidden = false;
        pane.show(&s, &[1], 40);
        assert_eq!(pane.at(0, 1), (20, W));
    }

    #[test]
    fn backspace_leaves_a_blank_without_birth() {
        let mut pane = ab();
        let ages = pane.show(&screen(6, &["a"]), &[1], 30);
        assert_eq!(pane.at(0, 1), (0, None));
        assert!(ages.births.is_empty());
    }

    #[test]
    fn output_scroll_carries_births_with_their_rows() {
        let mut pane = Pane::default();
        pane.show(&screen(6, &["a", "b", ""]), &[1, 2, 3], 10);
        pane.show(&screen(6, &["a", "b", "c"]), &[1, 2, 3], 20);
        let ages = pane.show(&screen(6, &["b", "c", "d"]), &[2, 3, 4], 30);
        assert_eq!(pane.at(0, 0), (0, None), "'b' stays unknown");
        assert_eq!(pane.at(1, 0), (20, W), "'c' moved up with its birth");
        assert_eq!(pane.at(2, 0), (30, W), "the new line");
        assert_eq!(
            ages.work.searched_rows, 1,
            "row ids explain every row but the new line"
        );
    }

    #[test]
    fn a_relativenumber_gutter_change_keeps_the_text_births() {
        let mut pane = Pane::default();
        pane.show(&screen(12, &["", ""]), &[1, 2], 10);
        pane.show(&screen(12, &["1 let x", "2 let y"]), &[1, 2], 20);
        pane.show(&screen(12, &["3 let x", "4 let y"]), &[1, 2], 30);
        assert_eq!(pane.at(0, 0), (30, W), "the digit changed");
        assert_eq!(pane.at(0, 2), (20, W));
        assert_eq!(pane.at(1, 6), (20, W));
    }

    #[test]
    fn a_cursorline_recolour_keeps_text_and_births_trailing_cells() {
        let mut pane = Pane::default();
        pane.show(&screen(20, &[""]), &[1], 10);
        pane.show(&screen(20, &["ab"]), &[1], 20);
        let mut lit = screen(20, &["ab"]);
        for col in 0..20 {
            lit.cell(0, col).scheme = false;
        }
        pane.show(&lit, &[1], 30);
        assert_eq!(pane.at(0, 1), (20, W), "text keeps its birth");
        assert_eq!(pane.at(0, 19), (30, W), "trailing cells turned coloured");
        let ages = pane.show(&screen(20, &["ab"]), &[1], 40);
        assert_eq!(pane.at(0, 19), (0, None), "blank again");
        assert_eq!(pane.at(0, 0), (20, W));
        assert_eq!(pane.at(0, 1), (20, W));
        assert!(ages.births.is_empty());
    }

    #[test]
    fn a_frame_reports_exactly_the_causes_it_stamped() {
        let mut pane = ab();
        assert!(
            pane.show(&screen(6, &["ab"]), &[1], 30).births.is_empty(),
            "still"
        );
        assert_eq!(
            pane.show(&screen(6, &["abc"]), &[1], 40).births,
            CauseSet::EMPTY.with(CellCause::Written)
        );
        let mut s = screen(6, &["abc"]);
        s.cell(0, 2).text = GREY;
        assert!(
            pane.show(&s, &[1], 50).births.is_empty(),
            "carried causes are not reported"
        );
        pane.alt = true;
        assert_eq!(
            pane.show(&s, &[1], 60).births,
            CauseSet::EMPTY.with(CellCause::Swap)
        );
    }
    #[test]
    fn a_gap_past_half_the_period_clears_every_birth() {
        let mut pane = ab();
        let ages = pane.show(&screen(6, &["ab"]), &[1], 20 + (1i64 << 31) + 5);
        assert_eq!(pane.at(0, 1), (0, None), "every birth cleared");
        assert!(ages.births.is_empty());
        // A gap of 2^30 ms or more clears only births at least 2^30 ms old.
        let mut pane = ab();
        let quarter = 1i64 << 30;
        pane.show(&screen(6, &["abc"]), &[1], 20 + quarter - 100);
        pane.show(&screen(6, &["abc"]), &[1], 20 + quarter + 10);
        assert_eq!(pane.at(0, 1), (0, None), "2^30 + 10 ms old: cleared");
        assert_eq!(
            pane.at(0, 2),
            (at_ms(20 + quarter - 100), W),
            "110 ms old: kept"
        );
    }

    fn gap_ms() -> impl proptest::strategy::Strategy<Value = i64> {
        use proptest::prelude::*;
        prop_oneof![
            0i64..100,
            (1i64 << 29)..(1i64 << 31),
            (1i64 << 31)..(1i64 << 34)
        ]
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(128))]

        /// Whatever the idle gaps (0 to 2^34 ms), every stored birth is under 2^31 ms old
        /// at every frame, and a kept birth's wrapping age is its true age.
        #[test]
        fn no_stored_birth_is_ever_half_a_clock_period_old(
            steps in proptest::collection::vec(
                (gap_ms(), proptest::collection::vec((0usize..2, 0usize..6), 0..3)),
                1..24,
            ),
        ) {
            let mut pane = Pane::default();
            let mut lines = vec![vec![' '; 6]; 2];
            let mut truth: Vec<Option<i64>> = vec![None; 12];
            let mut ms = 1_000i64;
            for (step, (gap, writes)) in steps.into_iter().enumerate() {
                ms += gap;
                for (row, col) in writes {
                    let ch = &mut lines[row][col];
                    *ch = if *ch == ' ' || *ch == 'z' { 'a' } else { char::from(*ch as u8 + 1) };
                    truth[row * 6 + col] = (step > 0).then_some(ms);
                }
                let text: Vec<String> = lines.iter().map(|l| l.iter().collect()).collect();
                let refs: Vec<&str> = text.iter().map(String::as_str).collect();
                pane.show(&screen(6, &refs), &[1, 2], ms);
                let now = at_ms(ms);
                for (cell, born_at) in truth.iter().enumerate() {
                    let birth = word(&pane.texels, cell, 3);
                    if birth == 0 {
                        continue;
                    }
                    let age = now.wrapping_sub(birth);
                    proptest::prop_assert!(age < 1 << 31, "cell {}: {} ms old", cell, age);
                    if let Some(at) = born_at {
                        proptest::prop_assert!((i64::from(age) - (ms - at)).abs() <= 1, "cell {}", cell);
                    }
                }
            }
        }
    }

    /// A pane that showed `lines` one per frame on row ids `ids`: line i written at `born(i)`.
    fn grown(cols: usize, lines: &[&str], ids: &[u64]) -> Pane {
        let mut pane = Pane::default();
        let mut shown = vec![""; lines.len()];
        pane.show(&screen(cols, &shown), ids, 10);
        for (i, &line) in lines.iter().enumerate() {
            shown[i] = line;
            pane.show(&screen(cols, &shown), ids, born(i));
        }
        pane
    }

    fn born(line: usize) -> i64 {
        20 + 10 * line as i64
    }

    /// (birth, cause) of a cell of line `line` of `grown`.
    fn w(line: usize) -> (u32, Option<CellCause>) {
        (at_ms(born(line)), W)
    }

    #[test]
    fn a_region_scroll_keeps_short_lines() {
        // vim scrolls lines 1..=6 up by one (DECSTBM): their row ids are all replaced.
        let lines = [
            "status",
            "fn main() {",
            "    let x = 1;",
            "    if x {",
            "    }",
            "fi",
            "end",
            "~",
        ];
        let mut pane = grown(16, &lines, &[1, 2, 3, 4, 5, 6, 7, 8]);
        let after = [
            "status",
            "    let x = 1;",
            "    if x {",
            "    }",
            "fi",
            "end",
            "next",
            "~",
        ];
        pane.show(&screen(16, &after), &[1, 12, 13, 14, 15, 16, 17, 8], 200);
        assert_eq!(pane.at(1, 4), w(2), "a moved line keeps its birth");
        assert_eq!(pane.at(3, 4), w(4), "`}}`");
        assert_eq!(pane.at(4, 0), w(5), "`fi`");
        assert_eq!(pane.at(5, 2), w(6), "`end`");
        assert_eq!(pane.at(6, 0), (200, W), "the exposed line");
        assert_eq!(pane.at(0, 0), w(0), "the status line is not rewritten");

        // A relativenumber gutter: the digits change, the moved text keeps its births.
        let lines = ["1 alpha beta", "2 }", "3 fi", "4 gamma delta"];
        let mut pane = grown(16, &lines, &[1, 2, 3, 4]);
        pane.show(
            &screen(16, &["1 }", "2 fi", "3 gamma delta", "4 next"]),
            &[11, 12, 13, 14],
            200,
        );
        assert_eq!(pane.at(0, 2), w(1), "`}}` moved up");
        assert_eq!(pane.at(1, 2), w(2), "`fi` moved up");
        assert_eq!(pane.at(2, 4), w(3));
        assert_eq!(pane.at(0, 0), (200, W), "the digit changed");

        // A pane narrower than one chunk has no votes: moved lines are born again.
        let mut pane = grown(6, &["a b", "}", "fi", "x"], &[1, 2, 3, 4]);
        pane.show(&screen(6, &["a b", "fi", "x", "y"]), &[1, 12, 13, 14], 200);
        assert_eq!(pane.at(0, 0), w(0));
        assert_eq!(pane.at(1, 0), (200, W), "no chunk votes: born again");
    }

    #[test]
    fn partial_id_loss_searches_only_unexplained_rows() {
        let lines = ["alpha one", "bravo two", "charlie three", "delta four"];
        let mut pane = grown(16, &lines, &[1, 2, 3, 4]);
        let after = ["bravo two", "charlie three", "delta four", "echo"];
        let ages = pane.show(&screen(16, &after), &[2, 3, 99, 5], 200);
        assert_eq!(
            ages.work.searched_rows, 2,
            "the row that lost its id, and the new line"
        );
        // Old voting chunks: "alpha on", "bravo tw", "charlie ", "three", "delta fo".
        assert_eq!(ages.work.map_inserts, 5);
        // Plus the searched rows' voting chunks: "delta fo", "echo".
        assert_eq!(ages.work.chunk_hashes, 7);
        assert_eq!(pane.at(0, 0), w(1));
        assert_eq!(pane.at(2, 0), w(3), "found by the search");
        assert_eq!(pane.at(3, 0), (200, W));
    }

    #[test]
    fn chunks_with_fewer_than_three_characters_or_past_the_last_full_chunk_never_vote() {
        // Two characters in the only full chunk; "xyz" sits in columns 8..11 of 11.
        let lines = ["ab      xyz", "cd      uvw", "ef      rst"];
        let mut pane = grown(11, &lines, &[1, 2, 3]);
        let ages = pane.show(
            &screen(11, &["cd      uvw", "ef      rst", ""]),
            &[11, 12, 13],
            200,
        );
        assert_eq!(ages.work.candidates, 1, "only Δ = 0");
        assert_eq!(pane.at(0, 0), (200, W), "moved without a vote: born again");
        assert_eq!(pane.at(0, 9), (200, W));
    }

    #[test]
    fn wide_spacers_never_count_run_or_vote() {
        // Two wide characters fill four cells of the chunk but hold two non-blank cells.
        let mut pane = grown(8, &["中文", "日本", "x"], &[1, 2, 3]);
        let ages = pane.show(&screen(8, &["日本", "x", ""]), &[11, 12, 13], 200);
        assert_eq!(ages.work.candidates, 1, "no vote");
        assert_eq!(pane.at(0, 0), (200, W));
        assert_eq!(pane.at(0, 1), (200, W), "the spacer copies its first half");
        // One wide character in blanks under a voted shift: its spacer does not make a run.
        let lines = ["zzz", "        中", "", "WWWW WWWW WWWW"];
        let mut pane = grown(16, &lines, &[1, 2, 3, 4]);
        let after = ["abc     中", "        中", "WWWW WWWW WWWW", ""];
        pane.show(&screen(16, &after), &[90, 2, 4, 94], 200);
        assert_eq!(pane.at(0, 8), (200, W));
        assert_eq!(pane.at(0, 9), (200, W));
    }

    #[test]
    fn a_spacer_head_is_never_born() {
        let mut pane = Pane::default();
        pane.show(&screen(6, &["abcd", ""]), &[1, 2], 10);
        pane.show(&screen(6, &["abcde", ""]), &[1, 2], 20);
        // A wide character that did not fit in column 5 wrapped to the next row.
        let mut s = screen(6, &["abcde", "中"]);
        s.cell(0, 5).key = KEY_SPACER_HEAD;
        pane.show(&s, &[1, 2], 30);
        assert_eq!(pane.at(0, 5), (0, None), "not a copy of column 4");
        assert_eq!(pane.at(1, 1), (30, W), "a tail copies its first half");
        pane.force = vec![0];
        pane.show(&s, &[1, 2], 40);
        assert_eq!(pane.at(0, 5), (0, None), "searched or fast: still 0");
        pane.alt = true;
        pane.show(&s, &[1, 2], 50);
        assert_eq!(pane.at(0, 4), (50, SWAP));
        assert_eq!(pane.at(0, 5), (0, None), "a reveal");
    }

    #[test]
    fn the_tie_order_skips_rows_without_a_shift_and_counts_clean_rows_as_zero() {
        // Row 2 ties between +1 and +2 (votes favour +2): it follows row 0's +1, skipping
        // row 1, which has no shift. The duplicates' chunks are too sparse to vote, so each
        // keeps its own birth and the chosen shift shows.
        let lines = [
            "AAAA BBBB CCCC",
            "PPPP QQQQ RRRR",
            "SSSS TTTT UUUU",
            "du      du",
            "du      du",
            "EEEE FFFF GGGG",
            "HHHH IIII JJJJ",
            "KKKK LLLL MMMM",
        ];
        let mut pane = grown(16, &lines, &[1, 2, 3, 4, 5, 6, 7, 8]);
        let after = [
            "PPPP QQQQ RRRR",
            "zzzz yyyy xxxx",
            "du      du",
            "EEEE FFFF GGGG",
            "HHHH IIII JJJJ",
            "KKKK LLLL MMMM",
            "",
            "",
        ];
        pane.show(&screen(16, &after), &[30, 31, 32, 6, 7, 8, 36, 37], 200);
        assert_eq!(pane.at(0, 0), w(1), "+1, the only fit");
        assert_eq!(pane.at(1, 0), (200, W), "fresh: no shift");
        assert_eq!(
            pane.at(2, 0),
            w(3),
            "the band's +1, not the better-voted +2"
        );

        // Row 1 ties between 0 and +1 (votes favour +1, its id says +2): the clean row
        // above counts as 0.
        let lines = [
            "AAAA BBBB CCCC",
            "du      du",
            "du      du",
            "QQQQ RRRR SSSS",
            "EEEE FFFF GGGG",
            "HHHH IIII JJJJ",
            "",
        ];
        let mut pane = grown(16, &lines, &[1, 2, 3, 4, 5, 6, 7]);
        let after = [
            "AAAA BBBB CCCC",
            "du      du",
            "du      du",
            "EEEE FFFF GGGG",
            "HHHH IIII JJJJ",
            "",
            "",
        ];
        pane.force = vec![1];
        pane.show(&screen(16, &after), &[1, 4, 3, 5, 6, 50, 51], 200);
        assert_eq!(pane.at(1, 0), w(1), "kept at 0, after the clean row 0");
    }

    #[test]
    fn an_exposed_line_beside_a_duplicate_is_born() {
        let lines = [
            "one two three",
            "dup dup dup dup",
            "dup dup dup dup",
            "end of it all",
        ];
        let mut pane = grown(16, &lines, &[1, 2, 3, 4]);
        // Region scroll up by one; the exposed line repeats the duplicate.
        let after = [
            "dup dup dup dup",
            "dup dup dup dup",
            "end of it all",
            "dup dup dup dup",
        ];
        pane.show(&screen(16, &after), &[11, 12, 13, 14], 200);
        assert_eq!(pane.at(0, 0), w(1));
        assert_eq!(
            pane.at(1, 0),
            w(1),
            "unchanged at its row: it keeps that birth"
        );
        assert_eq!(pane.at(2, 0), w(3));
        assert_eq!(
            pane.at(3, 0),
            (200, W),
            "differs from the old line at its row: born"
        );
    }

    /// `len` capital letters starting at `seed * 7` (mod 26): different seeds below 26
    /// differ in every column.
    fn letters(seed: usize, len: usize) -> String {
        (0..len)
            .map(|i| char::from(b'A' + ((seed * 7 + i) % 26) as u8))
            .collect()
    }

    #[test]
    fn a_vertical_split_keeps_both_sides() {
        // 16 columns left, a separator, 16 right; the left pane scrolls up by one.
        let line = |left: usize, right: usize| {
            format!("{}│{}", letters(left, 16), letters(10 + right, 16))
        };
        let lines: Vec<String> = (0..4).map(|i| line(i, i)).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut pane = grown(33, &refs, &[1, 2, 3, 4]);
        let mut after: Vec<String> = (0..3).map(|i| line(i + 1, i)).collect();
        after.push(format!("{}│{}", letters(9, 16), letters(13, 16)));
        let refs: Vec<&str> = after.iter().map(String::as_str).collect();
        pane.show(&screen(33, &refs), &[1, 2, 3, 4], 200);
        for row in 0..3 {
            assert_eq!(pane.at(row, 0), w(row + 1), "left side moved up, row {row}");
            assert_eq!(pane.at(row, 17), w(row), "right side stayed, row {row}");
        }
        assert_eq!(pane.at(3, 0), (200, W), "the left pane's new line");
        assert_eq!(pane.at(3, 17), w(3));
    }

    #[test]
    fn a_lone_character_in_blanks_does_not_carry_through_a_run() {
        let lines = [
            "zzz",
            "        x",
            "qqq",
            "        x y",
            "WWWW WWWW WWWW",
            "",
        ];
        let mut pane = grown(16, &lines, &[1, 2, 3, 4, 5, 6]);
        let after = [
            "abc     x",
            "        x",
            "abc     x y",
            "WWWW WWWW WWWW",
            "",
            "",
        ];
        pane.show(&screen(16, &after), &[90, 2, 92, 5, 94, 95], 200);
        assert_eq!(
            pane.at(0, 8),
            (200, W),
            "one equal character under +1: no run"
        );
        assert_eq!(pane.at(2, 8), w(3), "two equal characters: the run carries");
        assert_eq!(pane.at(2, 10), w(3));
    }

    #[test]
    fn runs_apply_under_every_candidate_without_a_best_shift() {
        let lines = [
            "                p q",
            "        x y",
            "",
            "WWWW WWWW WWWW WWWW",
        ];
        let mut pane = grown(24, &lines, &[1, 2, 3, 4]);
        let after = [
            "abcdefghx y     p q",
            "        x y",
            "WWWW WWWW WWWW WWWW",
            "",
        ];
        pane.show(&screen(24, &after), &[90, 2, 4, 94], 200);
        assert_eq!(pane.at(0, 0), (200, W));
        assert_eq!(pane.at(0, 8), w(1), "a run under +1");
        assert_eq!(pane.at(0, 10), w(1));
        assert_eq!(pane.at(0, 16), w(0), "a run under 0");
        assert_eq!(pane.at(0, 18), w(0));
    }

    #[test]
    fn a_longer_run_wins_over_a_better_ranked_shorter_one() {
        // Row 0 has no best shift. "x y" carries under 0 (a run of 8) and under +1 (a run
        // of 16, through "p q"); 0 ranks better as row 0's d0, but the longer run wins.
        let lines = [
            "        x y",
            "        x y     p q",
            "",
            "WWWW WWWW WWWW WWWW",
        ];
        let mut pane = grown(24, &lines, &[1, 2, 3, 4]);
        let after = [
            "abcdefghx y     p q",
            "        x y     p q",
            "WWWW WWWW WWWW WWWW",
            "",
        ];
        pane.show(&screen(24, &after), &[90, 2, 4, 94], 200);
        assert_eq!(pane.at(0, 8), w(1), "from the longer run, under +1");
        assert_eq!(pane.at(0, 10), w(1));
        assert_eq!(pane.at(0, 16), w(1));
    }

    #[test]
    fn a_run_anchors_the_typed_path_when_no_shift_maps_the_cursor_row() {
        // The old cursor row 1 moved up into row 0, which has no best shift: its only run,
        // under +1, maps it. Row 1 is rewritten and maps nothing.
        let lines = ["", "        x y     p q", "", "WWWW WWWW WWWW WWWW"];
        let mut pane = grown(24, &lines, &[1, 2, 3, 4]);
        pane.cursor = Some((1, 19));
        pane.show(&screen(24, &lines), &[1, 2, 3, 4], 100);
        pane.key_ms = Some(195);
        pane.cursor = Some((0, 20));
        let after = ["abcdefghx y     p qr", "zzzz", "WWWW WWWW WWWW WWWW", ""];
        pane.show(&screen(24, &after), &[90, 91, 4, 94], 200);
        assert_eq!(pane.at(0, 8), w(1), "the run carries");
        assert_eq!(pane.at(0, 19), (200, T), "on the path from the run's row");
        assert_eq!(pane.at(0, 0), (200, W), "off the path");
    }

    #[test]
    fn a_run_carry_never_leaks_into_a_later_fast_path_row() {
        let lines = [
            "                p q",
            "        x y",
            "",
            "WWWW WWWW WWWW WWWW",
        ];
        let mut pane = grown(24, &lines, &[1, 2, 3, 4]);
        let after = [
            "abcdefghx y     p q",
            "        x y",
            "WWWW WWWW WWWW WWWW",
            "",
        ];
        pane.show(&screen(24, &after), &[90, 2, 4, 94], 200);
        assert_eq!(pane.at(0, 16), w(0), "a run under 0 carried 'p'");
        // Same id, one character changed: the fast path, where last frame's run means nothing.
        let after = [
            "abcdefghx y     z q",
            "        x y",
            "WWWW WWWW WWWW WWWW",
            "",
        ];
        let ages = pane.show(&screen(24, &after), &[90, 2, 4, 94], 300);
        assert_eq!(ages.work.searched_rows, 0);
        assert_eq!(
            pane.at(0, 16),
            (300, W),
            "'z' is born, not carried from 'p'"
        );
        assert_eq!(pane.at(0, 18), w(0));
    }

    /// Cost guard: `begin` must not touch per-cell scratch (an O(cells) clear every frame
    /// that the work counters cannot see); only searched rows rewrite `run_shift`.
    #[test]
    fn begin_leaves_per_cell_scratch_alone() {
        let lines = [
            "                p q",
            "        x y",
            "",
            "WWWW WWWW WWWW WWWW",
        ];
        let mut pane = grown(24, &lines, &[1, 2, 3, 4]);
        let after = [
            "abcdefghx y     p q",
            "        x y",
            "WWWW WWWW WWWW WWWW",
            "",
        ];
        pane.show(&screen(24, &after), &[90, 2, 4, 94], 200);
        let runs = pane.age.run_shift.clone();
        assert!(runs.iter().any(Option::is_some));
        let ids: Vec<[u64; 2]> = [90, 2, 4, 94].map(|id| [id, 1]).to_vec();
        pane.age.begin(
            &ids,
            24,
            4,
            false,
            None,
            AgeClock {
                now_us: 300_000,
                ..AgeClock::default()
            },
        );
        assert_eq!(pane.age.run_shift, runs);
    }

    #[test]
    fn a_shift_explaining_no_non_blank_cell_is_never_the_best() {
        // Row 0 is cleared: under the scroll's +1 it maps an all-blank old row, which carries
        // nothing and so explains nothing.
        let mut pane = grown(16, &["abcdefghij", "", "xyz"], &[1, 2, 3]);
        pane.scroll = Some(Some(1));
        let ages = pane.show(&screen(16, &["", "", "xyz"]), &[1, 2, 3], 200);
        assert_eq!(ages.work.searched_rows, 1);
        assert_eq!(pane.age.rows[0].shift, None);
    }

    #[test]
    fn shift_zero_never_takes_a_voted_candidate_slot() {
        // Rows 0–3 are edited in place (votes for 0), bands at +1 and +2 keep their ids, and
        // row 8 shows old row 11 (+3) under a new id, found only by its chunk vote.
        let lines: Vec<String> = (0..12).map(|i| letters(i, 16)).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let ids: Vec<u64> = (1..=12).collect();
        let mut pane = grown(16, &refs, &ids);
        let mut after: Vec<String> = (0..4).map(|i| format!("zz{}", &lines[i][2..])).collect();
        after.extend([5, 6, 8, 9, 11].map(|i| lines[i].clone()));
        after.resize(12, String::new());
        let refs: Vec<&str> = after.iter().map(String::as_str).collect();
        let ages = pane.show(
            &screen(16, &refs),
            &[1, 2, 3, 4, 6, 7, 9, 10, 50, 51, 52, 53],
            500,
        );
        assert_eq!(
            ages.work.candidates,
            VOTED + 1,
            "three voted shifts, then 0"
        );
        assert_eq!(pane.at(0, 0), (500, W), "an edited cell");
        assert_eq!(pane.at(0, 5), w(0));
        assert_eq!(pane.at(4, 5), w(5), "+1");
        assert_eq!(pane.at(6, 5), w(8), "+2");
        assert_eq!(pane.at(8, 5), w(11), "+3, from its chunk vote alone");
    }

    const SCROLLED: Option<CellCause> = Some(CellCause::Scrolled);

    #[test]
    fn user_scroll_reveals_unmapped_cells_as_scrolled() {
        let mut pane = grown(
            16,
            &["bravo two", "charlie three", "delta four"],
            &[2, 3, 4],
        );
        pane.scroll = Some(Some(-1));
        let after = ["alpha one", "bravo two", "charlie threx"];
        let ages = pane.show(&screen(16, &after), &[1, 2, 3], 200);
        assert_eq!(pane.at(0, 0), (200, SCROLLED), "revealed from history");
        assert_eq!(pane.at(1, 0), w(0), "shown text keeps its birth");
        assert_eq!(pane.at(2, 0), w(1));
        assert_eq!(
            pane.at(2, 12),
            (200, W),
            "an aligned row whose character changed is written"
        );
        assert!(ages.births.contains(CellCause::Scrolled));

        // Row ids lost and no chunk votes: the scroll's own shift aligns the short lines.
        let mut pane = grown(16, &["ab", "cd", "ef"], &[1, 2, 3]);
        pane.scroll = Some(Some(-1));
        pane.show(&screen(16, &["zz", "ab", "cd"]), &[21, 22, 23], 200);
        assert_eq!(pane.at(0, 0), (200, SCROLLED));
        assert_eq!(pane.at(1, 0), w(0), "aligned by the scroll shift");
        assert_eq!(pane.at(2, 1), w(1));
    }

    /// **[not red: guards the other side of the rule; passes before and after this task.]**
    #[test]
    fn output_while_scrolled_up_is_never_scrolled() {
        let mut pane = grown(16, &["bravo two", "charlie three"], &[2, 3]);
        let ages = pane.show(&screen(16, &["xray nine", "yankee ten"]), &[7, 8], 200);
        assert_eq!(pane.at(0, 0), (200, W), "no viewport move: output");
        assert!(!ages.births.contains(CellCause::Scrolled));
    }

    /// A two-row pane with a "$ " prompt and the cursor after it, first shown at 10.
    fn prompt(cols: usize) -> Pane {
        let mut pane = Pane {
            cursor: Some((0, 2)),
            ..Pane::default()
        };
        pane.show(&screen(cols, &["$ ", ""]), &[1, 2], 10);
        pane
    }

    #[test]
    fn typing_forward_and_backward_uses_half_open_paths() {
        let mut pane = prompt(16);
        pane.key_ms = Some(25);
        pane.cursor = Some((0, 3));
        pane.show(&screen(16, &["$ l", ""]), &[1, 2], 30);
        assert_eq!(pane.at(0, 2), (30, T), "on [old, new)");
        pane.key_ms = Some(35);
        pane.cursor = Some((0, 5));
        pane.show(&screen(16, &["$ lsx", ""]), &[1, 2], 40);
        assert_eq!(pane.at(0, 3), (40, T));
        assert_eq!(pane.at(0, 4), (40, T));
        pane.key_ms = Some(45);
        pane.cursor = Some((0, 6));
        pane.show(&screen(16, &["$ lsxyz", ""]), &[1, 2], 50);
        assert_eq!(pane.at(0, 5), (50, T));
        assert_eq!(
            pane.at(0, 6),
            (50, W),
            "the new cursor cell is outside [old, new)"
        );
        pane.key_ms = Some(55);
        pane.cursor = Some((0, 4));
        pane.show(&screen(16, &["$ lsQyz", ""]), &[1, 2], 60);
        assert_eq!(pane.at(0, 4), (60, T), "moving back: [new, old)");
    }

    #[test]
    fn a_still_cursor_types_only_its_own_cell() {
        // "$ ab" on 4 columns: the cursor stays in the last column with a pending wrap.
        let mut pane = prompt(4);
        pane.key_ms = Some(25);
        pane.cursor = Some((0, 3));
        pane.show(&screen(4, &["$ a", ""]), &[1, 2], 30);
        pane.key_ms = Some(35);
        pane.show(&screen(4, &["$ ab", "x"]), &[1, 2], 40);
        assert_eq!(pane.at(0, 3), (40, T), "the cursor's own cell");
        assert_eq!(pane.at(1, 0), (40, W), "off the one-cell path");
        pane.show(&screen(4, &["$ aQ", ""]), &[1, 2], 300);
        assert_eq!(pane.at(0, 3), (300, W), "the key window closed");
    }

    #[test]
    fn keys_that_fill_the_last_column_end_the_path_after_it() {
        // "$ " on 4 columns, then "ab" in one frame: the cursor stays on b, pending a wrap.
        let mut pane = prompt(4);
        pane.key_ms = Some(25);
        pane.cursor = Some((0, 3));
        pane.pending = true;
        pane.show(&screen(4, &["$ ab", ""]), &[1, 2], 30);
        assert_eq!(pane.at(0, 2), (30, T));
        assert_eq!(pane.at(0, 3), (30, T), "the cursor cell, before its wrap");
        // The next key wraps: the path starts after the old cursor cell.
        pane.key_ms = Some(35);
        pane.cursor = Some((1, 1));
        pane.pending = false;
        pane.show(&screen(4, &["$ ab", "c"]), &[1, 2], 40);
        assert_eq!(pane.at(1, 0), (40, T));
        assert_eq!(pane.at(0, 3), (30, T), "kept");
    }

    #[test]
    fn typing_along_an_autosuggestion_is_typed() {
        let mut pane = prompt(16);
        let mut s = screen(16, &["$ git status", ""]);
        for col in 2..12 {
            s.cell(0, col).text = GREY;
        }
        pane.show(&s, &[1, 2], 20);
        assert_eq!(pane.at(0, 6), (20, W), "the suggestion appears: written");
        s.cell(0, 2).text = PLAIN;
        pane.key_ms = Some(25);
        pane.cursor = Some((0, 3));
        pane.show(&s, &[1, 2], 30);
        assert_eq!(
            pane.at(0, 2),
            (30, T),
            "an accepted character: colour change on the path"
        );
        assert_eq!(pane.at(0, 6), (20, W), "the rest keeps its birth");
        s.cell(0, 3).text = PLAIN;
        pane.key_ms = Some(35);
        pane.cursor = Some((0, 4));
        pane.show(&s, &[1, 2], 40);
        assert_eq!(pane.at(0, 3), (40, T));
    }

    #[test]
    fn a_change_off_the_path_is_written_while_typing() {
        let mut pane = prompt(16);
        pane.key_ms = Some(25);
        pane.cursor = Some((0, 3));
        pane.show(&screen(16, &["$ l", "clock 12:01"]), &[1, 2], 30);
        assert_eq!(pane.at(0, 2), (30, T));
        assert_eq!(pane.at(1, 0), (30, W));
    }

    #[test]
    fn a_change_after_the_typed_window_is_written() {
        let mut pane = prompt(16);
        pane.key_ms = Some(10);
        pane.cursor = Some((0, 3));
        pane.show(&screen(16, &["$ l", ""]), &[1, 2], 10 + TYPED_WINDOW_MS + 1);
        assert_eq!(pane.at(0, 2), (at_ms(10 + TYPED_WINDOW_MS + 1), W));
        let mut pane = prompt(16);
        pane.key_ms = Some(10);
        pane.cursor = Some((0, 3));
        pane.show(&screen(16, &["$ l", ""]), &[1, 2], 10 + TYPED_WINDOW_MS);
        assert_eq!(
            pane.at(0, 2),
            (at_ms(10 + TYPED_WINDOW_MS), T),
            "the window's last ms"
        );
    }

    #[test]
    fn a_cursor_jump_past_the_path_limit_is_written() {
        let mut pane = prompt(40);
        pane.key_ms = Some(25);
        pane.cursor = Some((0, 2 + TYPED_PATH_MAX + 1));
        pane.show(&screen(40, &["$ x", ""]), &[1, 2], 30);
        assert_eq!(pane.at(0, 2), (30, W), "33 cells: no path");
        let mut pane = prompt(40);
        pane.key_ms = Some(25);
        pane.cursor = Some((0, 2 + TYPED_PATH_MAX));
        pane.show(&screen(40, &["$ x", ""]), &[1, 2], 30);
        assert_eq!(pane.at(0, 2), (30, T), "32 cells: still a path");
    }

    #[test]
    fn an_unmapped_cursor_row_opens_no_path() {
        let mut pane = prompt(16);
        pane.key_ms = Some(25);
        pane.cursor = Some((0, 3));
        // The cursor's old row is replaced: a new id and nothing in common.
        pane.show(&screen(16, &["#!x", ""]), &[9, 2], 30);
        assert_eq!(pane.at(0, 2), (30, W));
    }

    #[test]
    fn the_cursor_row_mapped_by_a_shift_wins_over_runs_then_the_topmost() {
        // Row 0 maps the old cursor row 1 through a run, row 1 through its own shift.
        let lines = ["zzzz", "$ a     x y", "", "WWWW WWWW WWWW"];
        let mut pane = grown(16, &lines, &[1, 2, 3, 4]);
        pane.cursor = Some((1, 3));
        pane.show(&screen(16, &lines), &[1, 2, 3, 4], 100);
        pane.key_ms = Some(195);
        pane.cursor = Some((1, 4));
        let after = ["abcd    x y", "$ ab    x y", "WWWW WWWW WWWW", ""];
        pane.show(&screen(16, &after), &[90, 2, 4, 94], 200);
        assert_eq!(pane.at(1, 3), (200, T));
        assert_eq!(
            pane.at(0, 3),
            (200, W),
            "row 0's run does not anchor the path"
        );

        // Two rows map the old cursor row by their shifts: the topmost anchors the path.
        let lines = ["zzzz zzzz zzzz", "$ a  qqqq rrrr"];
        let mut pane = grown(16, &lines, &[1, 2]);
        pane.cursor = Some((1, 3));
        pane.show(&screen(16, &lines), &[1, 2], 100);
        pane.key_ms = Some(195);
        pane.cursor = Some((1, 4));
        pane.show(
            &screen(16, &["$ a  qqqq rrrQ", "$ ab qqqq rrrr"]),
            &[90, 2],
            200,
        );
        assert_eq!(
            pane.at(0, 13),
            (200, T),
            "on the path from row 0's cursor cell"
        );
        assert_eq!(pane.at(1, 3), (200, T));
    }

    #[test]
    fn typing_that_scrolls_the_screen_is_still_typed() {
        let lines = ["one", "two", "$ abcde"];
        let mut pane = grown(8, &lines, &[1, 2, 3]);
        pane.cursor = Some((2, 7));
        pane.show(&screen(8, &lines), &[1, 2, 3], 100);
        pane.key_ms = Some(195);
        pane.cursor = Some((2, 1));
        pane.show(&screen(8, &["two", "$ abcdeg", "h"]), &[2, 3, 4], 200);
        assert_eq!(
            pane.at(1, 7),
            (200, T),
            "typed at the old cursor, then moved up"
        );
        assert_eq!(pane.at(2, 0), (200, T), "typed on the new line");
        assert_eq!(pane.at(1, 2), w(2), "the line moved up with its birth");
    }

    #[test]
    fn cells_born_in_the_paste_window_are_pasted_anywhere() {
        let mut pane = grown(16, &["alpha one", "bravo two", ""], &[1, 2, 3]);
        pane.paste = true;
        let after = ["bravo two", "pasted text", "more of it"];
        let ages = pane.show(&screen(16, &after), &[2, 3, 4], 200);
        assert_eq!(pane.at(0, 0), w(1), "moved text keeps its birth");
        assert_eq!(pane.at(1, 0), (200, P));
        assert_eq!(pane.at(2, 0), (200, P), "a multi-line paste that scrolls");
        assert_eq!(ages.births, CauseSet::EMPTY.with(CellCause::Pasted));
    }

    proptest::proptest! {
        /// Born-cell causes follow swap > scrolled (no mapped old cell) > pasted > typed > written.
        #[test]
        fn pasted_outranks_typed_and_scrolled_outranks_pasted(
            (paste, typed, scrolled, swap) in proptest::prelude::any::<(bool, bool, bool, bool)>(),
        ) {
            // A key typed at a prompt: its row is mapped, so the cell is never scrolled.
            let mut pane = prompt(16);
            pane.paste = paste;
            pane.key_ms = typed.then_some(25);
            pane.alt = swap;
            pane.cursor = Some((0, 3));
            if scrolled {
                pane.scroll = Some(None);
            }
            pane.show(&screen(16, &["$ l", ""]), &[1, 2], 30);
            let expected = if swap {
                CellCause::Swap
            } else if paste {
                CellCause::Pasted
            } else if typed {
                CellCause::Typed
            } else {
                CellCause::Written
            };
            proptest::prop_assert_eq!(pane.at(0, 2), (30, Some(expected)));
            // A row from history: no mapped old cell.
            let mut pane = grown(16, &["bravo two"], &[2]);
            pane.paste = paste;
            pane.key_ms = typed.then_some(195);
            pane.alt = swap;
            if scrolled {
                pane.scroll = Some(Some(-1));
            }
            pane.show(&screen(16, &["alpha one"]), &[1], 200);
            let expected = if swap {
                CellCause::Swap
            } else if scrolled {
                CellCause::Scrolled
            } else if paste {
                CellCause::Pasted
            } else {
                CellCause::Written
            };
            proptest::prop_assert_eq!(pane.at(0, 0), (200, Some(expected)));
        }
    }

    fn typed_cell(col: u32, row: u32, birth_ms: u32) -> TypedCell {
        TypedCell { col, row, birth_ms }
    }

    #[test]
    fn pasted_cells_never_enter_the_typed_list() {
        let mut pane = prompt(16);
        pane.key_ms = Some(25);
        pane.paste = true;
        pane.cursor = Some((0, 4));
        let ages = pane.show(&screen(16, &["$ ls", ""]), &[1, 2], 30);
        assert_eq!(pane.at(0, 2), (30, P));
        assert!(ages.typed.is_empty());
    }

    #[test]
    fn the_typed_list_follows_scrolling_and_drops_cells_that_left() {
        let mut pane = Pane {
            cursor: Some((2, 2)),
            ..Pane::default()
        };
        pane.show(&screen(16, &["", "", "$ "]), &[1, 2, 3], 10);
        pane.key_ms = Some(25);
        pane.cursor = Some((2, 4));
        let ages = pane.show(&screen(16, &["", "", "$ ls"]), &[1, 2, 3], 30);
        assert_eq!(
            ages.typed.as_slice(),
            [typed_cell(3, 2, 30), typed_cell(2, 2, 30)]
        );
        pane.key_ms = None;
        pane.cursor = Some((2, 0));
        let ages = pane.show(&screen(16, &["", "$ ls", "out"]), &[2, 3, 4], 300);
        assert_eq!(
            ages.typed.as_slice(),
            [typed_cell(3, 1, 30), typed_cell(2, 1, 30)],
            "followed"
        );
        let ages = pane.show(&screen(16, &["$ ls", "out", "more"]), &[3, 4, 5], 310);
        assert_eq!(
            ages.typed.as_slice(),
            [typed_cell(3, 0, 30), typed_cell(2, 0, 30)]
        );
        let ages = pane.show(&screen(16, &["out", "more", "again"]), &[4, 5, 6], 320);
        assert!(ages.typed.is_empty(), "the typed cells left the view");
    }

    #[test]
    fn rows_with_more_typed_cells_than_the_list_give_their_youngest() {
        // 24 characters typed one per frame on row 0, then 20 on row 1, then a burst of
        // three at once: the list mixes both rows, then breaks the burst's tie by column.
        const COLS: usize = 32;
        let mut pane = Pane::default();
        let mut text = vec![' '; COLS * 2];
        let mut typed: Vec<(i64, usize)> = Vec::new();
        let mut ms = 100;
        pane.cursor = Some((0, 0));
        let show = |pane: &mut Pane, text: &[char], ms: i64| {
            let lines: Vec<String> = text.chunks(COLS).map(|r| r.iter().collect()).collect();
            let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
            pane.show(&screen(COLS, &refs), &[1, 2], ms)
        };
        show(&mut pane, &text, ms);
        let cells: Vec<Vec<usize>> = (0..24)
            .map(|c| vec![c])
            .chain((COLS..COLS + 20).map(|c| vec![c]))
            .chain([vec![COLS + 20, COLS + 21, COLS + 22]])
            .collect();
        for burst in cells {
            ms += 10;
            for &cell in &burst {
                text[cell] = char::from(b'a' + (cell % 26) as u8);
                typed.push((ms, cell));
            }
            let last = burst[burst.len() - 1] + 1;
            pane.cursor = Some((last / COLS, last % COLS));
            pane.key_ms = Some(ms);
            let ages = show(&mut pane, &text, ms);
            let mut expected = typed.clone();
            expected.sort_by_key(|&(birth, cell)| {
                (Reverse(birth), Reverse(cell / COLS), Reverse(cell % COLS))
            });
            let expected: Vec<TypedCell> = expected
                .iter()
                .take(TYPED_LIST_LEN)
                .map(|&(birth, cell)| {
                    typed_cell((cell % COLS) as u32, (cell / COLS) as u32, at_ms(birth))
                })
                .collect();
            assert_eq!(ages.typed.as_slice(), expected.as_slice(), "at {ms} ms");
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(128))]

        /// The typed list is the 16 youngest typed cells on screen, birth descending, then row,
        /// then column descending.
        #[test]
        fn the_typed_list_holds_the_youngest_typed_cells_newest_first(
            frames in proptest::collection::vec((0usize..4, 1i64..30), 1..30),
        ) {
            const COLS: usize = 12;
            const ROWS: usize = 4;
            let ids = [1, 2, 3, 4];
            let show = |pane: &mut Pane, text: &[char], ms: i64| {
                let lines: Vec<String> = text.chunks(COLS).map(|r| r.iter().collect()).collect();
                let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
                pane.show(&screen(COLS, &refs), &ids, ms)
            };
            let mut pane = Pane::default();
            let mut text = vec![' '; COLS * ROWS];
            let (mut at, mut ms) = (0usize, 100i64);
            let mut typed: Vec<(i64, usize)> = Vec::new();
            pane.cursor = Some((0, 0));
            show(&mut pane, &text, ms);
            for (count, gap) in frames {
                ms += gap;
                let end = (at + count).min(COLS * ROWS - 1);
                for (cell, ch) in text.iter_mut().enumerate().take(end).skip(at) {
                    *ch = char::from(b'a' + (cell % 26) as u8);
                    typed.push((ms, cell));
                }
                at = end;
                pane.cursor = Some((at / COLS, at % COLS));
                pane.key_ms = Some(ms);
                let ages = show(&mut pane, &text, ms);
                let mut expected = typed.clone();
                expected.sort_by_key(|&(birth, cell)| {
                    (Reverse(birth), Reverse(cell / COLS), Reverse(cell % COLS))
                });
                let expected: Vec<TypedCell> = expected
                    .iter()
                    .take(TYPED_LIST_LEN)
                    .map(|&(birth, cell)| typed_cell((cell % COLS) as u32, (cell / COLS) as u32, at_ms(birth)))
                    .collect();
                proptest::prop_assert_eq!(ages.typed.as_slice(), expected.as_slice());
            }
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

        /// A row with a matched id and fewer than 8 differing cells, or without one and fewer
        /// than min(8, ⌈N/2⌉), never searches; any other row does.
        #[test]
        fn the_fast_path_never_searches_below_its_limit(
            old in proptest::collection::vec(proptest::sample::select(vec![' ', 'a', 'b', 'c', '}']), 24),
            edits in proptest::collection::vec(
                (0usize..24, proptest::sample::select(vec![' ', 'x', 'y', '}'])),
                0..14,
            ),
            keep_id in proptest::bool::ANY,
        ) {
            let mut new = old.clone();
            for (col, ch) in edits {
                new[col] = ch;
            }
            let (old_line, new_line): (String, String) = (old.iter().collect(), new.iter().collect());
            let mut pane = Pane::default();
            pane.show(&screen(24, &[old_line.as_str()]), &[1], 10);
            pane.force = vec![0];
            let ages = pane.show(&screen(24, &[new_line.as_str()]), &[if keep_id { 1 } else { 2 }], 20);
            let pairs = || old.iter().zip(&new).filter(|(o, n)| **o != ' ' || **n != ' ');
            let non_blank = pairs().count();
            let differ = pairs().filter(|(o, n)| o != n).count();
            let limit = if keep_id { SEARCH_MIN } else { SEARCH_MIN.min(non_blank.div_ceil(2)) };
            let fast = differ == 0 || differ < limit;
            proptest::prop_assert_eq!(ages.work.searched_rows, usize::from(!fast));
        }
    }

    #[test]
    fn alignment_work_stays_within_the_cost_bounds_on_adversary_pages() {
        const COLS: usize = 200;
        const ROWS: usize = 50;
        type Page = fn(usize, usize, usize) -> char;
        let pages: [(&str, Page); 4] = [
            (
                "all identical",
                |_, _, c| if c % 2 == 0 { 'a' } else { 'b' },
            ),
            ("all distinct", |f, r, c| {
                char::from_u32(0x100 + ((f * 7 + r * 13 + c * 3) % 2000) as u32).unwrap_or('x')
            }),
            ("colliding chunks", |f, r, c| {
                if (c + r + f) % 9 == 0 {
                    'z'
                } else {
                    char::from(b"abcdefgh"[c % 8])
                }
            }),
            ("alternating shifts", |f, r, c| {
                let src = if r % 2 == 0 { r + f } else { r.wrapping_sub(f) };
                char::from(b'a' + (src.wrapping_mul(31).wrapping_add(c) % 26) as u8)
            }),
        ];
        for (name, page) in pages {
            let mut pane = Pane::default();
            for frame in 0..6 {
                let lines: Vec<String> = (0..ROWS)
                    .map(|r| (0..COLS).map(|c| page(frame, r, c)).collect())
                    .collect();
                let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
                let ids: Vec<u64> = (0..ROWS as u64)
                    .map(|r| 1000 * frame as u64 + r + 1)
                    .collect();
                pane.force = (0..ROWS).collect();
                let ages = pane.show(&screen(COLS, &refs), &ids, 10 * (frame as i64 + 1));
                assert!(
                    ages.work.within_bounds(COLS * ROWS),
                    "{name}, frame {frame}: {:?}",
                    ages.work
                );
                if frame > 0 && name != "all identical" {
                    // Every page but the identical one changes enough cells to search.
                    assert!(ages.work.searched_rows > 0, "{name}: the page must search");
                }
            }
        }
    }
}
