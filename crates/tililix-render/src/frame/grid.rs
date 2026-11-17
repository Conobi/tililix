//! The cell grid shaders read: one `RGBA32UI` texel per viewport cell, row 0 = top row at
//! texel y 0, packed from the snapshot (after the terminal lock is released) and sent row by
//! row as rows change. Owner thread; every method taking a `&Gl` needs that context current.

use tililix_vt::snapshot::{SearchRun, SelectionSpan, Snapshot};
use tililix_vt::{Cell, CellFlags, Underline};

use super::age::{self, AgeClock, AgeCursor, CellAge, TypedList};
use super::colors::FramePalette;
use super::overlay::selected_cols;
use super::rows::hides_glyph;
#[cfg(feature = "test-egl")]
use super::search::sorted_runs;
use super::search::{mark_changed_rows, row_marks, runs_in_row, Mark};
use crate::gl::targets::check_size;
use crate::gl::Gl;
use crate::shader::inputs::TypedCells;
#[cfg(feature = "test-egl")]
use crate::types::FrameParams;
use crate::types::{AgeInputs, CauseSet, GlError};

/// Bytes of one cell's texel: four 32-bit words (code point, text, background, reserved).
pub const GRID_TEXEL_BYTES: usize = 16;

const STYLE_BOLD: u32 = 1;
const STYLE_ITALIC: u32 = 2;
const STYLE_FAINT: u32 = 4;
const STYLE_UNDERLINE: u32 = 8;
const STYLE_STRIKETHROUGH: u32 = 16;
const FLAG_SELECTED: u32 = 1;
const FLAG_CURSOR: u32 = 2;
const FLAG_WIDE_SECOND_HALF: u32 = 4;
const FLAG_MORE: u32 = 8;
const FLAG_SCHEME_BACKGROUND: u32 = 16;

/// Frame-wide inputs of the grid: the colour roles (tinted default background, the scheme
/// colour the pond test compares with, DECSCNM), the search highlight colours, redaction and
/// focus effects. A change of any of them resends every row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GridView {
    palette: FramePalette,
}

impl GridView {
    /// The view of a frame drawn with `palette`.
    pub(super) fn new(palette: &FramePalette) -> Self {
        Self { palette: *palette }
    }
}

/// One cell's texel `[code point, text rgb | style << 24, background rgb | flags << 24, 0]` and
/// its key (`age::cell_key`, taken before concealment or redaction).
/// Colours are taken before dimming and focus effects; the background is the one shown under
/// a running Tililix shader (a scheme-coloured cell reads as the tinted default role). A
/// highlighted cell carries the highlight's fg and bg and no scheme mark, so a pond never
/// hides its box; there is no highlight flag bit.
/// Concealed and redacted cells keep their colours but lose their character and their `more`
/// mark; concealed cells also lose underline and strikethrough, which they never draw. Kitty
/// image placeholder cells are treated as concealed.
/// Word 3 and bits 29–31 of word 2 are always 0: they belong to the cell-age stamp.
fn pack_cell(
    cell: &Cell,
    view: &GridView,
    selected: bool,
    cursor: bool,
    highlight: Mark,
) -> ([u32; 4], u32) {
    let palette = &view.palette;
    let hidden = hides_glyph(cell) || palette.redacted();
    let spacer = cell.flags.contains(CellFlags::WIDE_CHAR_SPACER);
    let code = if hidden || spacer || !cell.has_text() {
        0
    } else {
        u32::from(cell.c)
    };
    let more = !hidden && cell.flags.contains(CellFlags::HAS_EXTRA) && cell.extra.is_some();
    let a = &cell.attrs;
    let style = bit(a.bold, STYLE_BOLD)
        | bit(a.italic, STYLE_ITALIC)
        | bit(a.dim, STYLE_FAINT)
        | bit(
            a.underline != Underline::None && !hides_glyph(cell),
            STYLE_UNDERLINE,
        )
        | bit(a.strikethrough && !hides_glyph(cell), STYLE_STRIKETHROUGH);
    let (text, background, scheme) = match highlight.colours(&palette.search()) {
        Some((fg, bg)) => (fg, bg, false),
        None => (
            palette.text_color(cell),
            palette.plain_bg(cell, true),
            palette.is_scheme_background(cell),
        ),
    };
    let flags = bit(selected, FLAG_SELECTED)
        | bit(cursor, FLAG_CURSOR)
        | bit(spacer, FLAG_WIDE_SECOND_HALF)
        | bit(more, FLAG_MORE)
        | bit(scheme, FLAG_SCHEME_BACKGROUND);
    (
        [
            code,
            word(text) | style << 24,
            word(background) | flags << 24,
            0,
        ],
        age::cell_key(cell),
    )
}

/// `value` when `on`, else 0.
fn bit(on: bool, value: u32) -> u32 {
    if on {
        value
    } else {
        0
    }
}

/// `r | g << 8 | b << 16`, the colour bits of a texel word.
fn word([r, g, b]: [u8; 3]) -> u32 {
    u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16
}

/// The packing inputs of the last repack.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Synced {
    generation: u64,
    view: GridView,
    cursor: Option<(usize, usize)>,
    selection: Option<SelectionSpan>,
}

/// One pane's grid texture and its CPU copy. Owner thread (it lives in the `!Send` renderer).
#[derive(Debug, Default)]
pub(crate) struct CellGrid {
    /// `cols × rows` texels, `GRID_TEXEL_BYTES` native-endian bytes each, row 0 first.
    texels: Vec<u8>,
    /// (cols, rows) of `texels`.
    size: (usize, usize),
    texture: Option<glow::NativeTexture>,
    /// None: the next repack packs every row.
    synced: Option<Synced>,
    /// Rows the last repack rewrote.
    dirty: Vec<bool>,
    /// Highlight runs of the last repack (`sorted_runs` order).
    runs: Vec<SearchRun>,
    /// Cell ages while a running step uses them: births in word 3, causes in word 2 bits
    /// 29–31. None: both stay 0.
    age: Option<CellAge>,
    /// This frame's clock for `age`; None while ages are off.
    clock: Option<AgeClock>,
    /// Each cell's key, row 0 first: `cols × rows` while ages are on, empty while off.
    keys: Vec<u32>,
    /// `texels` as packed without search highlights, stamps included: what `age` reads and
    /// stamps, so a highlight never moves a birth (it recolours cells and drops the scheme
    /// mark that tells blanks from text). Same size as `texels` while ages are on, else empty.
    plain: Vec<u8>,
    /// Causes the last repacks stamped, until `take_births`.
    births: CauseSet,
    /// The youngest typed cells after the last repack; empty while ages are off.
    typed: TypedCells,
    /// The last stamped frame's work counters, for the repack measurement.
    #[cfg(test)]
    work: Option<age::AgeWork>,
}

impl CellGrid {
    /// Repacks into `texels` the rows changed since the last repack and marks them in `dirty`:
    /// rows the snapshot rewrote, rows whose selected columns or search highlights changed,
    /// the old and new cursor rows; every row after `forget`, on a size or view change, or for
    /// a snapshot older than the last one. The cursor mark follows the snapshot's cursor cell whatever its
    /// visibility or blink phase. With ages on, the age state adds the rows it forces (reveal
    /// and sweep frames), sees each rewritten row before and after it is packed, then stamps
    /// births and causes into the rewritten rows. Returns whether the size changed.
    fn repack(&mut self, snapshot: &Snapshot, view: &GridView, runs: &[SearchRun]) -> bool {
        let (rows, cols) = (snapshot.rows(), snapshot.cols());
        let now = Synced {
            generation: snapshot.generation(),
            view: *view,
            cursor: snapshot
                .cursor()
                .filter(|c| c.row < rows && c.col < cols)
                .map(|c| (c.row, c.col)),
            selection: snapshot.visible_selection(),
        };
        let resized = self.size != (cols, rows);
        let old = self
            .synced
            .filter(|old| !resized && old.view == now.view && old.generation <= now.generation);
        self.dirty.clear();
        self.dirty.resize(rows, old.is_none());
        if let Some(old) = old {
            for row in snapshot.rows_changed_since(old.generation) {
                mark(&mut self.dirty, row);
            }
            if old.cursor != now.cursor {
                for (row, _) in [old.cursor, now.cursor].into_iter().flatten() {
                    mark(&mut self.dirty, row);
                }
            }
            if old.selection != now.selection {
                let picked = |s: Option<SelectionSpan>, row: usize| {
                    s.and_then(|s| selected_cols(s, rows, cols, row))
                };
                for row in 0..rows {
                    if picked(old.selection, row) != picked(now.selection, row) {
                        mark(&mut self.dirty, row);
                    }
                }
            }
            mark_changed_rows(&self.runs, runs, &mut self.dirty);
        }
        if resized {
            self.texels = vec![0; rows * cols * GRID_TEXEL_BYTES];
            self.size = (cols, rows);
        }
        if self.age.is_some() && self.keys.len() != rows * cols {
            self.keys = vec![0; rows * cols];
            self.plain = vec![0; rows * cols * GRID_TEXEL_BYTES];
        }
        // The age state's calling protocol: begin; per dirty row, top to bottom, save the old
        // row, pack it (keys included), align it; then stamp and end.
        let ageing = self.begin_ages(snapshot, now.cursor);
        for row in 0..rows {
            if self.dirty.get(row) != Some(&true) {
                continue;
            }
            if let (true, Some(age)) = (ageing, self.age.as_mut()) {
                age.save_old_row(row, &self.plain, &self.keys);
            }
            self.pack_row(snapshot, view, &now, runs_in_row(runs, row), row);
            if let (true, Some(age)) = (ageing, self.age.as_mut()) {
                age.align_row(row, &self.plain, &self.keys);
            }
        }
        if ageing {
            self.end_ages();
        }
        self.synced = Some(now);
        self.runs.clear();
        self.runs.extend_from_slice(runs);
        resized
    }

    /// Starts this frame's bookkeeping when ages are on and adds the rows it forces to the
    /// dirty set (every row on a reveal frame, the sweep's rows on a sweep frame); whether ages
    /// run this frame. `cursor` is the on-grid cursor cell the grid marks; the typed path also
    /// needs the user to see it, so a hidden cursor counts as none.
    fn begin_ages(&mut self, snapshot: &Snapshot, cursor: Option<(usize, usize)>) -> bool {
        let (Some(age), Some(clock)) = (self.age.as_mut(), self.clock) else {
            return false;
        };
        let (cols, rows) = self.size;
        let shown = snapshot.cursor().is_some_and(|c| c.visible);
        let modes = snapshot.modes();
        let cursor = cursor.filter(|_| shown).map(|(row, col)| AgeCursor {
            row,
            col,
            pending_wrap: modes.cursor_pending_wrap,
        });
        let plan = age.begin(
            snapshot.row_ids(),
            cols,
            rows,
            modes.alt_screen,
            cursor,
            clock,
        );
        if plan.pack_all {
            self.dirty.fill(true);
        }
        for &row in &plan.rows {
            mark(&mut self.dirty, row);
        }
        true
    }

    /// Stamps the rewritten rows, copies their stamps to `texels`, and keeps what the frame
    /// reports: its causes, added to those not yet taken (a frame that failed to draw still
    /// owes its births), and the typed list `TililixPane` carries.
    fn end_ages(&mut self) {
        let Some(age) = self.age.as_mut() else {
            return;
        };
        age.stamp(&mut self.plain, &self.keys);
        let cols = self.size.0;
        let shown = self.texels.as_chunks_mut::<GRID_TEXEL_BYTES>().0;
        let plain = self.plain.as_chunks::<GRID_TEXEL_BYTES>().0;
        for (cell, (out, texel)) in shown.iter_mut().zip(plain).enumerate() {
            if self.dirty.get(cell / cols) == Some(&true) {
                copy_stamp(out, texel);
            }
        }
        let ages = age.end();
        self.births = self.births.union(ages.births);
        self.typed = typed_cells(&ages.typed);
        #[cfg(test)]
        {
            self.work = Some(ages.work);
        }
    }

    /// Causes stamped since the last call: what the frame that just synced reports to gtk.
    pub(crate) fn take_births(&mut self) -> CauseSet {
        std::mem::take(&mut self.births)
    }

    /// The typed list for `TililixPane`; empty while ages are off.
    pub(crate) fn typed_cells(&self) -> TypedCells {
        self.typed
    }

    /// Repacks changed rows and uploads them; returns bytes uploaded. Pre: context current.
    /// `highlights` are the frame's `sorted_runs`. The first sync, and the first after
    /// `forget` or a size change, sends every row; after a failed upload the next sync sends
    /// every row again.
    pub(crate) fn sync(
        &mut self,
        gl: &Gl,
        snapshot: &Snapshot,
        view: &GridView,
        highlights: &[SearchRun],
    ) -> Result<u64, GlError> {
        if self.texture.is_none() {
            self.synced = None;
        }
        let resized = self.repack(snapshot, view, highlights);
        let sent = self.upload(gl, resized);
        if sent.is_err() {
            self.synced = None;
        }
        sent
    }

    /// The grid texture; None before the first `sync`, after `forget`, or for an empty grid.
    /// After a failed `sync` it may hold only some of the changed rows (the next sync resends
    /// every row).
    pub(crate) fn texture(&self) -> Option<glow::NativeTexture> {
        self.texture
    }

    /// Sends the dirty rows, one upload per run of adjacent rows, (re)creating the texture
    /// after a size change; an empty grid holds no texture.
    fn upload(&mut self, gl: &Gl, resized: bool) -> Result<u64, GlError> {
        let (cols, rows) = self.size;
        if resized || cols == 0 || rows == 0 {
            if let Some(old) = self.texture.take() {
                gl.raw().texture_delete(old);
            }
        }
        if cols == 0 || rows == 0 {
            return Ok(0);
        }
        let size = texture_size(self.size)?;
        let texture = match self.texture {
            Some(texture) => texture,
            None => {
                check_size(gl, "cell grid", size)?;
                let texture = gl.raw().texture_new_rgba32ui(size)?;
                self.texture = Some(texture);
                texture
            }
        };
        let (mut sent, mut row) = (0, 0);
        while row < rows {
            if self.dirty.get(row) != Some(&true) {
                row += 1;
                continue;
            }
            let first = row;
            while self.dirty.get(row) == Some(&true) {
                row += 1;
            }
            gl.raw().texture_upload_rows_rgba32ui(
                texture,
                size.0,
                super::idx(first),
                super::idx(row - first),
                &self.texels,
            )?;
            sent += row - first;
        }
        Ok((sent * cols * GRID_TEXEL_BYTES) as u64)
    }

    /// GPU bytes held: `GRID_TEXEL_BYTES` per cell while a texture exists.
    pub(crate) fn bytes(&self) -> u64 {
        if self.texture.is_some() {
            self.texels.len() as u64
        } else {
            0
        }
    }

    /// The context is gone: drops the texture name without a GL call and the age state; the
    /// next sync sends every row, ages starting unknown.
    pub(crate) fn forget(&mut self) {
        self.texture = None;
        self.synced = None;
        self.drop_age();
    }

    /// Keeps cell ages while `clock` is Some, with this frame's clock. Switching on or off
    /// drops the state and repacks every row, so ages start unknown and an off grid holds no
    /// birth or cause bit.
    pub(crate) fn set_age(&mut self, clock: Option<AgeClock>) {
        if self.age.is_some() != clock.is_some() {
            self.drop_age();
            self.age = clock.map(|_| CellAge::default());
            self.synced = None;
        }
        self.clock = clock;
    }

    /// Drops the age state and everything derived from it.
    fn drop_age(&mut self) {
        self.age = None;
        self.clock = None;
        self.keys = Vec::new();
        self.plain = Vec::new();
        self.births = CauseSet::default();
        self.typed = TypedCells::default();
    }

    /// Frees the texture; the context must be current.
    pub(crate) fn delete(self, gl: &Gl) {
        if let Some(texture) = self.texture {
            gl.raw().texture_delete(texture);
        }
    }

    /// Packs viewport row `row` of `snapshot` into `texels`, and while ages are on its keys
    /// into `keys` and its un-highlighted texels into `plain`; `runs` are that row's highlights.
    fn pack_row(
        &mut self,
        snapshot: &Snapshot,
        view: &GridView,
        now: &Synced,
        runs: &[SearchRun],
        row: usize,
    ) {
        let (cols, rows) = self.size;
        let picked = now
            .selection
            .and_then(|s| selected_cols(s, rows, cols, row));
        let mut marks = Vec::new();
        row_marks(runs, cols, &mut marks);
        for (col, cell) in snapshot.screen().row(row).iter().enumerate().take(cols) {
            let selected = picked.is_some_and(|(first, last)| (first..=last).contains(&col));
            let mark = marks.get(col).copied().unwrap_or_default();
            let cursor = now.cursor == Some((row, col));
            let (texel, key) = pack_cell(cell, view, selected, cursor, mark);
            let at = row * cols + col;
            let bytes = at * GRID_TEXEL_BYTES..(at + 1) * GRID_TEXEL_BYTES;
            if let Some(out) = self.texels.get_mut(bytes.clone()) {
                write_texel(out, texel);
            }
            // Both empty while ages are off: nothing to keep.
            if let Some(slot) = self.keys.get_mut(at) {
                *slot = key;
            }
            if let Some(out) = self.plain.get_mut(bytes) {
                let plain = match mark {
                    Mark::None => texel,
                    _ => pack_cell(cell, view, selected, cursor, Mark::None).0,
                };
                write_texel(out, plain);
            }
        }
    }
}

/// Writes the four words of `texel` into `out` (`GRID_TEXEL_BYTES` bytes), native-endian.
fn write_texel(out: &mut [u8], texel: [u32; 4]) {
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(texel) {
        *bytes = word.to_ne_bytes();
    }
}

/// Copies `from`'s age stamp (word 3, word 2 bits 29–31) into `to`.
fn copy_stamp(to: &mut [u8; GRID_TEXEL_BYTES], from: &[u8; GRID_TEXEL_BYTES]) {
    let mask = (((1u32 << age::CAUSE_BITS) - 1) << age::CAUSE_SHIFT).to_ne_bytes();
    for i in 0..4 {
        to[8 + i] = to[8 + i] & !mask[i] | from[8 + i] & mask[i];
    }
    to[12..].copy_from_slice(&from[12..]);
}

/// Marks `row` when it exists.
fn mark(dirty: &mut [bool], row: usize) {
    if let Some(d) = dirty.get_mut(row) {
        *d = true;
    }
}

/// `(cols, rows)` as GL texture sides.
fn texture_size((cols, rows): (usize, usize)) -> Result<(u32, u32), GlError> {
    let side = |n: usize| {
        u32::try_from(n).map_err(|_| GlError::Other(format!("cell grid side {n} exceeds u32")))
    };
    Ok((side(cols)?, side(rows)?))
}

/// The bookkeeping's clock for a frame at `now_us` seen by gtk as `inputs`.
pub(crate) fn age_clock(now_us: i64, inputs: &AgeInputs) -> AgeClock {
    AgeClock {
        now_us,
        typed_key_us: inputs.typed_key_us,
        paste_open: inputs.paste_open,
        viewport_moves: inputs.viewport_moves,
        scroll_delta: inputs.scroll_delta,
        relayout: inputs.relayout,
    }
}

/// `list` as `TililixPane` carries it: at most `TYPED_CELLS` entries, newest first.
fn typed_cells(list: &TypedList) -> TypedCells {
    let mut out = TypedCells::default();
    for (slot, cell) in out.cells.iter_mut().zip(list.as_slice()) {
        *slot = [cell.col, cell.row, cell.birth_ms];
        out.count += 1;
    }
    out
}

/// Test seam (feature `test-egl`): one pane's cell grid without a renderer, so GL tests can
/// count what each sync sends and read the texture back.
#[cfg(feature = "test-egl")]
#[derive(Debug, Default)]
pub struct GridProbe {
    grid: CellGrid,
}

#[cfg(feature = "test-egl")]
impl GridProbe {
    /// No texture until the first `sync`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Syncs as a frame drawn with `params` would; bytes sent. Pre: context current.
    pub fn sync(
        &mut self,
        gl: &Gl,
        snapshot: &Snapshot,
        params: &FrameParams,
    ) -> Result<u64, GlError> {
        let palette = FramePalette::new(snapshot.colors(), snapshot.modes().reverse_video, params);
        self.grid.sync(
            gl,
            snapshot,
            &GridView::new(&palette),
            &sorted_runs(snapshot),
        )
    }

    /// Keeps cell ages with the clock of a frame at `now_us` seen by gtk as `inputs` (None:
    /// off), as `sync_grid` does for a stack that uses them. Set before each `sync`.
    pub fn set_age(&mut self, age: Option<(i64, AgeInputs)>) {
        self.grid
            .set_age(age.map(|(now_us, inputs)| age_clock(now_us, &inputs)));
    }

    /// Causes the syncs since the last call stamped.
    pub fn take_births(&mut self) -> CauseSet {
        self.grid.take_births()
    }

    /// The texture's texels, row 0 first, as `[code point, text word, background word, birth]`.
    /// Pre: context current, after a `sync`.
    pub fn texels(&self, gl: &Gl) -> Result<Vec<[u32; 4]>, GlError> {
        let texture = self
            .grid
            .texture()
            .ok_or_else(|| GlError::Other("no cell grid texture".to_owned()))?;
        let size = texture_size(self.grid.size)?;
        let raw = gl.raw();
        let framebuffer = raw.framebuffer_for(texture)?;
        raw.bind_framebuffer(Some(framebuffer));
        let bytes = raw.read_rgba32ui(size);
        raw.bind_framebuffer(None);
        raw.framebuffer_delete(framebuffer);
        Ok(bytes?
            .as_chunks::<GRID_TEXEL_BYTES>()
            .0
            .iter()
            .map(|t| {
                let w = |i: usize| u32::from_ne_bytes([t[i], t[i + 1], t[i + 2], t[i + 3]]);
                [w(0), w(4), w(8), w(12)]
            })
            .collect())
    }

    /// Frees the texture; the context must be current.
    pub fn delete(self, gl: &Gl) {
        self.grid.delete(gl);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::colors::tests::params;
    use crate::frame::search::{sorted_runs, tests::highlight, Mark};
    use crate::types::SearchColors;
    use crate::types::{AgeInputs, CauseSet, CellCause, FrameParams, UnfocusedEffects};
    use tililix_vt::Terminal;

    /// Default foreground and scheme background of every test terminal.
    const FG: [u8; 3] = [200, 201, 202];
    const SCHEME: [u8; 3] = [10, 11, 12];
    /// `params().background`: the tinted default background role.
    const TINT: [u8; 3] = [30, 31, 46];

    fn terminal(rows: usize, cols: usize) -> Terminal {
        history_terminal(rows, cols, 0)
    }

    /// `terminal` keeping `scrollback` lines of history.
    fn history_terminal(rows: usize, cols: usize, scrollback: usize) -> Terminal {
        let mut term = Terminal::new(rows, cols, scrollback).expect("terminal");
        term.set_default_colors(
            (FG[0], FG[1], FG[2]),
            (SCHEME[0], SCHEME[1], SCHEME[2]),
            None,
            &[],
        );
        term
    }

    /// Feeds `bytes`, then refreshes `snap` in place so row generations advance.
    fn refresh(term: &mut Terminal, snap: &mut Snapshot, bytes: &[u8]) {
        term.feed(bytes);
        let render = term.render_handle();
        let mut guard = render.lock();
        term.begin_snapshot(&mut guard, snap);
        guard.finish_snapshot(snap);
    }

    fn view(snap: &Snapshot, params: &FrameParams) -> GridView {
        GridView::new(&FramePalette::new(
            snap.colors(),
            snap.modes().reverse_video,
            params,
        ))
    }

    /// Row 0 after feeding `bytes`, packed without selection or cursor marks.
    fn row0(term: &mut Terminal, bytes: &[u8], params: &FrameParams) -> Vec<[u32; 4]> {
        let mut snap = Snapshot::new();
        refresh(term, &mut snap, bytes);
        let view = view(&snap, params);
        snap.screen()
            .row(0)
            .iter()
            .map(|c| pack_cell(c, &view, false, false, Mark::None).0)
            .collect()
    }

    #[test]
    fn grid_pack_code_point_wide_and_blank() {
        let t = row0(&mut terminal(1, 5), "a 中".as_bytes(), &params());
        let codes: Vec<u32> = t.iter().map(|t| t[0]).collect();
        assert_eq!(codes, [u32::from('a'), 0, 0x4E2D, 0, 0]);
        assert_eq!(t[2][2] >> 24, FLAG_SCHEME_BACKGROUND, "first half: no mark");
        assert_eq!(
            t[3][2] >> 24,
            FLAG_WIDE_SECOND_HALF | FLAG_SCHEME_BACKGROUND
        );
        assert_eq!(t[0][3], 0, "reserved word");
    }

    #[test]
    fn grid_pack_colours_after_inverse_and_decscnm() {
        let t = row0(
            &mut terminal(1, 4),
            b"\x1b[38;2;1;2;3;48;2;4;5;6mA\x1b[7mB\x1b[0mC",
            &params(),
        );
        assert_eq!(t[0], [u32::from('A'), word([1, 2, 3]), word([4, 5, 6]), 0]);
        assert_eq!(
            t[1],
            [u32::from('B'), word([4, 5, 6]), word([1, 2, 3]), 0],
            "inverse"
        );
        let plain = word(TINT) | FLAG_SCHEME_BACKGROUND << 24;
        assert_eq!(
            t[2],
            [u32::from('C'), word(FG), plain, 0],
            "tinted default role"
        );
        let t = row0(&mut terminal(1, 4), b"\x1b[?5hC\x1b[7mD", &params());
        let swapped = word(FG) | FLAG_SCHEME_BACKGROUND << 24;
        assert_eq!(t[0], [u32::from('C'), word(TINT), swapped, 0], "DECSCNM");
        assert_eq!(
            t[1],
            [u32::from('D'), word(FG), word(TINT), 0],
            "inverse under DECSCNM"
        );
    }

    #[test]
    fn grid_pack_style_bits() {
        let t = row0(&mut terminal(1, 3), b"\x1b[1;3;2;4;9mA\x1b[0mB", &params());
        let all = STYLE_BOLD | STYLE_ITALIC | STYLE_FAINT | STYLE_UNDERLINE | STYLE_STRIKETHROUGH;
        assert_eq!(all, 1 | 2 | 4 | 8 | 16);
        assert_eq!((t[0][1] >> 24, t[1][1] >> 24), (all, 0));
    }

    /// Shaders see one underline bit whatever the style.
    #[test]
    fn grid_pack_every_underline_style_sets_the_underline_bit() {
        let t = row0(
            &mut terminal(1, 6),
            b"\x1b[4:1mA\x1b[4:2mB\x1b[4:3mC\x1b[4:4mD\x1b[4:5mE\x1b[24mF",
            &params(),
        );
        let bits: Vec<u32> = t.iter().map(|c| c[1] >> 24).collect();
        let u = STYLE_UNDERLINE;
        assert_eq!(bits, vec![u, u, u, u, u, 0]);
    }

    #[test]
    fn grid_pack_flag_bits() {
        let mut snap = Snapshot::new();
        refresh(&mut terminal(1, 2), &mut snap, b"x");
        let v = view(&snap, &params());
        let cell = snap.screen().cell(0, 0);
        assert_eq!(
            pack_cell(cell, &v, true, false, Mark::None).0[2] >> 24,
            1 | 16,
            "selected"
        );
        assert_eq!(
            pack_cell(cell, &v, false, true, Mark::None).0[2] >> 24,
            2 | 16,
            "cursor"
        );
        let flags = [
            FLAG_SELECTED,
            FLAG_CURSOR,
            FLAG_WIDE_SECOND_HALF,
            FLAG_MORE,
            FLAG_SCHEME_BACKGROUND,
        ];
        assert_eq!(flags, [1, 2, 4, 8, 16]);
    }

    #[test]
    fn grid_pack_concealed_and_redacted_keep_their_colours() {
        let t = row0(
            &mut terminal(1, 2),
            b"\x1b[8;38;2;1;2;3;48;2;4;5;6mS",
            &params(),
        );
        assert_eq!(t[0], [0, word([1, 2, 3]), word([4, 5, 6]), 0], "concealed");
        let mut p = params();
        p.focused = false;
        p.unfocused = UnfocusedEffects {
            transparency: 0.9,
            desaturation: 0.0,
        };
        let t = row0(&mut terminal(1, 2), b"\x1b[38;2;1;2;3mR", &p);
        let bg = word(TINT) | FLAG_SCHEME_BACKGROUND << 24;
        assert_eq!(
            t[0],
            [0, word([1, 2, 3]), bg, 0],
            "redacted, colours before effects"
        );
    }

    #[test]
    fn grid_pack_kitty_above_keeps_the_character() {
        let mut term = terminal(1, 4);
        tililix_vt::enable_kitty_graphics(&mut term, 1 << 20).expect("kitty graphics");
        let mut snap = Snapshot::new();
        refresh(
            &mut term,
            &mut snap,
            b"abc\x1b[1;2H\x1b_Ga=T,f=32,s=1,v=1,c=1,r=1,i=3,z=1,C=1,q=2;AAD//w==\x1b\\",
        );
        assert!(!snap.kitty().entries.is_empty(), "image over 'b'");
        let v = view(&snap, &params());
        let b = pack_cell(snap.screen().cell(0, 1), &v, false, false, Mark::None).0;
        assert_eq!(b[0], u32::from('b'));
    }

    #[test]
    fn grid_pack_image_placeholders_pack_no_character_and_no_lines() {
        // Underline + strikethrough on, fg = image id 3, SGR 58 = placement id 1.
        let t = row0(
            &mut terminal(1, 3),
            "\x1b[4;9;38;5;3;58;5;1m\u{10EEEE}\u{305}\u{305}".as_bytes(),
            &params(),
        );
        assert_eq!(t[0][0], 0, "no character");
        assert_eq!(
            t[0][1] >> 24 & (STYLE_UNDERLINE | STYLE_STRIKETHROUGH),
            0,
            "no lines"
        );
        assert_eq!(
            t[0][2] >> 24,
            FLAG_SCHEME_BACKGROUND,
            "background kept, no `more` mark"
        );
    }

    #[test]
    fn grid_pack_concealed_and_redacted_graphemes_lose_more() {
        let t = row0(&mut terminal(1, 2), "\x1b[8me\u{301}".as_bytes(), &params());
        assert_eq!(t[0][0], 0, "concealed");
        assert_eq!(
            t[0][2] >> 24,
            FLAG_SCHEME_BACKGROUND,
            "concealed: no more mark"
        );
        let mut p = params();
        p.focused = false;
        p.unfocused = UnfocusedEffects {
            transparency: 0.9,
            desaturation: 0.0,
        };
        let t = row0(&mut terminal(1, 2), "e\u{301}".as_bytes(), &p);
        assert_eq!(t[0][0], 0, "redacted");
        assert_eq!(
            t[0][2] >> 24,
            FLAG_SCHEME_BACKGROUND,
            "redacted: no more mark"
        );
    }

    #[test]
    fn grid_pack_concealed_cells_drop_their_lines() {
        let t = row0(&mut terminal(1, 2), b"\x1b[1;4;9;8mS\x1b[28mT", &params());
        assert_eq!(
            t[0][1] >> 24,
            STYLE_BOLD,
            "concealed: no underline or strikethrough"
        );
        let lines = STYLE_BOLD | STYLE_UNDERLINE | STYLE_STRIKETHROUGH;
        assert_eq!(t[1][1] >> 24, lines, "revealed");
    }

    #[test]
    fn grid_pack_grapheme_sets_more() {
        let t = row0(&mut terminal(1, 2), "e\u{301}".as_bytes(), &params());
        assert_eq!(t[0][0], u32::from('e'));
        assert_eq!(t[0][2] >> 24, FLAG_MORE | FLAG_SCHEME_BACKGROUND);
    }

    #[test]
    fn pond_flag_ignores_selection() {
        let mut snap = Snapshot::new();
        refresh(
            &mut terminal(1, 2),
            &mut snap,
            b"\x1b[48;2;10;11;12mX\x1b[48;2;10;11;13mY",
        );
        let v = view(&snap, &params());
        let row = snap.screen().row(0);
        let both = (FLAG_SELECTED | FLAG_SCHEME_BACKGROUND) << 24;
        assert_eq!(
            pack_cell(&row[0], &v, true, false, Mark::None).0[2],
            word(TINT) | both
        );
        assert_eq!(
            pack_cell(&row[1], &v, true, false, Mark::None).0[2],
            word([10, 11, 13]) | FLAG_SELECTED << 24,
            "one shade off"
        );
    }

    /// Texel `(row, col)` of `grid`'s CPU copy.
    fn texel(grid: &CellGrid, row: usize, col: usize) -> [u32; 4] {
        let at = (row * grid.size.0 + col) * GRID_TEXEL_BYTES;
        let t = &grid.texels[at..at + GRID_TEXEL_BYTES];
        let w = |i: usize| u32::from_ne_bytes([t[i], t[i + 1], t[i + 2], t[i + 3]]);
        [w(0), w(4), w(8), w(12)]
    }

    /// Rows the last repack rewrote.
    fn dirty(grid: &CellGrid) -> Vec<usize> {
        grid.dirty
            .iter()
            .enumerate()
            .filter_map(|(row, &d)| d.then_some(row))
            .collect()
    }

    /// A 4×6 terminal fed `bytes` and its grid after a first repack.
    fn synced(bytes: &[u8]) -> (Terminal, Snapshot, CellGrid) {
        let mut term = terminal(4, 6);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, bytes);
        let mut grid = CellGrid::default();
        grid.repack(&snap, &view(&snap, &params()), &sorted_runs(&snap));
        (term, snap, grid)
    }

    /// Feeds `bytes`, refreshes and repacks with `params()`; whether the size changed.
    fn step(term: &mut Terminal, snap: &mut Snapshot, grid: &mut CellGrid, bytes: &[u8]) -> bool {
        refresh(term, snap, bytes);
        grid.repack(snap, &view(snap, &params()), &sorted_runs(snap))
    }

    #[test]
    fn grid_pack_marks_selection_and_cursor_from_the_snapshot() {
        let (_term, mut snap, mut grid) = synced(b"ab");
        snap.set_selection(Some(((0, 0), (0, 0))));
        grid.repack(&snap, &view(&snap, &params()), &sorted_runs(&snap));
        assert_eq!(texel(&grid, 0, 0)[0], u32::from('a'));
        assert_eq!(
            texel(&grid, 0, 0)[2] >> 24,
            FLAG_SELECTED | FLAG_SCHEME_BACKGROUND
        );
        assert_eq!(texel(&grid, 0, 1)[2] >> 24, FLAG_SCHEME_BACKGROUND);
        assert_eq!(
            texel(&grid, 0, 2)[2] >> 24,
            FLAG_CURSOR | FLAG_SCHEME_BACKGROUND
        );
    }

    #[test]
    fn grid_dirty_first_repack_packs_every_row() {
        let (_term, _snap, grid) = synced(b"ab");
        assert_eq!(dirty(&grid), [0, 1, 2, 3]);
        assert_eq!(texel(&grid, 0, 1)[0], u32::from('b'));
    }

    #[test]
    fn grid_dirty_still_frame_packs_nothing() {
        let (mut term, mut snap, mut grid) = synced(b"ab");
        assert!(!step(&mut term, &mut snap, &mut grid, b""));
        assert!(dirty(&grid).is_empty());
    }

    #[test]
    fn grid_dirty_typing_marks_one_row() {
        let (mut term, mut snap, mut grid) = synced(b"ab");
        step(&mut term, &mut snap, &mut grid, b"c");
        assert_eq!(dirty(&grid), [0]);
    }

    #[test]
    fn grid_dirty_cursor_move_marks_old_and_new_rows() {
        let (mut term, mut snap, mut grid) = synced(b"ab");
        step(&mut term, &mut snap, &mut grid, b"\x1b[3;1H");
        assert_eq!(dirty(&grid), [0, 2]);
    }

    #[test]
    fn grid_dirty_selection_marks_rows_entering_and_leaving() {
        let (_term, mut snap, mut grid) = synced(b"ab");
        let v = view(&snap, &params());
        snap.set_selection(Some(((1, 0), (1, 2))));
        grid.repack(&snap, &v, &sorted_runs(&snap));
        assert_eq!(dirty(&grid), [1]);
        snap.set_selection(Some(((2, 0), (2, 2))));
        grid.repack(&snap, &v, &sorted_runs(&snap));
        assert_eq!(dirty(&grid), [1, 2]);
        snap.set_selection(None);
        grid.repack(&snap, &v, &sorted_runs(&snap));
        assert_eq!(dirty(&grid), [2]);
    }

    #[test]
    fn grid_dirty_view_change_marks_every_row() {
        let (_term, snap, mut grid) = synced(b"ab");
        let mut p = params();
        p.focused = false;
        p.unfocused = UnfocusedEffects {
            transparency: 0.0,
            desaturation: 0.5,
        };
        assert!(!grid.repack(&snap, &view(&snap, &p), &sorted_runs(&snap)));
        assert_eq!(dirty(&grid), [0, 1, 2, 3]);
    }

    #[test]
    fn grid_dirty_resize_marks_every_row() {
        let (mut term, mut snap, mut grid) = synced(b"ab");
        term.resize(5, 6).expect("resize");
        assert!(step(&mut term, &mut snap, &mut grid, b""));
        assert_eq!(dirty(&grid), [0, 1, 2, 3, 4]);
        assert_eq!(grid.texels.len(), 5 * 6 * GRID_TEXEL_BYTES);
    }

    #[test]
    fn grid_dirty_forget_resends_every_row() {
        let (mut term, mut snap, mut grid) = synced(b"ab");
        grid.forget();
        step(&mut term, &mut snap, &mut grid, b"");
        assert_eq!(dirty(&grid), [0, 1, 2, 3]);
        assert_eq!(grid.bytes(), 0, "no texture, no GPU bytes");
    }

    /// A frame's clock at `ms` with no key, paste or viewport move.
    fn clock(ms: i64) -> Option<AgeClock> {
        Some(age_clock(ms * 1_000, &AgeInputs::default()))
    }

    #[test]
    fn turning_ages_on_or_off_repacks_every_row() {
        let (_term, snap, mut grid) = synced(b"ab");
        let v = view(&snap, &params());
        grid.set_age(None);
        grid.repack(&snap, &v, &sorted_runs(&snap));
        assert!(dirty(&grid).is_empty(), "still off: nothing");
        grid.set_age(clock(1_000));
        grid.repack(&snap, &v, &sorted_runs(&snap));
        assert_eq!(dirty(&grid), [0, 1, 2, 3], "on");
        grid.set_age(clock(1_016));
        grid.repack(&snap, &v, &sorted_runs(&snap));
        assert!(dirty(&grid).is_empty(), "still on: nothing");
        grid.set_age(None);
        grid.repack(&snap, &v, &sorted_runs(&snap));
        assert_eq!(dirty(&grid), [0, 1, 2, 3], "off");
    }

    #[test]
    fn keys_fill_while_ages_are_on_and_free_when_off() {
        let (_term, snap, mut grid) = synced("é\x1b[8mS".as_bytes());
        assert!(
            grid.keys.is_empty() && grid.plain.is_empty(),
            "off: no keys"
        );
        grid.set_age(clock(1_000));
        grid.repack(&snap, &view(&snap, &params()), &sorted_runs(&snap));
        assert_eq!(grid.keys.len(), 4 * 6);
        assert_eq!(grid.plain, grid.texels, "no highlight: the same texels");
        let screen = snap.screen();
        for col in 0..6 {
            assert_eq!(
                grid.keys[col],
                age::cell_key(screen.cell(0, col)),
                "col {col}"
            );
        }
        assert_ne!(grid.keys[1], 0, "the concealed S keeps its key");
        assert_eq!(texel(&grid, 0, 1)[0], 0, "while its texel hides it");
        grid.set_age(None);
        assert!(
            grid.keys.is_empty() && grid.plain.is_empty() && grid.age.is_none(),
            "off: freed"
        );
        grid.set_age(clock(2_000));
        grid.repack(&snap, &view(&snap, &params()), &sorted_runs(&snap));
        grid.forget();
        assert!(
            grid.keys.is_empty() && grid.plain.is_empty() && grid.age.is_none(),
            "forget drops the state"
        );
    }

    /// (birth, cause) of texel `(row, col)`, the cause as `tililixCellCause` reads it.
    fn age_at(grid: &CellGrid, row: usize, col: usize) -> (u32, u32) {
        let t = texel(grid, row, col);
        let cause = if t[3] == 0 {
            0
        } else {
            (t[2] >> age::CAUSE_SHIFT) + 1
        };
        (t[3], cause)
    }

    /// Feeds `bytes`, refreshes and repacks with ages on: a frame at `ms` seen with `inputs`.
    fn aged(
        term: &mut Terminal,
        snap: &mut Snapshot,
        grid: &mut CellGrid,
        ms: i64,
        inputs: AgeInputs,
        bytes: &[u8],
    ) {
        refresh(term, snap, bytes);
        grid.set_age(Some(age_clock(ms * 1_000, &inputs)));
        grid.repack(snap, &view(snap, &params()), &sorted_runs(snap));
    }

    /// The set of `causes`.
    fn causes(causes: &[CellCause]) -> CauseSet {
        let mut set = CauseSet::default();
        for cause in causes {
            set.insert(*cause);
        }
        set
    }

    #[test]
    fn births_and_causes_through_real_row_ids() {
        use CellCause::{Pasted, Scrolled, Swap, Typed, Written};
        let (w, t, p) = (Written as u32, Typed as u32, Pasted as u32);
        let (s, x) = (Scrolled as u32, Swap as u32);
        let mut term = history_terminal(4, 6, 100);
        let mut snap = Snapshot::new();
        let mut grid = CellGrid::default();
        let none = AgeInputs::default();
        let (term, snap, grid) = (&mut term, &mut snap, &mut grid);
        aged(term, snap, grid, 10, none, b"ab\r\ncd");
        assert_eq!(age_at(grid, 0, 0), (0, 0), "first frame: unknown");
        assert_eq!(grid.take_births(), causes(&[]));
        aged(term, snap, grid, 20, none, b"x");
        assert_eq!(age_at(grid, 1, 2), (20, w), "births use the cell clock");
        assert_eq!(age_at(grid, 1, 0), (0, 0), "unchanged");
        assert_eq!(grid.take_births(), causes(&[Written]));
        // Three line feeds: "cdx" moves from row 1 to row 0, "ab" goes to history.
        aged(term, snap, grid, 30, none, b"\r\n1\r\n2\r\n3");
        assert_eq!(age_at(grid, 0, 2), (20, w), "a moved row keeps its births");
        assert_eq!(age_at(grid, 0, 0), (0, 0));
        assert_eq!(age_at(grid, 3, 0), (30, w), "new line");
        assert_eq!(grid.take_births(), causes(&[Written]));
        aged(
            term,
            snap,
            grid,
            40,
            none,
            b"\x1b[H\x1b[2Jcdx\r\n1\r\n2\r\n3",
        );
        assert_eq!(age_at(grid, 0, 2), (20, w), "identical repaint: no birth");
        assert_eq!(age_at(grid, 3, 0), (30, w));
        assert_eq!(grid.take_births(), causes(&[]));
        let typing = AgeInputs {
            typed_key_us: Some(45_000),
            ..none
        };
        aged(term, snap, grid, 50, typing, b"y");
        assert_eq!(age_at(grid, 3, 1), (50, t), "typed at the cursor");
        assert_eq!(grid.take_births(), causes(&[Typed]));
        let typed = grid.typed_cells();
        assert_eq!((typed.count, typed.cells[0]), (1, [1, 3, 50]));
        let pasting = AgeInputs {
            paste_open: true,
            ..typing
        };
        aged(term, snap, grid, 60, pasting, b"zz");
        assert_eq!(age_at(grid, 3, 2), (60, p), "pasted outranks typed");
        assert_eq!(age_at(grid, 3, 3), (60, p));
        assert_eq!(grid.take_births(), causes(&[Pasted]));
        assert_eq!(
            grid.typed_cells().count,
            1,
            "pasted cells stay out of the list"
        );
        term.scroll_viewport_delta(-1);
        let scrolled = AgeInputs {
            viewport_moves: 1,
            ..none
        };
        aged(term, snap, grid, 70, scrolled, b"");
        assert_eq!(texel(grid, 0, 0)[0], u32::from('a'));
        assert_eq!(age_at(grid, 0, 0), (70, s), "revealed by the user's scroll");
        assert_eq!(age_at(grid, 1, 2), (20, w), "on screen before: kept");
        assert_eq!(grid.typed_cells().count, 0, "the typed cell left the view");
        term.scroll_viewport_bottom();
        let back = AgeInputs {
            viewport_moves: 2,
            ..none
        };
        aged(term, snap, grid, 80, back, b"");
        assert_eq!(age_at(grid, 3, 1), (80, s), "back into view");
        assert_eq!(grid.take_births(), causes(&[Scrolled]));
        aged(term, snap, grid, 90, back, b"\x1b[?1049h\x1b[Hq");
        assert_eq!(age_at(grid, 0, 0), (90, x), "a screen switch");
        assert_eq!(grid.take_births(), causes(&[Swap]));
    }

    /// The snapshot's cursor cell.
    fn cursor_at(snap: &Snapshot) -> Option<(usize, usize)> {
        snap.cursor().map(|c| (c.row, c.col))
    }

    #[test]
    fn a_key_typed_into_the_last_column_is_typed() {
        let t = CellCause::Typed as u32;
        let mut term = terminal(3, 6);
        let mut snap = Snapshot::new();
        let mut grid = CellGrid::default();
        let (term, snap, grid) = (&mut term, &mut snap, &mut grid);
        let none = AgeInputs::default();
        aged(term, snap, grid, 10, none, b"$ abc");
        let typing = AgeInputs {
            typed_key_us: Some(15_000),
            ..none
        };
        aged(term, snap, grid, 20, typing, b"d");
        assert_eq!(cursor_at(snap), Some((0, 5)), "pending wrap");
        assert_eq!(age_at(grid, 0, 5), (20, t));
    }

    #[test]
    fn typing_into_the_bottom_right_corner_then_scrolling_stays_typed() {
        let t = CellCause::Typed as u32;
        // History keeps the rows' ids through the scroll.
        let mut term = history_terminal(3, 6, 10);
        let mut snap = Snapshot::new();
        let mut grid = CellGrid::default();
        let (term, snap, grid) = (&mut term, &mut snap, &mut grid);
        let none = AgeInputs::default();
        aged(term, snap, grid, 10, none, b"one\r\ntwo\r\n$ abc");
        let typing = |ms: i64| AgeInputs {
            typed_key_us: Some(ms * 1_000),
            ..none
        };
        aged(term, snap, grid, 20, typing(15), b"d");
        assert_eq!(cursor_at(snap), Some((2, 5)), "pending wrap, no scroll");
        assert_eq!(age_at(grid, 2, 5), (20, t), "the corner");
        aged(term, snap, grid, 30, typing(25), b"e");
        assert_eq!(texel(grid, 1, 5)[0], u32::from('d'), "scrolled up");
        assert_eq!(age_at(grid, 1, 5), (20, t), "moved with its birth");
        assert_eq!(age_at(grid, 2, 0), (30, t), "wrapped onto the new line");
    }

    #[test]
    fn keys_that_wrap_into_the_bottom_right_corner_are_typed() {
        let t = CellCause::Typed as u32;
        for (lines, scrolls) in [
            (&b"one\r\n$ abc"[..], false),
            (b"one\r\ntwo\r\n$ abc", true),
        ] {
            // History keeps the rows' ids through the scroll.
            let mut term = history_terminal(3, 6, 10);
            let mut snap = Snapshot::new();
            let mut grid = CellGrid::default();
            let (term, snap, grid) = (&mut term, &mut snap, &mut grid);
            aged(term, snap, grid, 10, AgeInputs::default(), lines);
            let typing = AgeInputs {
                typed_key_us: Some(15_000),
                ..AgeInputs::default()
            };
            // d fills the old cursor's row, e to j the next one, the cursor stays on j.
            aged(term, snap, grid, 20, typing, b"defghij");
            assert_eq!(cursor_at(snap), Some((2, 5)), "scrolls: {scrolls}");
            assert!(snap.modes().cursor_pending_wrap);
            // Row 1 either way: d was typed there, or typed on row 2 and scrolled up.
            assert_eq!(texel(grid, 1, 5)[0], u32::from('d'), "scrolls: {scrolls}");
            assert_eq!(age_at(grid, 1, 5), (20, t), "scrolls: {scrolls}");
            assert_eq!(age_at(grid, 2, 0), (20, t), "scrolls: {scrolls}");
            assert_eq!(
                age_at(grid, 2, 5),
                (20, t),
                "the corner, scrolls: {scrolls}"
            );
        }
    }

    #[test]
    fn a_wrapped_wide_character_leaves_an_unborn_spacer_head() {
        let w = CellCause::Written as u32;
        let mut term = terminal(3, 3);
        let mut snap = Snapshot::new();
        let mut grid = CellGrid::default();
        let (term, snap, grid) = (&mut term, &mut snap, &mut grid);
        let none = AgeInputs::default();
        aged(term, snap, grid, 10, none, b"a");
        aged(term, snap, grid, 20, none, b"b");
        aged(term, snap, grid, 30, none, "中".as_bytes());
        assert_eq!(age_at(grid, 0, 1), (20, w));
        assert_eq!(age_at(grid, 0, 2), (0, 0), "the head copies nothing");
        assert_eq!(age_at(grid, 1, 0), (30, w));
        assert_eq!(
            age_at(grid, 1, 1),
            (30, w),
            "the tail copies its first half"
        );
    }

    #[test]
    fn births_of_frames_never_taken_add_up() {
        let mut term = terminal(3, 6);
        let mut snap = Snapshot::new();
        let mut grid = CellGrid::default();
        let (term, snap, grid) = (&mut term, &mut snap, &mut grid);
        let none = AgeInputs::default();
        aged(term, snap, grid, 10, none, b"$ ");
        let typing = AgeInputs {
            typed_key_us: Some(15_000),
            ..none
        };
        aged(term, snap, grid, 20, typing, b"a");
        aged(term, snap, grid, 30, none, b"\r\nout");
        aged(term, snap, grid, 40, none, b"");
        assert_eq!(
            grid.take_births(),
            causes(&[CellCause::Typed, CellCause::Written])
        );
        assert_eq!(grid.take_births(), causes(&[]), "taken");
    }

    /// `aged` with search matches `lit` (absolute spans; none = no highlight) set on the
    /// refreshed snapshot.
    fn aged_lit(
        (term, snap, grid): (&mut Terminal, &mut Snapshot, &mut CellGrid),
        ms: i64,
        inputs: AgeInputs,
        bytes: &[u8],
        lit: &[SelectionSpan],
    ) {
        refresh(term, snap, bytes);
        highlight(snap, lit, None);
        grid.set_age(Some(age_clock(ms * 1_000, &inputs)));
        grid.repack(snap, &view(snap, &params()), &sorted_runs(snap));
    }

    #[test]
    fn highlights_coming_and_going_leave_births_and_causes_unchanged() {
        let w = CellCause::Written as u32;
        let (mut term, mut snap, mut grid) = (terminal(3, 8), Snapshot::new(), CellGrid::default());
        let none = AgeInputs::default();
        aged_lit((&mut term, &mut snap, &mut grid), 10, none, b"", &[]);
        // The cursor goes back onto the "f": the typed path covers it on the next frames.
        aged_lit(
            (&mut term, &mut snap, &mut grid),
            20,
            none,
            b"foo\x1b[1G",
            &[],
        );
        let born: Vec<_> = (0..3).map(|col| age_at(&grid, 0, col)).collect();
        assert_eq!(born, [(20, w); 3]);
        assert_eq!(grid.take_births(), causes(&[CellCause::Written]));
        let typing = AgeInputs {
            typed_key_us: Some(25_000),
            ..none
        };
        let foo = [((0, 0), (0, 2))];
        aged_lit((&mut term, &mut snap, &mut grid), 30, typing, b"", &foo);
        assert_eq!(dirty(&grid), [0], "the highlight rewrote the row");
        let lit: Vec<_> = (0..3).map(|col| age_at(&grid, 0, col)).collect();
        assert_eq!(lit, born, "highlighted");
        aged_lit((&mut term, &mut snap, &mut grid), 40, typing, b"", &[]);
        assert_eq!(dirty(&grid), [0]);
        let plain: Vec<_> = (0..3).map(|col| age_at(&grid, 0, col)).collect();
        assert_eq!(plain, born, "highlight gone");
        assert_eq!(grid.take_births(), causes(&[]));
    }

    #[test]
    fn highlighted_blanks_stay_unborn() {
        let (mut term, mut snap, mut grid) = (terminal(3, 8), Snapshot::new(), CellGrid::default());
        let none = AgeInputs::default();
        aged_lit((&mut term, &mut snap, &mut grid), 10, none, b"a   b", &[]);
        let spaces = [((0, 1), (0, 3))];
        aged_lit((&mut term, &mut snap, &mut grid), 20, none, b"", &spaces);
        assert_eq!(dirty(&grid), [0]);
        assert_ne!(
            texel(&grid, 0, 2)[2] >> 24 & FLAG_SCHEME_BACKGROUND,
            FLAG_SCHEME_BACKGROUND,
            "the highlighted blank shows no scheme mark"
        );
        for col in 1..4 {
            assert_eq!(age_at(&grid, 0, col), (0, 0), "col {col}");
        }
        assert_eq!(grid.take_births(), causes(&[]));
    }

    #[test]
    fn new_text_under_a_highlight_is_born() {
        let w = CellCause::Written as u32;
        let (mut term, mut snap, mut grid) = (terminal(3, 8), Snapshot::new(), CellGrid::default());
        let none = AgeInputs::default();
        let first = [((0, 0), (0, 2))];
        aged_lit((&mut term, &mut snap, &mut grid), 10, none, b"foo", &first);
        aged_lit(
            (&mut term, &mut snap, &mut grid),
            20,
            none,
            b"\x1b[1Gbar",
            &first,
        );
        let born: Vec<_> = (0..3).map(|col| age_at(&grid, 0, col)).collect();
        assert_eq!(born, [(20, w); 3]);
        assert_eq!(grid.take_births(), causes(&[CellCause::Written]));
    }

    #[test]
    fn ages_off_leave_word_three_and_cause_bits_zero() {
        let (mut term, mut snap, mut grid) = synced(b"ab\x1b[1;31mc");
        let no_ages = |grid: &CellGrid| {
            (0..4).all(|r| {
                (0..6).all(|c| {
                    let t = texel(grid, r, c);
                    t[3] == 0 && t[2] >> 29 == 0
                })
            })
        };
        step(&mut term, &mut snap, &mut grid, b"\r\nde");
        assert!(no_ages(&grid), "never on");
        grid.set_age(clock(1_000));
        grid.repack(&snap, &view(&snap, &params()), &sorted_runs(&snap));
        grid.set_age(clock(1_016));
        step(&mut term, &mut snap, &mut grid, b"f");
        assert_eq!(
            age_at(&grid, 1, 2),
            (1_016, CellCause::Written as u32),
            "born while on"
        );
        grid.set_age(None);
        grid.repack(&snap, &view(&snap, &params()), &sorted_runs(&snap));
        assert!(no_ages(&grid), "switched off");
        assert!(grid.take_births().is_empty(), "nothing to report while off");
        assert_eq!(grid.typed_cells().count, 0);
    }

    /// Feeds `bytes`, then repacks `plain` (ages off) and `aged` (on, at `ms`) from the same
    /// snapshot; the rows each rewrote.
    fn both(
        term: &mut Terminal,
        snap: &mut Snapshot,
        plain: &mut CellGrid,
        aged: &mut CellGrid,
        ms: i64,
        bytes: &[u8],
    ) -> (Vec<usize>, Vec<usize>) {
        refresh(term, snap, bytes);
        let v = view(snap, &params());
        plain.repack(snap, &v, &sorted_runs(snap));
        aged.set_age(clock(ms));
        aged.repack(snap, &v, &sorted_runs(snap));
        (dirty(plain), dirty(aged))
    }

    #[test]
    fn ages_upload_the_same_rows_as_ages_off_outside_reveal_and_sweep() {
        let mut term = history_terminal(4, 12, 100);
        let mut snap = Snapshot::new();
        let (mut plain, mut aged) = (CellGrid::default(), CellGrid::default());
        let (t, s, p, a) = (&mut term, &mut snap, &mut plain, &mut aged);
        let all: Vec<usize> = (0..4).collect();
        assert_eq!(
            both(t, s, p, a, 1_000, b"ab\r\ncd"),
            (all.clone(), all.clone())
        );
        for (ms, bytes) in [
            (1_016, &b"x"[..]),
            (1_032, &b"\x1b[4;1Hline\r\nnext"[..]),
            (1_048, &b"\x1b[2;3r\x1b[S\x1b[r"[..]),
            (1_064, &b"\x1b[2;5H"[..]),
        ] {
            let (plain_rows, aged_rows) = both(t, s, p, a, ms, bytes);
            assert_eq!(aged_rows, plain_rows, "{bytes:?}");
        }
        s.set_selection(Some(((0, 0), (0, 3))));
        let (plain_rows, aged_rows) = both(t, s, p, a, 1_080, b"");
        assert_eq!(aged_rows, plain_rows, "selection");
        s.set_selection(None);
        let (plain_rows, aged_rows) = both(t, s, p, a, 1_096, b"");
        assert_eq!(aged_rows, plain_rows, "selection cleared");
        assert_eq!(
            both(t, s, p, a, 1_112, b"\x1b[?1049h"),
            (all.clone(), all.clone()),
            "a screen switch rewrites every row"
        );
        assert_eq!(
            both(t, s, p, a, 1_128, b"\x1b[?1049l"),
            (all.clone(), all.clone())
        );
        let born: Vec<usize> = (0..4)
            .filter(|&r| (0..12).any(|c| texel(a, r, c)[3] != 0))
            .collect();
        assert!(!born.is_empty(), "switching back stamped swap births");
        // The first frame set the sweep clock at 1 000 ms: this gap is past 2^30 ms.
        let late = 1_128 + (1 << 30) + 1;
        let (plain_rows, aged_rows) = both(t, s, p, a, late, b"");
        assert!(plain_rows.is_empty(), "nothing changed");
        assert_eq!(aged_rows, born, "the sweep repacks the rows it cleared");
        assert!(
            (0..4).all(|r| (0..12).all(|c| texel(a, r, c)[3] == 0)),
            "every birth was older than 2^30 ms"
        );
        assert_eq!(
            both(t, s, p, a, late + 16, b""),
            (vec![], vec![]),
            "after the sweep"
        );
        t.resize(5, 12).expect("resize");
        let all5: Vec<usize> = (0..5).collect();
        assert_eq!(
            both(t, s, p, a, late + 32, b""),
            (all5.clone(), all5),
            "a resize"
        );
    }

    /// Ground truth through the real terminal: byte streams over a shadow model that knows
    /// each cell's source write. Domain (where property (a) is total): fresh characters only;
    /// at most one move per frame (output scroll, DECSTBM region scroll or viewport move); a
    /// region scroll alone in its frame, only when its moved band holds a voting chunk and
    /// never over the whole screen; writes over a row that held text stay under 8 cells per
    /// frame; after a move, writes only into blank rows; no output while scrolled up; `ESC c`
    /// on the primary screen only, and no viewport move after one.
    mod truth {
        use std::collections::{HashMap, HashSet};

        use proptest::prelude::*;

        use super::*;
        use crate::shader::inputs::cell_clock_ms;

        #[derive(Debug, Clone)]
        enum Op {
            /// Fresh characters from (row, col), `len` cells, clipped to the row.
            Print {
                row: usize,
                col: usize,
                len: usize,
            },
            /// `n` line feeds on the bottom row: the screen scrolls into history.
            Scroll {
                n: usize,
            },
            /// A DECSTBM region scrolled `n` rows up (`up`) or down, margins reset after.
            Region {
                top: usize,
                span: usize,
                n: usize,
                up: bool,
            },
            AltEnter,
            AltExit,
            /// `ESC c`: output, not a swap.
            Reset,
            /// The viewport moves `n` rows into history.
            ViewUp {
                n: usize,
            },
            /// The viewport returns to the bottom.
            ViewBottom,
        }

        fn op() -> impl Strategy<Value = Op> {
            prop_oneof![
                5 => (0..64usize, 0..64usize, 1..32usize)
                    .prop_map(|(row, col, len)| Op::Print { row, col, len }),
                2 => (1..3usize).prop_map(|n| Op::Scroll { n }),
                2 => (0..64usize, 0..64usize, 1..3usize, any::<bool>())
                    .prop_map(|(top, span, n, up)| Op::Region { top, span, n, up }),
                1 => Just(Op::AltEnter),
                1 => Just(Op::AltExit),
                1 => Just(Op::Reset),
                1 => (1..4usize).prop_map(|n| Op::ViewUp { n }),
                1 => Just(Op::ViewBottom),
            ]
        }

        /// One-cell letters, never combining: each is written once per case.
        fn pool() -> Vec<char> {
            ('\u{C0}'..='\u{24F}')
                .chain('\u{391}'..='\u{3C9}')
                .chain('\u{410}'..='\u{44F}')
                .filter(|c| c.is_alphabetic())
                .collect()
        }

        /// Source id of every cell (0: blank) on both screens and in history, and the view.
        struct Shadow {
            rows: usize,
            cols: usize,
            primary: Vec<Vec<u32>>,
            alt: Vec<Vec<u32>>,
            history: Vec<Vec<u32>>,
            in_alt: bool,
            /// Rows the view sits above the bottom.
            offset: usize,
            reset_seen: bool,
            /// Characters of the pool used so far; the last id written.
            next: usize,
        }

        impl Shadow {
            fn new(rows: usize, cols: usize) -> Self {
                Self {
                    rows,
                    cols,
                    primary: vec![vec![0; cols]; rows],
                    alt: vec![vec![0; cols]; rows],
                    history: Vec::new(),
                    in_alt: false,
                    offset: 0,
                    reset_seen: false,
                    next: 0,
                }
            }

            fn screen(&mut self) -> &mut Vec<Vec<u32>> {
                if self.in_alt {
                    &mut self.alt
                } else {
                    &mut self.primary
                }
            }

            /// The viewport's rows, top first.
            fn visible(&self) -> Vec<Vec<u32>> {
                if self.in_alt {
                    return self.alt.clone();
                }
                let h = self.history.len();
                self.history[h - self.offset..]
                    .iter()
                    .chain(&self.primary[..self.rows - self.offset])
                    .cloned()
                    .collect()
            }
        }

        /// What a frame's ops did so far.
        #[derive(Default)]
        struct FrameState {
            ops: usize,
            /// Text moved (scroll, region scroll, `ESC c`): later writes go to blank rows.
            moved: bool,
            /// A region scroll or a viewport move: the frame takes no more ops.
            closed: bool,
            view_moved: bool,
            /// Cells written per (screen, row) this frame.
            written: HashMap<(bool, usize), usize>,
        }

        /// Whether `row` holds a voting chunk: 8 aligned cells inside the last full chunk, at
        /// least 3 of them non-blank.
        fn voting_chunk(row: &[u32]) -> bool {
            row.as_chunks::<8>()
                .0
                .iter()
                .any(|chunk| chunk.iter().filter(|&&id| id != 0).count() >= 3)
        }

        /// Applies `op` to `term` and `sh` when it is inside the domain at this point of the
        /// frame; skipped (nothing fed) otherwise. `start` is the view when the frame began.
        fn apply(
            op: &Op,
            sh: &mut Shadow,
            term: &mut Terminal,
            pool: &[char],
            (start, start_alt): (&[Vec<u32>], bool),
            st: &mut FrameState,
        ) {
            let (rows, cols) = (sh.rows, sh.cols);
            if st.closed {
                return;
            }
            let first = st.ops == 0;
            match *op {
                Op::Print { row, col, len } => {
                    if sh.offset > 0 {
                        return;
                    }
                    let (row, col) = (row % rows, col % cols);
                    let len = len.min(cols - col);
                    let blank = sh.screen()[row].iter().all(|&id| id == 0);
                    if st.moved && !blank {
                        return;
                    }
                    let had_text =
                        !st.moved && sh.in_alt == start_alt && start[row].iter().any(|&id| id != 0);
                    let used = st.written.entry((sh.in_alt, row)).or_insert(0);
                    if (had_text && *used + len > 7) || sh.next + len > pool.len() {
                        return;
                    }
                    *used += len;
                    let mut bytes = format!("\x1b[{};{}H", row + 1, col + 1);
                    for k in 0..len {
                        bytes.push(pool[sh.next]);
                        sh.next += 1;
                        let id = u32::try_from(sh.next).expect("few ids");
                        sh.screen()[row][col + k] = id;
                    }
                    term.feed(bytes.as_bytes());
                }
                Op::Scroll { n } => {
                    if sh.offset > 0 || sh.in_alt || st.moved {
                        return;
                    }
                    let mut bytes = format!("\x1b[{rows};1H");
                    for _ in 0..n {
                        bytes.push('\n');
                        let top = sh.primary.remove(0);
                        sh.history.push(top);
                        sh.primary.push(vec![0; cols]);
                    }
                    term.feed(bytes.as_bytes());
                    st.moved = true;
                }
                Op::Region { top, span, n, up } => {
                    if !first || sh.offset > 0 || rows < 3 {
                        return;
                    }
                    let size = 2 + span % (rows - 2);
                    let top = top % (rows - size + 1);
                    let bottom = top + size - 1;
                    let n = n.min(size - 1);
                    let band = if up {
                        top + n..=bottom
                    } else {
                        top..=bottom - n
                    };
                    if !band.into_iter().any(|r| voting_chunk(&sh.screen()[r])) {
                        return;
                    }
                    // Like a line feed, an SU whose region starts at the top row sends the
                    // rows it scrolls out to the primary screen's history (ghostty's
                    // `scrollUp`); the alternate screen keeps none.
                    let keeps = up && top == 0 && !sh.in_alt;
                    let (screen, history) = match sh.in_alt {
                        true => (&mut sh.alt, &mut sh.history),
                        false => (&mut sh.primary, &mut sh.history),
                    };
                    let region = &mut screen[top..=bottom];
                    for _ in 0..n {
                        if up {
                            let out = std::mem::replace(&mut region[0], vec![0; cols]);
                            if keeps {
                                history.push(out);
                            }
                            region.rotate_left(1);
                        } else {
                            region.rotate_right(1);
                            region[0] = vec![0; cols];
                        }
                    }
                    let verb = if up { 'S' } else { 'T' };
                    let bytes = format!("\x1b[{};{}r\x1b[{n}{verb}\x1b[r", top + 1, bottom + 1);
                    term.feed(bytes.as_bytes());
                    st.moved = true;
                    st.closed = true;
                }
                Op::AltEnter => {
                    if sh.in_alt || sh.offset > 0 {
                        return;
                    }
                    sh.in_alt = true;
                    sh.alt = vec![vec![0; cols]; rows];
                    term.feed(b"\x1b[?1049h");
                }
                Op::AltExit => {
                    if !sh.in_alt {
                        return;
                    }
                    sh.in_alt = false;
                    term.feed(b"\x1b[?1049l");
                }
                Op::Reset => {
                    if sh.in_alt || sh.offset > 0 {
                        return;
                    }
                    sh.primary = vec![vec![0; cols]; rows];
                    sh.reset_seen = true;
                    st.moved = true;
                    term.feed(b"\x1bc");
                }
                Op::ViewUp { n } => {
                    if !first || sh.in_alt || sh.reset_seen {
                        return;
                    }
                    let to = (sh.offset + n).min(sh.history.len());
                    if to == sh.offset {
                        return;
                    }
                    let delta = isize::try_from(to - sh.offset).expect("a few rows");
                    term.scroll_viewport_delta(-delta);
                    sh.offset = to;
                    st.view_moved = true;
                    st.closed = true;
                }
                Op::ViewBottom => {
                    if !first || sh.offset == 0 {
                        return;
                    }
                    term.scroll_viewport_bottom();
                    sh.offset = 0;
                    st.view_moved = true;
                    st.closed = true;
                }
            }
            st.ops += 1;
        }

        /// Feeds `frames` (each: its ops, whether a paste is open) to a real terminal and the
        /// shadow, repacks with ages after each, and checks every visible cell's birth and
        /// cause against the shadow's.
        fn check_frames(
            rows: usize,
            cols: usize,
            frames: &[(Vec<Op>, bool)],
        ) -> Result<(), TestCaseError> {
            use CellCause::{Pasted, Scrolled, Swap, Written};
            let pool = pool();
            let mut term = history_terminal(rows, cols, 10_000);
            let mut snap = Snapshot::new();
            let mut grid = CellGrid::default();
            let mut sh = Shadow::new(rows, cols);
            let mut expected: HashMap<u32, (u32, u32)> = HashMap::new();
            let (mut moves, mut was_alt) = (0u64, false);
            for (index, (ops, pasted)) in frames.iter().enumerate() {
                let start = sh.visible();
                let start_alt = sh.in_alt;
                let mut st = FrameState::default();
                for op in ops {
                    apply(op, &mut sh, &mut term, &pool, (&start, start_alt), &mut st);
                }
                moves += u64::from(st.view_moved);
                let now_us = 1_000_000 * (i64::try_from(index).expect("few frames") + 1);
                let now = cell_clock_ms(now_us);
                refresh(&mut term, &mut snap, b"");
                let inputs = AgeInputs {
                    typed_key_us: None,
                    paste_open: *pasted,
                    viewport_moves: moves,
                    scroll_delta: None,
                    relayout: false,
                };
                grid.set_age(Some(age_clock(now_us, &inputs)));
                grid.repack(&snap, &view(&snap, &params()), &sorted_runs(&snap));
                let swap = index > 0 && sh.in_alt != was_alt;
                was_alt = sh.in_alt;
                let before: HashSet<u32> = start.iter().flatten().copied().collect();
                let mut next = HashMap::new();
                for (r, row) in sh.visible().iter().enumerate() {
                    for (c, &id) in row.iter().enumerate() {
                        let want = if id == 0 || index == 0 {
                            (0, 0)
                        } else if swap {
                            (now, Swap as u32)
                        } else if before.contains(&id) {
                            expected[&id]
                        } else if st.view_moved {
                            (now, Scrolled as u32)
                        } else if *pasted {
                            (now, Pasted as u32)
                        } else {
                            (now, Written as u32)
                        };
                        prop_assert_eq!(
                            age_at(&grid, r, c),
                            want,
                            "frame {} cell ({}, {}) after {:?}",
                            index,
                            r,
                            c,
                            ops
                        );
                        if id != 0 {
                            next.insert(id, want);
                        }
                    }
                }
                expected = next;
            }
            Ok(())
        }

        #[test]
        fn a_region_scroll_from_the_top_row_feeds_the_history_the_view_shows() {
            let frames = [
                (
                    vec![
                        Op::Print {
                            row: 3,
                            col: 0,
                            len: 3,
                        },
                        Op::Print {
                            row: 0,
                            col: 0,
                            len: 1,
                        },
                    ],
                    false,
                ),
                (vec![Op::Scroll { n: 1 }], false),
                (
                    vec![Op::Region {
                        top: 0,
                        span: 1,
                        n: 1,
                        up: true,
                    }],
                    false,
                ),
                (vec![Op::ViewUp { n: 1 }], false),
                (vec![Op::ViewUp { n: 1 }], false),
            ];
            check_frames(5, 8, &frames).expect("ages match the terminal");
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(64))]

            #[test]
            fn cell_ages_match_the_ground_truth_through_the_real_terminal(
                rows in 3..=8usize,
                cols in 8..=24usize,
                frames in prop::collection::vec(
                    (prop::collection::vec(op(), 1..=3), any::<bool>()),
                    1..=8,
                ),
            ) {
                check_frames(rows, cols, &frames)?;
            }
        }
    }

    /// Repack time with and without ages over the same snapshots, five scenes at 200×50:
    /// p50/p95 µs, the last frame's `AgeWork`, the most rows any frame searched, and whether
    /// every frame's `AgeWork` stayed within plan A's bounds. A measurement, never gated here
    /// (plan C gates it once).
    #[test]
    #[ignore = "measurement: --release --ignored --nocapture --test-threads=1"]
    fn age_repack_cost() {
        type Scene = (&'static str, fn(usize) -> Vec<u8>);
        let scenes: [Scene; 5] = [
            ("flood, 3 lines/frame", |f| {
                format!("{f:0150}\r\n{f:0140}\r\n{f:0130}\r\n").into_bytes()
            }),
            ("one dirty row/frame", |f| {
                format!("\x1b[{};1H{:0200}", f % 50 + 1, f).into_bytes()
            }),
            ("one typed char/frame", |f| {
                if f % 150 == 149 {
                    b"\r\n".to_vec()
                } else {
                    vec![b'a' + (f % 26) as u8]
                }
            }),
            ("identical repaint/frame", |_| {
                let mut v = Vec::new();
                for r in 0..50 {
                    v.extend(format!("\x1b[{};1H{:0200}", r + 1, r).bytes());
                }
                v
            }),
            ("vim-like region scroll/frame", |f| {
                format!("\x1b[1;49r\x1b[49;1H\n{f:0120}\x1b[r").into_bytes()
            }),
        ];
        let p = params();
        for (name, bytes) in scenes {
            let mut term = history_terminal(50, 200, 1000);
            let mut snap = Snapshot::new();
            let (mut plain, mut aged) = (CellGrid::default(), CellGrid::default());
            let mut times = [Vec::new(), Vec::new()];
            let (mut bounded, mut most_searched) = (true, 0usize);
            for f in 0..3000usize {
                refresh(&mut term, &mut snap, &bytes(f));
                let v = view(&snap, &p);
                let now_us = 1_000_000 + 16_667 * i64::try_from(f).expect("few frames");
                let inputs = AgeInputs {
                    typed_key_us: Some(now_us),
                    ..AgeInputs::default()
                };
                let order = if f % 2 == 0 { [0, 1] } else { [1, 0] };
                for which in order {
                    let start = std::time::Instant::now();
                    if which == 0 {
                        plain.repack(&snap, &v, &sorted_runs(&snap));
                    } else {
                        aged.set_age(Some(age_clock(now_us, &inputs)));
                        aged.repack(&snap, &v, &sorted_runs(&snap));
                    }
                    if f >= 100 {
                        times[which].push(start.elapsed().as_nanos());
                    }
                }
                if let Some(work) = aged.work {
                    bounded &= work.within_bounds(200 * 50);
                    most_searched = most_searched.max(work.searched_rows);
                }
            }
            let stat = |t: &mut Vec<u128>| {
                t.sort_unstable();
                let n = t.len();
                (t[n / 2] as f64 / 1e3, t[n * 95 / 100] as f64 / 1e3)
            };
            let (off, on) = (stat(&mut times[0]), stat(&mut times[1]));
            println!(
                "repack {name}: ages off p50 {:.1} us p95 {:.1} us | ages on p50 {:.1} us p95 {:.1} us \
                 ({:+.0} % p50) | work within bounds every frame: {bounded} | most searched rows \
                 per frame: {most_searched} | last work {:?}",
                off.0,
                off.1,
                on.0,
                on.1,
                (on.0 / off.0 - 1.0) * 100.0,
                aged.work
            );
        }
    }

    #[test]
    fn grid_pack_highlight_takes_the_highlight_colours_without_a_scheme_mark() {
        let mut snap = Snapshot::new();
        refresh(&mut terminal(1, 2), &mut snap, b"x");
        let v = view(&snap, &params());
        let cell = snap.screen().cell(0, 0);
        let c = SearchColors::default();
        assert_eq!(
            pack_cell(cell, &v, false, false, Mark::Match).0,
            [u32::from('x'), word(c.match_fg), word(c.match_bg), 0]
        );
        assert_eq!(
            pack_cell(cell, &v, true, false, Mark::Selected).0,
            [
                u32::from('x'),
                word(c.selected_fg),
                word(c.selected_bg) | FLAG_SELECTED << 24,
                0
            ]
        );
        assert_eq!(
            pack_cell(cell, &v, false, false, Mark::None).0[2] >> 24,
            FLAG_SCHEME_BACKGROUND,
            "no highlight"
        );
    }

    #[test]
    fn grid_pack_reads_the_highlights_from_the_snapshot() {
        let mut term = terminal(2, 6);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"foo\r\nfoo");
        highlight(&mut snap, &[((1, 0), (1, 2))], None);
        let mut grid = CellGrid::default();
        grid.repack(&snap, &view(&snap, &params()), &sorted_runs(&snap));
        let c = SearchColors::default();
        assert_eq!(texel(&grid, 1, 2)[2] & 0xFF_FFFF, word(c.match_bg));
        assert_eq!(
            texel(&grid, 0, 2)[2] & 0xFF_FFFF,
            word(TINT),
            "row 0 is plain"
        );
        assert_eq!(
            texel(&grid, 1, 3)[2] & 0xFF_FFFF,
            word(TINT),
            "past the match"
        );
    }

    #[test]
    fn grid_dirty_highlights_mark_rows_entering_and_leaving() {
        let (_term, mut snap, mut grid) = synced(b"ab");
        let v = view(&snap, &params());
        highlight(&mut snap, &[((1, 0), (1, 2))], None);
        grid.repack(&snap, &v, &sorted_runs(&snap));
        assert_eq!(dirty(&grid), [1]);
        highlight(&mut snap, &[((1, 0), (1, 2))], None);
        grid.repack(&snap, &v, &sorted_runs(&snap));
        assert!(dirty(&grid).is_empty(), "same highlights");
        highlight(&mut snap, &[((2, 0), (2, 2))], Some(((2, 0), (2, 2))));
        grid.repack(&snap, &v, &sorted_runs(&snap));
        assert_eq!(dirty(&grid), [1, 2]);
        highlight(&mut snap, &[], None);
        grid.repack(&snap, &v, &sorted_runs(&snap));
        assert_eq!(dirty(&grid), [2]);
    }
}
