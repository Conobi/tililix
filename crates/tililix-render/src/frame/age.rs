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
/// redaction never change it; 0 and 32 are the blank characters. A Kitty image placeholder
/// is the exception: it draws no text, so it keys as blank, not as a grapheme of its
/// diacritics.
pub fn cell_key(cell: &Cell) -> u32 {
    if cell.is_image_placeholder() {
        return 0;
    }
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
    /// A background reflow re-laid rows this frame shows: cells with no old cell to carry
    /// from moved, they were not written (no birth). Frame-wide: a real write in the same
    /// frame gets no birth animation either, the trade for never animating moved cells.
    pub relayout: bool,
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
        // A rewritten row no shift or run explains (a suggestion wiped around the typed
        // word) is still the same line when its id matched: the cursor's row, nothing more.
        let by_id = |(r, a): (usize, &RowAlign)| {
            a.rewritten && a.shift.is_none() && a.from_id && self.old_row(r, a.d0) == Some(old)
        };
        let rows = || self.rows.iter().enumerate();
        rows()
            .position(shifted)
            .or_else(|| rows().position(by_run))
            .or_else(|| rows().position(by_id))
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
                                self.born(Some(CellCause::Typed), frame)
                            } else {
                                (frame.retire(old.birth), stored_cause(old.back))
                            }
                        }
                        None => match self.typed_survivor(cell, row, &align, frame, texels, keys) {
                            Some(kept) => kept,
                            None => {
                                let cause = born_cause(frame, align.shift.is_none(), on_path);
                                self.born(cause, frame)
                            }
                        },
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

    /// The birth and cause a typed cell keeps when its row was rewritten around it (a
    /// suggestion wiped, a highlight redrawn) and no shift or run maps it: the same character
    /// at the same place in the id-matched row, born typed, while a key-path write is recent
    /// and no paste is open. Only typed cells: a chance match elsewhere stays a new birth.
    fn typed_survivor(
        &self,
        cell: usize,
        row: usize,
        align: &RowAlign,
        frame: &Frame,
        texels: &[u8],
        keys: &[u32],
    ) -> Option<(u32, u32)> {
        let key_us = frame.clock.typed_key_us?;
        if frame.clock.paste_open
            || !align.from_id
            || self.eq0.get(cell) != Some(&true)
            || frame.clock.now_us.saturating_sub(key_us) > TYPED_WINDOW_MS * 1000
        {
            return None;
        }
        let cols = self.width();
        let src = self.old_row(row, align.d0)? * cols + cell % cols;
        let old = self.old(texels, keys, src);
        let cause = stored_cause(old.back);
        (cause == CellCause::Typed.index() as u32).then(|| (frame.retire(old.birth), cause))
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

    /// A birth now with `cause`, recorded for the frame's report; no birth for an unknown one.
    fn born(&mut self, cause: Option<CellCause>, frame: &Frame) -> (u32, u32) {
        let Some(cause) = cause else {
            return (0, 0);
        };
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
                        _ => match if on_path { born_on } else { born_off } {
                            Some(cause) => {
                                births.insert(cause);
                                (frame.now_ms, bits(cause))
                            }
                            None => (0, 0),
                        },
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

/// The cause of a cell born now on a non-reveal frame: unknown (`None`) when a background
/// reflow re-laid the rows, else scrolled (the view moved and the cell has no mapped old
/// cell) > pasted (the paste window is open) > typed (on the typed path) > written. Swap is
/// decided earlier, by the reveal.
fn born_cause(frame: &Frame, unmapped: bool, on_path: bool) -> Option<CellCause> {
    Some(if frame.clock.relayout {
        return None;
    } else if frame.scrolled && unmapped {
        CellCause::Scrolled
    } else if frame.clock.paste_open {
        CellCause::Pasted
    } else if on_path {
        CellCause::Typed
    } else {
        CellCause::Written
    })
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
    fn an_image_placeholder_cell_is_blank_whatever_its_diacritics() {
        let placeholder = cell(
            Cell::IMAGE_PLACEHOLDER,
            CellFlags::HAS_EXTRA,
            Some(&[Cell::IMAGE_PLACEHOLDER, '\u{305}', '\u{30D}']),
        );
        assert_eq!(cell_key(&placeholder), 0);
        assert_eq!(
            cell_key(&cell('a', CellFlags::empty(), None)),
            u32::from('a')
        );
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
        /// The row ids of the last frame shown.
        last_ids: Vec<[u64; 2]>,
        /// The cursor has a pending wrap.
        pending: bool,
        /// Set before a frame that shows rows a background reflow re-laid.
        relayout: bool,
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
                relayout: std::mem::take(&mut self.relayout),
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
            self.last_ids = ids;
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
    fn a_relayout_frame_gives_changed_cells_no_birth_and_starts_no_animation() {
        let mut pane = ab();
        pane.relayout = true;
        let ages = pane.show(&screen(6, &["ax"]), &[1], 30);
        assert_eq!(pane.at(0, 1), (0, None), "unknown, not written");
        assert_eq!(pane.at(0, 0), (0, None));
        assert!(ages.births.is_empty(), "no birth means no animation");
        // The flag is for that frame only: the next change is a write again.
        let ages = pane.show(&screen(6, &["ay"]), &[1], 40);
        assert_eq!(pane.at(0, 1), (40, W));
        assert_eq!(ages.births, CauseSet::EMPTY.with(CellCause::Written));
    }

    /// A 2-row pane that showed blanks at 10 (unknown) and "c" below "ab" at 20: 'c' born at 20.
    fn abc() -> Pane {
        let mut pane = Pane::default();
        pane.show(&screen(6, &["ab", ""]), &[1, 2], 10);
        pane.show(&screen(6, &["ab", "c"]), &[1, 2], 20);
        pane
    }

    #[test]
    fn a_relayout_keeps_the_births_of_cells_that_did_not_change() {
        let mut pane = abc();
        assert_eq!(pane.at(1, 0), (20, W));
        pane.relayout = true;
        pane.show(&screen(6, &["ab", "cz"]), &[1, 2], 30);
        assert_eq!(pane.at(1, 0), (20, W), "'c' was already there");
        assert_eq!(pane.at(1, 1), (0, None), "a new cell is unknown");
    }

    #[test]
    fn a_frame_that_is_not_a_relayout_behaves_as_before() {
        let mut pane = abc();
        let ages = pane.show(&screen(6, &["ab", "cz"]), &[1, 2], 30);
        assert_eq!(pane.at(1, 1), (30, W));
        assert_eq!(ages.births, CauseSet::EMPTY.with(CellCause::Written));
    }

    #[test]
    fn a_resize_frame_stays_a_swap_even_when_marked_relayout() {
        let mut pane = Pane::default();
        pane.show(&screen(4, &["ab"]), &[1], 10);
        pane.relayout = true;
        pane.show(&screen(5, &["ab"]), &[1], 20);
        assert_eq!(pane.at(0, 0), (20, SWAP));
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

    #[test]
    fn equally_carried_shifts_prefer_the_one_with_more_votes() {
        // Old rows 3 and 4 hold the same line; new row 2 shows it under a new id, so +1 and
        // +2 carry it equally. Ids vote +1 once and +2 twice; |Δ| alone would pick +1.
        let old = [
            "zzzz", "yyyy", "QWERTYUI", "dupe xyz", "dupe xyz", "", "", "",
        ];
        let mut pane = Pane::default();
        pane.show(&screen(8, &old), &[1, 2, 3, 4, 5, 6, 7, 8], 10);
        let new = ["zzzz", "yyyy", "dupe xyz", "", "", "", "", ""];
        pane.force = (2..8).collect();
        pane.show(&screen(8, &new), &[1, 2, 99, 5, 7, 8, 96, 97], 20);
        assert_eq!(pane.age.candidates, [2, 1, 0]);
        assert!(!pane.age.rows[2].fast, "row 2 searches");
        assert_eq!(pane.age.rows[2].shift, Some(2));
    }

    #[test]
    fn equally_voted_shifts_rank_by_smaller_magnitude_then_smaller_shift() {
        let lines: Vec<String> = (0..8).map(|i| format!("row{i}")).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut pane = Pane::default();
        pane.show(&screen(8, &refs), &[1, 2, 3, 4, 5, 6, 7, 8], 10);
        // One id vote each for +1, -1, +2 and -2; row 5 searches with no chunk vote.
        let mut after = refs.clone();
        after[5] = "XYZWVUTS";
        pane.force = (0..8).collect();
        pane.show(&screen(8, &after), &[2, 1, 5, 2, 98, 99, 7, 8], 20);
        assert_eq!(pane.age.candidates, [-1, 1, -2, 0]);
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

    /// "$ " + `typed` in red + the grey rest of zsh's suggestion `head -c 8 ...`, minus the
    /// first `typed.len()` characters; the suggestion is absent once nothing is left to show.
    fn zsh_line(typed: &str, suggestion: bool) -> Screen {
        const RED: u32 = 0x00ff_0000;
        const SUGGESTED: &str = "head -c 8 /dev/urandom | base32 | tr 'A-Z' 'a-z'";
        let rest: String = SUGGESTED.chars().skip(typed.len()).collect();
        let line = format!("$ {typed}{}", if suggestion { rest.as_str() } else { "" });
        let mut s = screen(80, &[&line, ""]);
        for col in 2..line.len() {
            s.cell(0, col).text = if col < 2 + typed.len() { RED } else { GREY };
        }
        s
    }

    /// The owner's zsh with highlighting and suggestions, typing `hey`: each key is an echo
    /// that may be shown before its recolour (`split`) or together with it.
    fn type_hey(split: bool) -> Pane {
        let mut pane = prompt(80);
        pane.show(&zsh_line("", false), &[1, 2], 20);
        for (i, ms) in [100, 200, 300].into_iter().enumerate() {
            let typed = &"hey"[..=i];
            pane.key_ms = Some(ms);
            if split {
                let mut echo = zsh_line(typed, i < 2);
                for col in 2..2 + typed.len() {
                    echo.cell(0, col).text = PLAIN;
                }
                pane.cursor = Some((0, 2 + typed.len()));
                pane.show(&echo, &[1, 2], ms + 2);
            }
            // The suggestion shrinks, then goes with the third key.
            pane.cursor = Some((0, 2 + typed.len()));
            pane.show(&zsh_line(typed, i < 2), &[1, 2], ms + 4);
        }
        pane
    }

    #[test]
    fn typing_under_highlighting_and_suggestions_types_every_cell() {
        for split in [false, true] {
            let pane = type_hey(split);
            let ms = |k: i64, split: bool| at_ms(k + if split { 2 } else { 4 });
            assert_eq!(pane.at(0, 2), (ms(100, split), T), "h, split {split}");
            assert_eq!(pane.at(0, 3), (ms(200, split), T), "e, split {split}");
            assert_eq!(pane.at(0, 4), (ms(300, split), T), "y, split {split}");
        }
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

    /// Ground truth: a model terminal that knows every cell's true source, the moves of the
    /// domain, and a driver that checks the pane after every frame.
    mod truth {
        use super::*;
        use proptest::prelude::*;
        use proptest::test_runner::TestCaseError;
        use std::collections::{HashMap, HashSet};

        /// Fresh keys sit above every code point the other tests use, one per character.
        const FRESH: u32 = 0x1_0000;
        /// Repeated text: short, common characters, a wide one and a grapheme cluster.
        const ALPHABET: [(u32, bool); 6] = [
            ('}' as u32, false),
            ('{' as u32, false),
            ('a' as u32, false),
            ('b' as u32, false),
            ('中' as u32 | KEY_WIDE, true),
            (KEY_GRAPHEME | 0x0123_4567, false),
        ];
        /// The separator of a split in the repeated-text domain.
        const SEP: u32 = '│' as u32;
        /// Distinct non-zero row shifts a frame may hold on the fresh-text domain.
        const MAX_SHIFTS: usize = 3;

        /// A model cell: its key, colours, whether it is a wide first half, and its true
        /// source (0 = blank, none; a spacer shares its first half's).
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        struct MCell {
            key: u32,
            scheme: bool,
            text: u32,
            hidden: bool,
            wide: bool,
            src: u64,
        }

        const BLANK: MCell = MCell {
            key: 32,
            scheme: true,
            text: PLAIN,
            hidden: false,
            wide: false,
            src: 0,
        };

        /// What a model cell is for alignment, as `kind` reads the packed cell.
        fn mkind(c: &MCell) -> Kind {
            if c.key == KEY_SPACER {
                Kind::Spacer
            } else if (c.key == 0 || c.key == 32) && c.scheme {
                Kind::Blank
            } else {
                Kind::Text
            }
        }

        /// (non-blank, carried, differing) cells of row `new` over row `old`, counted as
        /// `align_row` and `search_row` count them; spacers are skipped.
        fn compare(new: &[MCell], old: &[MCell]) -> (usize, usize, usize) {
            let (mut non_blank, mut carried, mut differ) = (0, 0, 0);
            for (n, o) in new.iter().zip(old) {
                let (nk, ok) = (mkind(n), mkind(o));
                if nk == Kind::Spacer {
                    continue;
                }
                if nk == Kind::Text || ok == Kind::Text {
                    non_blank += 1;
                    if n.key != o.key {
                        differ += 1;
                    }
                }
                if nk == Kind::Text && n.key == o.key && ok != Kind::Blank {
                    carried += 1;
                }
            }
            (non_blank, carried, differ)
        }

        /// One move; positions are reduced to the grid. A frame holds one to three.
        #[derive(Debug, Clone)]
        pub(super) enum Move {
            /// Output scrolls the screen up by `lines`: fresh lines of `len` enter at the
            /// bottom, ids move with their rows.
            Output {
                lines: usize,
                len: usize,
            },
            /// DECSTBM: rows `top..=bottom` scroll by `by` (positive = up); a moved row keeps
            /// its id when its bit of `keep` is set, else gets a new one.
            Region {
                top: usize,
                bottom: usize,
                by: i32,
                len: usize,
                keep: u64,
            },
            /// The rows whose bit of `mask` is set get new ids, their text unchanged.
            IdLoss {
                mask: u64,
            },
            /// Fresh characters written in place in one row.
            Edit {
                row: usize,
                col: usize,
                count: usize,
            },
            /// The first `width` columns of every row rewritten (`relativenumber`).
            Gutter {
                width: usize,
            },
            /// The columns from `from` to `to` (inclusive, either order) of a row turn coloured;
            /// restored in their own frame.
            CursorLine {
                row: usize,
                from: usize,
                to: usize,
            },
            /// Text cells from column `from` to `to` (inclusive) of a row change colour, background or
            /// concealment (`how`), never their character.
            Recolour {
                row: usize,
                from: usize,
                to: usize,
                how: u8,
            },
            /// Every row filled with fresh text, with a separator column on wide grids.
            Fill {
                sep: usize,
            },
            /// One side of a filled split scrolls up by one line.
            Split {
                left: bool,
            },
            /// The user scrolls the view by `by` rows (negative = toward history); the shift
            /// reaches the bookkeeping only when `known`.
            UserScroll {
                by: i32,
                len: usize,
                known: bool,
            },
            /// 1–5 cells of fresh characters typed at the cursor: with a wide character it
            /// breaks at either end, a row still changes in fewer than 8 cells.
            Typed {
                count: usize,
            },
            /// Whole fresh lines pasted over `rows` rows from `row`.
            Pasted {
                row: usize,
                rows: usize,
                len: usize,
            },
            /// The alternate screen is entered or left.
            AltScreen,
            /// The grid changes size.
            Resize {
                cols: usize,
                rows: usize,
            },
            Idle,
        }

        impl Move {
            /// A move that makes its frame alone: reveals, splits, the cursorline, typing.
            fn solo(&self) -> bool {
                matches!(
                    self,
                    Move::CursorLine { .. }
                        | Move::Fill { .. }
                        | Move::Split { .. }
                        | Move::Typed { .. }
                        | Move::AltScreen
                        | Move::Resize { .. }
                        | Move::Idle
                )
            }
        }

        /// The model terminal.
        #[derive(Clone)]
        pub(super) struct Model {
            pub(super) cols: usize,
            pub(super) rows: usize,
            cells: Vec<MCell>,
            pub(super) ids: Vec<u64>,
            /// The primary screen while the alternate one shows.
            saved: Option<(Vec<MCell>, Vec<u64>)>,
            pub(super) cursor: (usize, usize),
            pub(super) cursorline: Option<usize>,
            sep: Option<usize>,
            pub(super) alt: bool,
            fresh: bool,
            next_key: u32,
            next_src: u64,
            next_id: u64,
            /// Sources the last frame created, with their cause.
            pub(super) born: Vec<(u64, CellCause)>,
            pub(super) typed: bool,
            pub(super) paste: bool,
            /// The user scrolled this frame: the scroll shift when the bookkeeping knows it.
            pub(super) scroll: Option<Option<i32>>,
            /// The frame's first screen and ids.
            start: (Vec<MCell>, Vec<u64>),
            /// Per row: the row of the frame's first screen its text came from, if any.
            prov: Vec<Option<usize>>,
        }

        impl Model {
            pub(super) fn new(cols: usize, rows: usize, fresh: bool, lens: &[usize]) -> Self {
                let mut model = Model {
                    cols,
                    rows,
                    cells: vec![BLANK; cols * rows],
                    ids: Vec::new(),
                    saved: None,
                    cursor: (0, 0),
                    cursorline: None,
                    sep: None,
                    alt: false,
                    fresh,
                    next_key: 0,
                    next_src: 0,
                    next_id: 0,
                    born: Vec::new(),
                    typed: false,
                    paste: false,
                    scroll: None,
                    start: (Vec::new(), Vec::new()),
                    prov: Vec::new(),
                };
                for row in 0..rows {
                    let len = lens.get(row).copied().unwrap_or(0);
                    let line = model.line(len, CellCause::Written, row);
                    model.set_row(row, &line);
                    let id = model.id();
                    model.ids.push(id);
                }
                model
            }

            fn cell(&self, row: usize, col: usize) -> MCell {
                self.cells[row * self.cols + col]
            }

            pub(super) fn screen(&self) -> Screen {
                Screen {
                    cols: self.cols,
                    rows: self.rows,
                    cells: self
                        .cells
                        .iter()
                        .map(|c| C {
                            key: c.key,
                            text: c.text,
                            scheme: c.scheme,
                            hidden: c.hidden,
                        })
                        .collect(),
                }
            }

            fn set_row(&mut self, row: usize, line: &[MCell]) {
                let cols = self.cols;
                self.cells[row * cols..(row + 1) * cols].copy_from_slice(line);
            }

            /// A character key and whether it is wide: fresh ones never repeat (every eighth is
            /// wide and the next a grapheme cluster); repeated ones are drawn from `ALPHABET`,
            /// so equal keys sit side by side and at other positions.
            fn key(&mut self, seed: usize) -> (u32, bool) {
                if self.fresh {
                    self.next_key += 1;
                    let n = FRESH + self.next_key;
                    match self.next_key % 8 {
                        0 => (n | KEY_WIDE, true),
                        1 => (KEY_GRAPHEME | n, false),
                        _ => (n, false),
                    }
                } else {
                    self.next_key = self.next_key.wrapping_add(1);
                    let mixed = u64::from(self.next_key).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32;
                    ALPHABET[(mixed as usize ^ seed) % ALPHABET.len()]
                }
            }

            /// A new row id: never seen before with fresh text, colliding freely otherwise.
            fn id(&mut self) -> u64 {
                self.next_id += 1;
                if self.fresh {
                    self.next_id
                } else {
                    self.next_id % 5 + 1
                }
            }

            fn source(&mut self, key: u32, cause: CellCause) -> MCell {
                self.next_src += 1;
                self.born.push((self.next_src, cause));
                MCell {
                    key,
                    src: self.next_src,
                    ..BLANK
                }
            }

            /// A new character with room for `room` cells: its first cell, and its spacer
            /// when wide (a wide character without room for its spacer is written narrow).
            fn glyph(
                &mut self,
                cause: CellCause,
                seed: usize,
                room: usize,
            ) -> (MCell, Option<MCell>) {
                let (key, wide) = self.key(seed);
                if wide && room >= 2 {
                    let first = MCell {
                        wide: true,
                        ..self.source(key, cause)
                    };
                    let spacer = MCell {
                        key: KEY_SPACER,
                        wide: false,
                        ..first
                    };
                    (first, Some(spacer))
                } else {
                    (self.source(key & !KEY_WIDE, cause), None)
                }
            }

            /// Writes a new character at row-major `cell`, never past column `end` of its
            /// row; the cells it used.
            fn put(&mut self, cell: usize, end: usize, cause: CellCause) -> usize {
                let col = cell % self.cols;
                let (first, spacer) = self.glyph(cause, cell, end.min(self.cols) - col);
                self.cells[cell] = first;
                match spacer {
                    Some(spacer) => {
                        self.cells[cell + 1] = spacer;
                        2
                    }
                    None => 1,
                }
            }

            /// A whole line: `len` cells of new characters, blank to the end.
            fn line(&mut self, len: usize, cause: CellCause, seed: usize) -> Vec<MCell> {
                let cols = self.cols;
                let mut line = vec![BLANK; cols];
                let mut col = 0;
                while col < len.min(cols) {
                    let (first, spacer) = self.glyph(cause, seed + col, len.min(cols) - col);
                    line[col] = first;
                    col += 1;
                    if let Some(spacer) = spacer {
                        line[col] = spacer;
                        col += 1;
                    }
                }
                line
            }

            /// Blanks every half of a wide character that lost its other half.
            fn fix_wide(&mut self) {
                let cols = self.cols;
                for row in 0..self.rows {
                    let cells = &mut self.cells[row * cols..(row + 1) * cols];
                    let mut col = 0;
                    while col < cols {
                        let c = cells[col];
                        let paired = c.wide
                            && cells
                                .get(col + 1)
                                .is_some_and(|s| s.key == KEY_SPACER && s.src == c.src);
                        if paired {
                            col += 2;
                            continue;
                        }
                        if c.wide || c.key == KEY_SPACER {
                            cells[col] = BLANK;
                        }
                        col += 1;
                    }
                }
            }

            /// Opens a frame: its first screen is what the bookkeeping saw last.
            fn begin(&mut self) {
                self.born.clear();
                self.typed = false;
                self.paste = false;
                self.scroll = None;
                self.start = (self.cells.clone(), self.ids.clone());
                self.prov = (0..self.rows).map(Some).collect();
            }

            /// Rows `top..=bottom` move: new row r shows old row r + by; rows with no old row
            /// get a whole line of `len` (cause `cause`) and a new id. A moved row keeps its
            /// id when its bit of `keep` is set.
            fn shift(
                &mut self,
                (top, bottom): (usize, usize),
                by: i32,
                keep: u64,
                len: usize,
                cause: CellCause,
            ) {
                let (old, old_ids, old_prov) =
                    (self.cells.clone(), self.ids.clone(), self.prov.clone());
                let cols = self.cols;
                for row in top..=bottom {
                    let src = row as i64 + i64::from(by);
                    if src >= top as i64 && src <= bottom as i64 {
                        let src = src as usize;
                        self.cells[row * cols..(row + 1) * cols]
                            .copy_from_slice(&old[src * cols..(src + 1) * cols]);
                        self.ids[row] = if keep >> (row % 64) & 1 == 1 {
                            old_ids[src]
                        } else {
                            self.id()
                        };
                        self.prov[row] = old_prov[src];
                    } else {
                        let line = self.line(len, cause, row);
                        self.set_row(row, &line);
                        self.ids[row] = self.id();
                        self.prov[row] = None;
                    }
                }
            }

            /// Every visible character becomes a new source with `cause` (a reveal).
            fn renew(&mut self, cause: CellCause) {
                for i in 0..self.cells.len() {
                    let cell = self.cells[i];
                    if cell.src == 0 || cell.key == KEY_SPACER {
                        continue;
                    }
                    let renewed = self.source(cell.key, cause).src;
                    self.cells[i].src = renewed;
                    if cell.wide {
                        if let Some(spacer) = self.cells.get_mut(i + 1) {
                            spacer.src = renewed;
                        }
                    }
                }
            }

            /// Whether old row `p` holds a voting chunk that new row `r` repeats at the same
            /// columns and no other old row holds there.
            fn unique_chunk(&self, r: usize, p: usize) -> bool {
                let (cols, start) = (self.cols, &self.start.0);
                let chunk = |cells: &[MCell], row: usize, j: usize| -> Vec<MCell> {
                    cells[row * cols + j * CHUNK..row * cols + (j + 1) * CHUNK].to_vec()
                };
                let keys = |cells: &[MCell], row: usize, j: usize| -> Vec<u32> {
                    chunk(cells, row, j).iter().map(|c| c.key).collect()
                };
                let voting = |cells: &[MCell], row: usize, j: usize| {
                    let text = chunk(cells, row, j)
                        .iter()
                        .filter(|c| mkind(c) == Kind::Text)
                        .count();
                    text >= CHUNK_NON_BLANK_MIN
                };
                (0..cols / CHUNK).any(|j| {
                    let old = keys(start, p, j);
                    voting(&self.cells, r, j)
                        && voting(start, p, j)
                        && keys(&self.cells, r, j) == old
                        && (0..self.rows).all(|o| o == p || keys(start, o, j) != old)
                })
            }

            /// Whether the frame so far stays in the fresh-text domain: at most `MAX_SHIFTS`
            /// distinct non-zero row shifts; every row keeping old text is kept by the fast
            /// path under its own shift, or carries at least half its non-blank cells under a
            /// shift some row votes for (a kept id or a unique voting chunk).
            fn in_domain(&self) -> bool {
                let (cols, (start, start_ids)) = (self.cols, &self.start);
                let row = |cells: &[MCell], r: usize| -> Vec<MCell> {
                    cells[r * cols..(r + 1) * cols].to_vec()
                };
                let (mut shifts, mut needed, mut voted) = (Vec::new(), Vec::new(), Vec::new());
                for r in 0..self.rows {
                    let Some(p) = self.prov[r] else {
                        continue;
                    };
                    let delta = p as i32 - r as i32;
                    if delta != 0 && !shifts.contains(&delta) {
                        shifts.push(delta);
                    }
                    let new = row(&self.cells, r);
                    if !new.iter().any(|c| mkind(c) == Kind::Text) {
                        continue;
                    }
                    let kept = self.ids[r] == start_ids[p];
                    let (non_blank, carried, differ) = compare(&new, &row(start, p));
                    let fast = if kept {
                        voted.push(delta);
                        differ < SEARCH_MIN
                    } else {
                        let (n0, _, d0) = compare(&new, &row(start, r));
                        let fast0 = d0 == 0 || d0 < SEARCH_MIN.min(n0.div_ceil(2));
                        if fast0 && delta != 0 {
                            return false;
                        }
                        fast0
                    };
                    if fast {
                        continue;
                    }
                    if non_blank == 0 || carried < non_blank.div_ceil(2) {
                        return false;
                    }
                    needed.push(delta);
                    if self.unique_chunk(r, p) {
                        voted.push(delta);
                    }
                }
                shifts.len() <= MAX_SHIFTS && needed.iter().all(|d| *d == 0 || voted.contains(d))
            }

            /// Restores the cursorline row in a frame of its own: coloured blanks become
            /// blanks again.
            pub(super) fn restore_cursorline(&mut self) {
                self.begin();
                let cols = self.cols;
                if let Some(row) = self.cursorline.take() {
                    for cell in &mut self.cells[row * cols..(row + 1) * cols] {
                        cell.scheme = true;
                        if cell.key == 32 {
                            cell.src = 0;
                        }
                    }
                }
            }

            /// Plays one frame: a solo move alone, else every move of `moves` that keeps the
            /// frame in the domain (fresh text) and combines with the ones before it.
            pub(super) fn frame(&mut self, moves: &[Move]) {
                self.begin();
                let Some(first) = moves.first() else {
                    return;
                };
                if first.solo() {
                    self.apply(first);
                    self.fix_wide();
                    return;
                }
                for mv in moves.iter().filter(|mv| !mv.solo()) {
                    let scrolls = matches!(mv, Move::UserScroll { .. });
                    let pastes = matches!(mv, Move::Pasted { .. });
                    if (scrolls && (self.scroll.is_some() || self.paste))
                        || (pastes && self.scroll.is_some())
                    {
                        continue;
                    }
                    let before = self.clone();
                    self.apply(mv);
                    self.fix_wide();
                    if self.fresh && !self.in_domain() {
                        *self = before;
                    }
                }
                self.settle_causes();
            }

            /// Causes decided by the whole frame: a cell born in a row with no old text while
            /// the user scrolled is scrolled; any other cell born while a paste ran is pasted.
            fn settle_causes(&mut self) {
                let cols = self.cols;
                let unmapped: HashSet<u64> = (0..self.rows)
                    .filter(|&r| self.prov[r].is_none())
                    .flat_map(|r| self.cells[r * cols..(r + 1) * cols].iter().map(|c| c.src))
                    .collect();
                let (scroll, paste) = (self.scroll.is_some(), self.paste);
                for (src, cause) in &mut self.born {
                    if scroll && unmapped.contains(src) {
                        *cause = CellCause::Scrolled;
                    } else if paste {
                        *cause = CellCause::Pasted;
                    }
                }
            }

            fn apply(&mut self, mv: &Move) {
                let (cols, rows) = (self.cols, self.rows);
                if !matches!(
                    mv,
                    Move::Split { .. }
                        | Move::Gutter { .. }
                        | Move::Edit { .. }
                        | Move::CursorLine { .. }
                        | Move::Recolour { .. }
                        | Move::IdLoss { .. }
                        | Move::Idle
                ) {
                    self.sep = None;
                }
                match *mv {
                    Move::Output { lines, len } => {
                        let by = lines.min(rows) as i32;
                        self.shift((0, rows - 1), by, u64::MAX, len, CellCause::Written);
                        self.cursor = (rows - 1, len.min(cols - 1));
                    }
                    Move::Region {
                        top,
                        bottom,
                        by,
                        len,
                        keep,
                    } => {
                        let (a, b) = (top % rows, bottom % rows);
                        let (top, bottom) = (a.min(b), a.max(b));
                        let span = (bottom - top) as i32;
                        let by = by.clamp(-span, span);
                        if by != 0 {
                            self.shift((top, bottom), by, keep, len, CellCause::Written);
                        }
                    }
                    Move::IdLoss { mask } => {
                        for row in (0..rows).filter(|r| mask >> (r % 64) & 1 == 1) {
                            self.ids[row] = self.id();
                        }
                    }
                    Move::Edit { row, col, count } => {
                        let (row, col) = (row % rows, col % cols);
                        let end = (col + count).min(cols);
                        let mut c = col;
                        while c < end {
                            c += self.put(row * cols + c, end, CellCause::Written);
                        }
                    }
                    Move::Gutter { width } => {
                        for row in 0..rows {
                            let mut col = 0;
                            while col < width.min(cols) {
                                col += self.put(row * cols + col, width, CellCause::Written);
                            }
                        }
                    }
                    Move::CursorLine { row, from, to } => {
                        if self.cursorline.is_some() {
                            self.restore_cursorline();
                            return;
                        }
                        let row = row % rows;
                        let (a, b) = (from % cols, to % cols);
                        for c in a.min(b)..=a.max(b) {
                            let cell = self.cells[row * cols + c];
                            let lit = if cell.src == 0 {
                                self.source(32, CellCause::Written)
                            } else {
                                cell
                            };
                            self.cells[row * cols + c] = MCell {
                                scheme: false,
                                ..lit
                            };
                        }
                        self.cursorline = Some(row);
                    }
                    Move::Recolour { row, from, to, how } => {
                        let row = row % rows;
                        let (a, b) = (from % cols, to % cols);
                        for c in a.min(b)..=a.max(b) {
                            let cell = &mut self.cells[row * cols + c];
                            if mkind(cell) != Kind::Text {
                                continue;
                            }
                            if how & 1 != 0 {
                                cell.text = if cell.text == PLAIN { GREY } else { PLAIN };
                            }
                            if how & 2 != 0 {
                                cell.scheme = !cell.scheme;
                            }
                            if how & 4 != 0 || how == 0 {
                                cell.hidden = !cell.hidden;
                            }
                        }
                    }
                    Move::Fill { sep } => {
                        let sep = (cols >= 33).then(|| sep.clamp(16, cols - 17));
                        let sep_key = if self.fresh {
                            self.key(0).0 & !KEY_WIDE
                        } else {
                            SEP
                        };
                        for row in 0..rows {
                            let line = self.line(cols, CellCause::Written, row);
                            self.set_row(row, &line);
                            if let Some(s) = sep {
                                let cell = self.source(sep_key, CellCause::Written);
                                self.cells[row * cols + s] = cell;
                            }
                        }
                        self.sep = sep;
                    }
                    Move::Split { left } => {
                        let Some(sep) = self.sep else {
                            return;
                        };
                        let side = if left { 0..sep } else { sep + 1..cols };
                        let old = self.cells.clone();
                        for row in 0..rows {
                            if row + 1 < rows {
                                for c in side.clone() {
                                    self.cells[row * cols + c] = old[(row + 1) * cols + c];
                                }
                                continue;
                            }
                            let mut c = side.start;
                            while c < side.end {
                                c += self.put(row * cols + c, side.end, CellCause::Written);
                            }
                        }
                    }
                    Move::UserScroll { by, len, known } => {
                        self.shift((0, rows - 1), by, u64::MAX, len, CellCause::Scrolled);
                        self.scroll = Some(known.then_some(by));
                        let row = (self.cursor.0 as i64 - i64::from(by)).clamp(0, rows as i64 - 1);
                        self.cursor.0 = row as usize;
                    }
                    Move::Typed { count } => {
                        let start = self.cursor.0 * cols + self.cursor.1;
                        let last = cols * rows - 1;
                        let mut cell = start;
                        while cell - start < count && cell < last {
                            let (row, col) = (cell / cols, cell % cols);
                            let row_end = if row == last / cols {
                                last % cols
                            } else {
                                cols
                            };
                            let end = row_end.min(col + count - (cell - start));
                            cell += self.put(cell, end, CellCause::Typed);
                        }
                        self.cursor = (cell / cols, cell % cols);
                        self.typed = true;
                    }
                    Move::Pasted {
                        row,
                        rows: count,
                        len,
                    } => {
                        let first = row % rows;
                        for r in first..(first + count).min(rows) {
                            let line = self.line(len, CellCause::Pasted, r);
                            self.set_row(r, &line);
                            self.prov[r] = None;
                        }
                        self.paste = true;
                    }
                    Move::AltScreen => {
                        match self.saved.take() {
                            None => {
                                self.saved = Some((self.cells.clone(), self.ids.clone()));
                                for row in 0..rows {
                                    let line = self.line(cols / 2, CellCause::Swap, row);
                                    self.set_row(row, &line);
                                }
                                // The library repeats the primary screen's first ids.
                                self.ids = (1..=rows as u64).collect();
                            }
                            Some((cells, ids)) => {
                                self.cells = cells;
                                self.ids = ids;
                                self.renew(CellCause::Swap);
                            }
                        }
                        self.alt = !self.alt;
                    }
                    Move::Resize {
                        cols: new_cols,
                        rows: new_rows,
                    } => {
                        if (new_cols, new_rows) == (cols, rows) || self.saved.is_some() {
                            return;
                        }
                        let mut cells = vec![BLANK; new_cols * new_rows];
                        for row in 0..rows.min(new_rows) {
                            for c in 0..cols.min(new_cols) {
                                cells[row * new_cols + c] = self.cells[row * cols + c];
                            }
                        }
                        self.cells = cells;
                        (self.cols, self.rows) = (new_cols, new_rows);
                        self.ids.truncate(new_rows);
                        while self.ids.len() < new_rows {
                            let id = self.id();
                            self.ids.push(id);
                        }
                        self.cursor = (
                            self.cursor.0.min(new_rows - 1),
                            self.cursor.1.min(new_cols - 1),
                        );
                        self.fix_wide();
                        self.renew(CellCause::Swap);
                    }
                    Move::Idle => {}
                }
            }
        }

        /// One frame as the checks see it.
        pub(super) struct Step<'a> {
            pub(super) model: &'a Model,
            pub(super) pane: &'a Pane,
            pub(super) ages: &'a FrameAges,
            pub(super) now_ms: u32,
            /// A reveal frame (first frame, resize, screen switch): nothing carries.
            pub(super) reveal: bool,
            pub(super) old_texels: &'a [u8],
            pub(super) old_keys: &'a [u32],
            /// The previous frame's row ids.
            pub(super) old_ids: &'a [[u64; 2]],
            /// The user scrolled this frame: that move's shift when known.
            pub(super) scroll: Option<Option<i32>>,
            pub(super) truth: &'a HashMap<u64, (u32, Option<CellCause>)>,
        }

        /// A starting grid (size, line lengths) and frames of moves with the ms before each.
        #[derive(Debug, Clone)]
        pub(super) struct Trace {
            cols: usize,
            rows: usize,
            lens: Vec<usize>,
            frames: Vec<(Vec<Move>, u8)>,
        }

        fn one_move() -> impl Strategy<Value = Move> {
            let shift = prop_oneof![-3i32..=-1, 1i32..=3];
            let span = (0usize..60, 0usize..120, 0usize..120);
            prop_oneof![
                3 => (1usize..=3, 0usize..=120).prop_map(|(lines, len)| Move::Output { lines, len }),
                3 => (0usize..60, 0usize..60, shift.clone(), 0usize..=120, prop_oneof![
                        Just(0u64), Just(u64::MAX), any::<u64>()
                    ])
                    .prop_map(|(top, bottom, by, len, keep)| Move::Region { top, bottom, by, len, keep }),
                1 => any::<u64>().prop_map(|mask| Move::IdLoss { mask }),
                2 => (0usize..60, 0usize..120, 1usize..8)
                    .prop_map(|(row, col, count)| Move::Edit { row, col, count }),
                1 => (1usize..=3).prop_map(|width| Move::Gutter { width }),
                1 => span.clone().prop_map(|(row, from, to)| Move::CursorLine { row, from, to }),
                1 => (span, 0u8..8).prop_map(|((row, from, to), how)| Move::Recolour { row, from, to, how }),
                1 => (0usize..120).prop_map(|sep| Move::Fill { sep }),
                2 => any::<bool>().prop_map(|left| Move::Split { left }),
                2 => (shift, 0usize..=120, any::<bool>())
                    .prop_map(|(by, len, known)| Move::UserScroll { by, len, known }),
                2 => (1usize..=5).prop_map(|count| Move::Typed { count }),
                1 => (0usize..60, 1usize..4, 0usize..=120)
                    .prop_map(|(row, rows, len)| Move::Pasted { row, rows, len }),
                1 => Just(Move::AltScreen),
                1 => (1usize..=120, 1usize..=60).prop_map(|(cols, rows)| Move::Resize { cols, rows }),
                1 => Just(Move::Idle),
            ]
        }

        /// Grids of 1–60 rows × 1–120 columns (narrower than a chunk a third of the time),
        /// up to 11 frames of one to three moves.
        pub(super) fn trace() -> impl Strategy<Value = Trace> {
            let cols = prop_oneof![1 => 1usize..CHUNK, 2 => CHUNK..=120];
            (cols, 1usize..=60).prop_flat_map(|(cols, rows)| {
                let frame = prop_oneof![
                    2 => prop::collection::vec(one_move(), 1..=1),
                    1 => prop::collection::vec(one_move(), 2..=3),
                ];
                (
                    prop::collection::vec(0usize..=120, rows),
                    prop::collection::vec((frame, 1u8..40), 1..12),
                )
                    .prop_map(move |(lens, frames)| Trace {
                        cols,
                        rows,
                        lens,
                        frames,
                    })
            })
        }

        /// Plays `trace` (fresh or repeated text) through a pane; `check` runs after every frame.
        pub(super) fn run(
            trace: &Trace,
            fresh: bool,
            mut check: impl FnMut(&Step<'_>) -> Result<(), TestCaseError>,
        ) -> Result<(), TestCaseError> {
            let mut model = Model::new(trace.cols, trace.rows, fresh, &trace.lens);
            let mut pane = Pane::default();
            let mut truth = HashMap::new();
            let mut ms = 1_000i64;
            frame(&mut model, &mut pane, &mut truth, ms, true, &mut check)?;
            for (moves, gap) in &trace.frames {
                let cursorline = matches!(moves.first(), Some(Move::CursorLine { .. }));
                if !cursorline && model.cursorline.is_some() {
                    model.restore_cursorline();
                    ms += 1;
                    frame(&mut model, &mut pane, &mut truth, ms, false, &mut check)?;
                }
                model.frame(moves);
                ms += i64::from(*gap);
                frame(&mut model, &mut pane, &mut truth, ms, false, &mut check)?;
            }
            Ok(())
        }

        fn frame(
            model: &mut Model,
            pane: &mut Pane,
            truth: &mut HashMap<u64, (u32, Option<CellCause>)>,
            ms: i64,
            first: bool,
            check: &mut impl FnMut(&Step<'_>) -> Result<(), TestCaseError>,
        ) -> Result<(), TestCaseError> {
            let old_texels = pane.texels.clone();
            let old_keys = pane.keys.clone();
            let old_ids = pane.last_ids.clone();
            let scroll = model.scroll;
            let same_size = pane
                .shown
                .as_ref()
                .is_some_and(|s| (s.cols, s.rows) == (model.cols, model.rows));
            let reveal = first || !same_size || pane.alt != model.alt;
            pane.cursor = Some(model.cursor);
            pane.alt = model.alt;
            pane.key_ms = model.typed.then_some(ms);
            pane.paste = model.paste;
            if let Some(delta) = model.scroll {
                pane.scroll = Some(delta);
            }
            let ages = pane.show(&model.screen(), &model.ids, ms);
            let now_ms = at_ms(ms);
            for (src, cause) in model.born.drain(..) {
                truth.insert(
                    src,
                    if first {
                        (0, None)
                    } else {
                        (now_ms, Some(cause))
                    },
                );
            }
            check(&Step {
                model,
                pane,
                ages: &ages,
                now_ms,
                reveal,
                old_texels: &old_texels,
                old_keys: &old_keys,
                old_ids: &old_ids,
                scroll,
                truth,
            })
        }

        /// (a): every cell with a source shows that source's birth and cause.
        pub(super) fn matches_truth(step: &Step<'_>) -> Result<(), TestCaseError> {
            let model = step.model;
            for row in 0..model.rows {
                for col in 0..model.cols {
                    let cell = model.cell(row, col);
                    if cell.src == 0 {
                        continue;
                    }
                    let expected = step.truth.get(&cell.src).copied();
                    prop_assert!(expected.is_some(), "source {} has no truth", cell.src);
                    prop_assert_eq!(
                        Some(step.pane.at(row, col)),
                        expected,
                        "cell ({}, {}), key {:#x}",
                        row,
                        col,
                        cell.key
                    );
                }
            }
            Ok(())
        }

        /// Whether new cell (`row`, `col`) is equal under `delta` to its old cell: the same
        /// key, and not a blank old cell under a non-blank new one.
        fn equal_under(step: &Step<'_>, row: usize, col: usize, delta: i32) -> bool {
            let (cols, rows) = (step.model.cols, step.model.rows);
            let old = row as i64 + i64::from(delta);
            if !(0..rows as i64).contains(&old) {
                return false;
            }
            let (new, src) = (row * cols + col, old as usize * cols + col);
            let key = step.pane.keys[new];
            let new_kind = kind(key, word(&step.pane.texels, new, 2));
            let old_kind = kind(step.old_keys[src], word(step.old_texels, src, 2));
            key == step.old_keys[src] && !(new_kind == Kind::Text && old_kind == Kind::Blank)
        }

        /// The qualifying run under `delta` through (`row`, `col`): its length, when it has
        /// ≥ `SPAN_MIN` cells, each equal under `delta` or blank in both frames, holding
        /// ≥ `RUN_EQUAL_MIN` equal non-blank cells.
        fn run_through(step: &Step<'_>, row: usize, col: usize, delta: i32) -> Option<usize> {
            let (cols, rows) = (step.model.cols, step.model.rows);
            let old = row as i64 + i64::from(delta);
            if !(0..rows as i64).contains(&old) {
                return None;
            }
            let kinds = |c: usize| {
                let (new, src) = (row * cols + c, old as usize * cols + c);
                (
                    kind(step.pane.keys[new], word(&step.pane.texels, new, 2)),
                    kind(step.old_keys[src], word(step.old_texels, src, 2)),
                )
            };
            let in_run = |c: usize| {
                equal_under(step, row, c, delta) || kinds(c) == (Kind::Blank, Kind::Blank)
            };
            if !in_run(col) {
                return None;
            }
            let start = (0..col)
                .rev()
                .take_while(|&c| in_run(c))
                .last()
                .unwrap_or(col);
            let end = (col..cols).take_while(|&c| in_run(c)).last().unwrap_or(col) + 1;
            let equal = (start..end)
                .filter(|&c| kinds(c).0 == Kind::Text && equal_under(step, row, c, delta))
                .count();
            (end - start >= SPAN_MIN && equal >= RUN_EQUAL_MIN).then_some(end - start)
        }

        /// The old cells text cell (`row`, `col`) may carry from, recomputed from its row's
        /// recorded shift (fast-path d₀ or d*) and the frame's candidates: the cell under the
        /// shift when equal there, else (searched rows) the cell under every other candidate
        /// whose qualifying run through it is longest; empty when nothing maps it.
        fn allowed_sources(step: &Step<'_>, row: usize, col: usize) -> Vec<usize> {
            let (cols, age) = (step.model.cols, &step.pane.age);
            let align = age.rows[row];
            let at = |delta: i32| (row as i64 + i64::from(delta)) as usize * cols + col;
            if let Some(shift) = align.shift.filter(|&s| equal_under(step, row, col, s)) {
                return vec![at(shift)];
            }
            if align.fast {
                return Vec::new();
            }
            let runs: Vec<(usize, i32)> = (age.candidates.iter())
                .filter(|&&d| Some(d) != align.shift && equal_under(step, row, col, d))
                .filter_map(|&d| run_through(step, row, col, d).map(|len| (len, d)))
                .collect();
            let longest = runs.iter().map(|r| r.0).max().unwrap_or(0);
            (runs.iter())
                .filter(|r| r.0 == longest)
                .map(|r| at(r.1))
                .collect()
        }

        /// (b): every rewritten text cell carries from exactly the old cell its row's shift
        /// or a qualifying run maps it to, with that cell's birth and cause (a recoloured
        /// cell on the typed path may be born now as typed); a cell nothing maps is born now.
        pub(super) fn carries_from_the_mapped_cell(step: &Step<'_>) -> Result<(), TestCaseError> {
            if step.reveal {
                return Ok(());
            }
            let (cols, rows) = (step.model.cols, step.model.rows);
            let (texels, keys, age) = (&step.pane.texels, &step.pane.keys, &step.pane.age);
            for (cell, &key) in keys.iter().enumerate().take(cols * rows) {
                let (row, col) = (cell / cols, cell % cols);
                let back = word(texels, cell, 2);
                if !age.rows[row].rewritten || kind(key, back) != Kind::Text {
                    continue;
                }
                let allowed = allowed_sources(step, row, col);
                let used = age.sources.as_ref().expect("sources tracked")[cell];
                prop_assert!(
                    used.map_or(allowed.is_empty(), |src| allowed.contains(&src)),
                    "cell ({}, {}) carried from {:?}, allowed {:?}",
                    row,
                    col,
                    used,
                    allowed
                );
                let stamp = (word(texels, cell, 3), stored_cause(back));
                match used {
                    Some(src) => {
                        let old = (
                            word(step.old_texels, src, 3),
                            stored_cause(word(step.old_texels, src, 2)),
                        );
                        let recoloured = word(step.old_texels, src, 1) != word(texels, cell, 1);
                        let typed = (step.now_ms, CellCause::Typed.index() as u32);
                        prop_assert!(
                            stamp == old || (recoloured && stamp == typed),
                            "cell ({}, {}): {:?}, its source {} holds {:?}",
                            row,
                            col,
                            stamp,
                            src,
                            old
                        );
                    }
                    None => prop_assert_eq!(stamp.0, step.now_ms, "cell ({}, {})", row, col),
                }
            }
            Ok(())
        }

        /// (d): the fast-path decision, the candidates C and every row's shift (d₀ or d*)
        /// match a brute-force reading of the alignment rules over this frame's old and new
        /// cells, ids and scroll. Shares no code with the alignment: only which rows the grid
        /// rewrote is read from the bookkeeping.
        pub(super) fn alignment_matches_the_oracle(step: &Step<'_>) -> Result<(), TestCaseError> {
            if step.reveal {
                return Ok(());
            }
            let (cols, rows, age) = (step.model.cols, step.model.rows, &step.pane.age);
            // 0 blank, 1 spacer, 2 text, read straight from key and texel word 2.
            let class = |keys: &[u32], texels: &[u8], cell: usize| {
                let b = &texels[cell * TEXEL + 8..cell * TEXEL + 12];
                let scheme = u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) & (16 << 24) != 0;
                match keys[cell] {
                    KEY_SPACER | KEY_SPACER_HEAD => 1,
                    0 | 32 if scheme => 0,
                    _ => 2,
                }
            };
            let new = |cell: usize| {
                (
                    step.pane.keys[cell],
                    class(&step.pane.keys, &step.pane.texels, cell),
                )
            };
            let old = |cell: usize| {
                (
                    step.old_keys[cell],
                    class(step.old_keys, step.old_texels, cell),
                )
            };
            let at = |r: usize, d: i32| {
                usize::try_from(r as i64 + i64::from(d))
                    .ok()
                    .filter(|&o| o < rows)
            };
            // (non-blank N, keys differing, carried text) of new row r over old row r + d.
            let score = |r: usize, d: i32| {
                let (mut n, mut differ, mut carried) = (0usize, 0usize, 0usize);
                for c in 0..cols {
                    let (nk, nc) = new(r * cols + c);
                    let (ok, oc) = at(r, d).map_or((u32::MAX, 0), |o| old(o * cols + c));
                    if nc == 1 || (nc == 0 && oc != 2) {
                        continue;
                    }
                    n += 1;
                    differ += usize::from(nk != ok);
                    carried += usize::from(nc == 2 && nk == ok && oc != 0);
                }
                (n, differ, carried)
            };
            let rewritten: Vec<bool> = (0..rows).map(|r| age.rows[r].rewritten).collect();
            let mut votes: HashMap<i32, u32> = HashMap::new();
            let (mut d0, mut fast) = (vec![(0, false); rows], vec![false; rows]);
            for r in (0..rows).filter(|&r| rewritten[r]) {
                let id = step.model.ids[r];
                let held: Vec<usize> = (0..rows)
                    .filter(|&o| id != 0 && step.old_ids.get(o) == Some(&[id, 1]))
                    .collect();
                d0[r] = match held.as_slice() {
                    _ if id != 0 && step.old_ids.get(r) == Some(&[id, 1]) => (0, true),
                    [o] => (*o as i32 - r as i32, true),
                    _ => (0, false),
                };
                if d0[r].1 {
                    *votes.entry(d0[r].0).or_default() += 1;
                }
                let (n, differ, _) = score(r, d0[r].0);
                let limit = if d0[r].1 {
                    SEARCH_MIN
                } else {
                    SEARCH_MIN.min(n.div_ceil(2))
                };
                fast[r] = differ == 0 || differ < limit;
            }
            let searched: Vec<usize> = (0..rows).filter(|&r| rewritten[r] && !fast[r]).collect();
            let chunk = |keys: &dyn Fn(usize) -> (u32, u8), r: usize, j: usize| {
                let cells: Vec<(u32, u8)> =
                    (0..CHUNK).map(|i| keys(r * cols + j * CHUNK + i)).collect();
                (cells.iter().filter(|c| c.1 == 2).count() >= CHUNK_NON_BLANK_MIN)
                    .then(|| cells.iter().map(|c| c.0).collect::<Vec<u32>>())
            };
            for &r in &searched {
                for j in 0..cols / CHUNK {
                    let Some(mine) = chunk(&new, r, j) else {
                        continue;
                    };
                    let holders: Vec<usize> = (0..rows)
                        .filter(|&o| chunk(&old, o, j).as_ref() == Some(&mine))
                        .collect();
                    if let [o] = holders.as_slice() {
                        *votes.entry(*o as i32 - r as i32).or_default() += 1;
                    }
                }
            }
            let mut ranked: Vec<(i32, u32)> = votes
                .iter()
                .filter(|(&d, _)| d != 0)
                .map(|(&d, &v)| (d, v))
                .collect();
            ranked.sort_by_key(|&(d, v)| (Reverse(v), d.abs(), d));
            let mut expected: Vec<i32> = ranked.iter().take(VOTED).map(|&(d, _)| d).collect();
            expected.push(0);
            if let Some(Some(delta)) = step.scroll {
                if !expected.contains(&delta) {
                    expected.push(delta);
                }
            }
            if searched.is_empty() {
                expected.clear();
            }
            prop_assert_eq!(&age.candidates, &expected, "candidates");
            let mut shift: Vec<Option<i32>> = vec![Some(0); rows];
            for r in (0..rows).filter(|&r| rewritten[r]) {
                shift[r] = if fast[r] {
                    Some(d0[r].0)
                } else {
                    let above = (0..r).rev().find_map(|a| shift[a]);
                    let votes_for = |d: i32| votes.get(&d).copied().unwrap_or(0);
                    (expected.iter().copied())
                        .filter(|&d| at(r, d).is_some())
                        .map(|d| (d, score(r, d)))
                        .filter(|&(_, (n, _, carried))| n > 0 && carried >= n.div_ceil(2))
                        .min_by_key(|&(d, (_, _, carried))| {
                            (
                                Reverse(carried),
                                above != Some(d),
                                d != d0[r].0,
                                Reverse(votes_for(d)),
                                d.abs(),
                                d,
                            )
                        })
                        .map(|(d, _)| d)
                };
                prop_assert_eq!(age.rows[r].fast, fast[r], "row {} fast path", r);
                prop_assert_eq!(age.rows[r].shift, shift[r], "row {} shift", r);
            }
            Ok(())
        }

        /// (c): a birth older than this frame names an old text cell with the same key, birth
        /// and cause — never one carried across different characters or out of a blank.
        pub(super) fn never_across_characters(step: &Step<'_>) -> Result<(), TestCaseError> {
            if step.reveal {
                return Ok(());
            }
            let cells = step.model.cols * step.model.rows;
            let mut old = HashSet::new();
            for cell in 0..cells {
                let back = word(step.old_texels, cell, 2);
                if kind(step.old_keys[cell], back) == Kind::Text {
                    old.insert((
                        step.old_keys[cell],
                        word(step.old_texels, cell, 3),
                        stored_cause(back),
                    ));
                }
            }
            for cell in 0..cells {
                let (key, back) = (step.pane.keys[cell], word(&step.pane.texels, cell, 2));
                let birth = word(&step.pane.texels, cell, 3);
                if kind(key, back) != Kind::Text || birth == 0 || birth == step.now_ms {
                    continue;
                }
                prop_assert!(
                    old.contains(&(key, birth, stored_cause(back))),
                    "cell {}: key {:#x}, birth {} matches no old text cell",
                    cell,
                    key,
                    birth
                );
            }
            Ok(())
        }

        /// Birth 0 ⇒ stored cause bits 0; stored bits ≤ 4; blank cells have birth 0.
        pub(super) fn stored_bits_are_consistent(step: &Step<'_>) -> Result<(), TestCaseError> {
            for cell in 0..step.model.cols * step.model.rows {
                let back = word(&step.pane.texels, cell, 2);
                let (birth, stored) = (word(&step.pane.texels, cell, 3), stored_cause(back));
                prop_assert!(stored <= 4, "cell {}: stored cause {}", cell, stored);
                if birth == 0 {
                    prop_assert_eq!(stored, 0, "cell {}", cell);
                }
                if kind(step.pane.keys[cell], back) == Kind::Blank {
                    prop_assert_eq!(birth, 0, "blank cell {}", cell);
                }
            }
            Ok(())
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

        /// (a) On the domain, with fresh text: every non-blank cell whose true source was on
        /// screen with an unchanged key keeps that source's birth and cause, and every fresh
        /// character is born now with the generator's cause.
        #[test]
        fn cell_ages_match_the_ground_truth_with_fresh_text(trace in truth::trace()) {
            truth::run(&trace, true, truth::matches_truth)?;
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

        /// (b) Repeated text and colliding ids make equal keys at wrong positions; fresh text
        /// checks the same mapping on the domain.
        #[test]
        fn carries_come_from_exactly_the_mapped_cell(
            trace in truth::trace(),
            fresh in proptest::bool::ANY,
        ) {
            truth::run(&trace, fresh, truth::carries_from_the_mapped_cell)?;
        }

        /// (d) Repeated text: equal chunks and lines at many shifts test the vote counts,
        /// candidate ranking, tie order and fast-path limits against the oracle.
        #[test]
        fn alignment_decisions_match_a_brute_force_oracle(trace in truth::trace()) {
            truth::run(&trace, false, truth::alignment_matches_the_oracle)?;
        }

        /// (c) Both text domains.
        #[test]
        fn no_birth_is_carried_across_different_characters(
            trace in truth::trace(),
            fresh in proptest::bool::ANY,
        ) {
            truth::run(&trace, fresh, truth::never_across_characters)?;
        }

        /// Birth 0 ⇒ stored bits 0 (written stores 0 with a birth), bits ≤ 4, blanks unborn.
        #[test]
        fn stored_cause_bits_are_zero_exactly_for_unknown_cells(
            trace in truth::trace(),
            fresh in proptest::bool::ANY,
        ) {
            truth::run(&trace, fresh, truth::stored_bits_are_consistent)?;
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

        /// Every frame of every trace stays within the cost bounds.
        #[test]
        fn alignment_work_stays_within_the_cost_bounds(
            trace in truth::trace(),
            fresh in proptest::bool::ANY,
        ) {
            truth::run(&trace, fresh, |step| {
                let cells = step.model.cols * step.model.rows;
                proptest::prop_assert!(step.ages.work.within_bounds(cells), "{:?}", step.ages.work);
                Ok(())
            })?;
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
