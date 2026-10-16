//! The cell grid shaders read: one `RGBA32UI` texel per viewport cell, row 0 = top row at
//! texel y 0, packed from the snapshot (after the terminal lock is released) and sent row by
//! row as rows change. Owner thread; every method taking a `&Gl` needs that context current.

use tililix_vt::snapshot::{SelectionSpan, Snapshot};
use tililix_vt::{Cell, CellFlags, Underline};

use super::colors::FramePalette;
use super::overlay::selected_cols;
use crate::gl::targets::check_size;
use crate::gl::Gl;
#[cfg(feature = "test-egl")]
use crate::types::FrameParams;
use crate::types::GlError;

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
/// colour the pond test compares with, DECSCNM), redaction and focus effects. A change of any
/// of them resends every row.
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

/// One cell's texel: `[code point, text rgb | style << 24, background rgb | flags << 24, 0]`.
/// Colours are taken before dimming and focus effects; the background is the one shown under
/// a running Tililix shader (a scheme-coloured cell reads as the tinted default role).
/// Concealed and redacted cells keep their colours but lose their character and their `more`
/// mark; concealed cells also lose underline and strikethrough, which they never draw.
fn pack_cell(cell: &Cell, view: &GridView, selected: bool, cursor: bool) -> [u32; 4] {
    let palette = &view.palette;
    let hidden = cell.attrs.invisible || palette.redacted();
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
            a.underline != Underline::None && !a.invisible,
            STYLE_UNDERLINE,
        )
        | bit(a.strikethrough && !a.invisible, STYLE_STRIKETHROUGH);
    let flags = bit(selected, FLAG_SELECTED)
        | bit(cursor, FLAG_CURSOR)
        | bit(spacer, FLAG_WIDE_SECOND_HALF)
        | bit(more, FLAG_MORE)
        | bit(palette.is_scheme_background(cell), FLAG_SCHEME_BACKGROUND);
    [
        code,
        word(palette.text_color(cell)) | style << 24,
        word(palette.plain_bg(cell, true)) | flags << 24,
        0,
    ]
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
}

impl CellGrid {
    /// Repacks into `texels` the rows changed since the last repack and marks them in `dirty`:
    /// rows the snapshot rewrote, rows whose selected columns changed, the old and new cursor
    /// rows; every row after `forget`, on a size or view change, or for a snapshot older than
    /// the last one. The cursor mark follows the snapshot's cursor cell whatever its
    /// visibility or blink phase. Returns whether the size changed.
    fn repack(&mut self, snapshot: &Snapshot, view: &GridView) -> bool {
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
        }
        if resized {
            self.texels = vec![0; rows * cols * GRID_TEXEL_BYTES];
            self.size = (cols, rows);
        }
        for row in 0..rows {
            if self.dirty.get(row) == Some(&true) {
                self.pack_row(snapshot, view, &now, row);
            }
        }
        self.synced = Some(now);
        resized
    }

    /// Repacks changed rows and uploads them; returns bytes uploaded. Pre: context current.
    /// The first sync, and the first after `forget` or a size change, sends every row; after a
    /// failed upload the next sync sends every row again.
    pub(crate) fn sync(
        &mut self,
        gl: &Gl,
        snapshot: &Snapshot,
        view: &GridView,
    ) -> Result<u64, GlError> {
        if self.texture.is_none() {
            self.synced = None;
        }
        let resized = self.repack(snapshot, view);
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

    /// The context is gone: drops the texture name without a GL call; the next sync sends
    /// every row.
    pub(crate) fn forget(&mut self) {
        self.texture = None;
        self.synced = None;
    }

    /// Frees the texture; the context must be current.
    pub(crate) fn delete(self, gl: &Gl) {
        if let Some(texture) = self.texture {
            gl.raw().texture_delete(texture);
        }
    }

    /// Packs viewport row `row` of `snapshot` into `texels`.
    fn pack_row(&mut self, snapshot: &Snapshot, view: &GridView, now: &Synced, row: usize) {
        let (cols, rows) = self.size;
        let picked = now
            .selection
            .and_then(|s| selected_cols(s, rows, cols, row));
        for (col, cell) in snapshot.screen().row(row).iter().enumerate().take(cols) {
            let selected = picked.is_some_and(|(first, last)| (first..=last).contains(&col));
            let texel = pack_cell(cell, view, selected, now.cursor == Some((row, col)));
            let at = (row * cols + col) * GRID_TEXEL_BYTES;
            if let Some(out) = self.texels.get_mut(at..at + GRID_TEXEL_BYTES) {
                for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(texel) {
                    *bytes = word.to_ne_bytes();
                }
            }
        }
    }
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
        self.grid.sync(gl, snapshot, &GridView::new(&palette))
    }

    /// The texture's texels, row 0 first, as `[code point, text word, background word, 0]`.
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
    use crate::types::{FrameParams, UnfocusedEffects};
    use tililix_vt::Terminal;

    /// Default foreground and scheme background of every test terminal.
    const FG: [u8; 3] = [200, 201, 202];
    const SCHEME: [u8; 3] = [10, 11, 12];
    /// `params().background`: the tinted default background role.
    const TINT: [u8; 3] = [30, 31, 46];

    fn terminal(rows: usize, cols: usize) -> Terminal {
        let mut term = Terminal::new(rows, cols, 0).expect("terminal");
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
            .map(|c| pack_cell(c, &view, false, false))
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
            pack_cell(cell, &v, true, false)[2] >> 24,
            1 | 16,
            "selected"
        );
        assert_eq!(pack_cell(cell, &v, false, true)[2] >> 24, 2 | 16, "cursor");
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
        assert!(!snap.kitty().placements.is_empty(), "image over 'b'");
        let v = view(&snap, &params());
        let b = pack_cell(snap.screen().cell(0, 1), &v, false, false);
        assert_eq!(b[0], u32::from('b'));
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
        assert_eq!(pack_cell(&row[0], &v, true, false)[2], word(TINT) | both);
        assert_eq!(
            pack_cell(&row[1], &v, true, false)[2],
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
        grid.repack(&snap, &view(&snap, &params()));
        (term, snap, grid)
    }

    /// Feeds `bytes`, refreshes and repacks with `params()`; whether the size changed.
    fn step(term: &mut Terminal, snap: &mut Snapshot, grid: &mut CellGrid, bytes: &[u8]) -> bool {
        refresh(term, snap, bytes);
        grid.repack(snap, &view(snap, &params()))
    }

    #[test]
    fn grid_pack_marks_selection_and_cursor_from_the_snapshot() {
        let (_term, mut snap, mut grid) = synced(b"ab");
        snap.set_selection(Some(((0, 0), (0, 0))));
        grid.repack(&snap, &view(&snap, &params()));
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
        grid.repack(&snap, &v);
        assert_eq!(dirty(&grid), [1]);
        snap.set_selection(Some(((2, 0), (2, 2))));
        grid.repack(&snap, &v);
        assert_eq!(dirty(&grid), [1, 2]);
        snap.set_selection(None);
        grid.repack(&snap, &v);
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
        assert!(!grid.repack(&snap, &view(&snap, &p)));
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
}
