//! The frame a renderer draws and hit-testing reads.
//!
//! A [`Snapshot`] owns everything it holds (cells, cursor, colours, modes,
//! Kitty placements, image pixels behind `Arc`), so it is `Send` and needs
//! no lock once filled. It is refreshed in two phases:
//! `Terminal::begin_snapshot` with the terminal locked, then
//! `RenderGuard::finish_snapshot` with only the render mutex held. Lock
//! order is always terminal, then render.

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use unicode_width::UnicodeWidthChar;

use crate::cell::{CellAttributes, CellFlags, Color, Underline};
use crate::ffi;
use crate::kitty_graphics::{read_entries, KittyGraphics, StorageStamp};
use crate::kitty_list::{draw_order, kitty_changed, ImageEntry, KittyKey};
use crate::screen::Screen;
use crate::terminal::Terminal;
use crate::VtError;

/// An sRGB colour, 8 bits per channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl From<ffi::GhosttyColorRgb> for Rgb {
    fn from(c: ffi::GhosttyColorRgb) -> Self {
        Self {
            r: c.r,
            g: c.g,
            b: c.b,
        }
    }
}

/// Scrollback position of the copied rows at begin time
/// (`GHOSTTY_TERMINAL_DATA_SCROLLBAR`); `offset` is the scrollback-absolute
/// index of the first viewport row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Viewport {
    pub total: u64,
    pub offset: u64,
    pub len: u64,
}

/// DECSCUSR cursor shape; an unknown style from a newer library reads as `Block`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Bar,
    Block,
    Underline,
    BlockHollow,
}

/// The terminal's cursor in viewport cells. `visible` and `blinking` come
/// from terminal modes, not from the widget's blink phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorSnapshot {
    pub row: usize,
    pub col: usize,
    pub shape: CursorShape,
    pub visible: bool,
    pub blinking: bool,
}

impl CursorShape {
    /// Maps `GHOSTTY_CURSOR_STYLE_*`; an unknown style reads as `Block`.
    fn from_ffi(style: i32) -> Self {
        match style {
            ffi::GHOSTTY_CURSOR_STYLE_BAR => Self::Bar,
            ffi::GHOSTTY_CURSOR_STYLE_UNDERLINE => Self::Underline,
            ffi::GHOSTTY_CURSOR_STYLE_BLOCK_HOLLOW => Self::BlockHollow,
            _ => Self::Block,
        }
    }
}

/// `None` when the render state has no viewport position for the cursor.
fn cursor_snapshot(raw: ffi::RenderCursor) -> Option<CursorSnapshot> {
    let (row, col) = raw.viewport?;
    Some(CursorSnapshot {
        row: usize::from(row),
        col: usize::from(col),
        shape: CursorShape::from_ffi(raw.style),
        visible: raw.visible,
        blinking: raw.blinking,
    })
}

/// libghostty's effective colours: the defaults the embedder set, or what a
/// program set over them (OSC 10/11/12, OSC 4). `foreground` and `background`
/// are never swapped for DECSCNM (see [`SnapshotModes::reverse_video`]);
/// `cursor` is `None` when neither the embedder nor a program chose one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotColors {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Option<Rgb>,
    pub palette: [Rgb; 256],
}

/// Viewport `(row, col)` ends of the visible selection, in reading order, both inclusive.
pub type SelectionSpan = ((usize, usize), (usize, usize));

/// Which screen a terminal shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ScreenKey {
    #[default]
    Primary,
    Alternate,
}

/// `((row, col), (row, col))`, inclusive, in reading order; rows are SCREEN
/// rows (the `Viewport::offset` space).
pub type AbsSpan = SelectionSpan;

/// What a copy's row numbers mean in one snapshot: `abs = base + screen row`,
/// for the copy of epoch `epoch`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct RowOrigin {
    pub base: u64,
    pub epoch: u32,
}

/// What highlights were built for. They hold for a snapshot of the same
/// screen and origin with at least `total` rows (rows only appended since).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SpanBasis {
    /// `Viewport::total` of the snapshot they were built from.
    pub total: u64,
    pub origin: Option<RowOrigin>,
    pub screen: ScreenKey,
}

/// Search highlights in SCREEN-row spans, as the draw receives them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct SearchHighlights {
    /// Matches touching the viewport; may extend past it.
    pub matches: Vec<AbsSpan>,
    pub selected: Option<AbsSpan>,
    pub basis: SpanBasis,
}

/// One highlighted run of cells on a viewport row, columns `first..=last`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SearchRun {
    pub row: usize,
    pub first: usize,
    pub last: usize,
    /// A run of the current match, drawn over plain matches.
    pub selected: bool,
}

/// Terminal state read with the terminal locked, at the last begin: the modes the renderer
/// and pointer handling read, and the cursor's pending wrap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SnapshotModes {
    pub reverse_video: bool,
    pub mouse_tracking: bool,
    /// The alternate screen is showing: a change between two frames is a screen switch.
    pub alt_screen: bool,
    /// The cursor has a pending wrap: the last print filled the last column, and the cursor
    /// stays on that cell until the next print soft-wraps.
    pub cursor_pending_wrap: bool,
}

/// Decoded RGBA8 pixels, converted once when an image first appears or changes.
///
/// `fingerprint` is libghostty-vt's per-image generation stamp: a new value
/// means new pixels even at the same size, so renderer caches key on the image id and
/// `fingerprint`.
#[derive(Debug)]
pub struct ImagePixels {
    pub id: u32,
    pub fingerprint: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Box<[u8]>,
}

/// What the renderer draws of Kitty graphics: placements in draw order and the pixels of the
/// images they show. A clone copies the entries and bumps refcounts; it never copies pixels.
#[derive(Debug, Default, Clone)]
pub struct KittyFrame {
    /// Layer, then z, then image id; at most `MAX_DRAWN_ENTRIES`; each has pixels in `images`.
    pub entries: Vec<ImageEntry>,
    pub images: HashMap<u32, Arc<ImagePixels>>,
    /// Placements read from libghostty for this frame, at most `MAX_READ_ENTRIES`; larger than
    /// `entries.len()` when ordering dropped some.
    pub placements_read: usize,
}

/// Colours of a snapshot that has never been refreshed.
const INITIAL_COLORS: SnapshotColors = SnapshotColors {
    foreground: Rgb {
        r: 255,
        g: 255,
        b: 255,
    },
    background: Rgb { r: 0, g: 0, b: 0 },
    cursor: None,
    palette: [Rgb { r: 0, g: 0, b: 0 }; 256],
};

/// Everything the renderer and hit-testing read. Owned data only: Send, no
/// FFI handles, no GTK/Pango/Cairo types.
#[derive(Debug)]
pub struct Snapshot {
    screen: Screen,
    viewport: Viewport,
    cursor: Option<CursorSnapshot>,
    colors: SnapshotColors,
    modes: SnapshotModes,
    kitty: KittyFrame,
    /// Render-state id and key of the last Kitty read.
    kitty_key: Option<(u64, KittyKey)>,
    /// Storage generation of the last begin; not a change key.
    kitty_stamp: Option<StorageStamp>,
    generation: u64,
    /// Per viewport row, the `generation` value that last rewrote it.
    row_generations: Vec<u64>,
    /// Per viewport row, libghostty's row id as of the last refresh; `[0, 0]` = blanked or unread.
    row_ids: Vec<[u64; 2]>,
    /// The visible selection, read from the render state by each copy.
    selection: Option<SelectionSpan>,
    /// The row numbering at begin time (from the terminal's tracked row).
    origin: Option<RowOrigin>,
    /// The active screen at begin time.
    screen_key: ScreenKey,
    /// Set by the widget after each copied refresh; never touched by a copy.
    search: SearchHighlights,
    /// Phase 2 recorded a change (viewport, modes, Kitty) the row copy cannot see.
    begin_changed: bool,
    /// Set by phase 2 for changes libghostty does not track; the next copy is full.
    pub(crate) needs_full_copy: bool,
    /// Identity checked against the render state's last consumer.
    consumer: u64,
    /// Rows the last refresh rewrote (copied or blanked).
    pub(crate) rows_copied: usize,
}

// Renderer boundary: a snapshot may be handed to a render thread.
const _: () = {
    const fn send_and_static<T: Send + 'static>() {}
    send_and_static::<Snapshot>();
};

impl Snapshot {
    /// Empty; the first refresh copies every row.
    pub fn new() -> Self {
        Self {
            screen: Screen::new(0, 0),
            viewport: Viewport::default(),
            cursor: None,
            colors: INITIAL_COLORS,
            modes: SnapshotModes::default(),
            kitty: KittyFrame::default(),
            kitty_key: None,
            kitty_stamp: None,
            generation: 0,
            row_generations: Vec::new(),
            row_ids: Vec::new(),
            selection: None,
            origin: None,
            screen_key: ScreenKey::Primary,
            search: SearchHighlights::default(),
            begin_changed: false,
            needs_full_copy: true,
            consumer: next_consumer_id(),
            rows_copied: 0,
        }
    }

    /// The copied cell grid; empty until the first refresh.
    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    /// Rows of the copied grid; 0 before the first refresh.
    pub fn rows(&self) -> usize {
        self.screen.rows()
    }

    /// Columns of the copied grid; 0 before the first refresh.
    pub fn cols(&self) -> usize {
        self.screen.cols()
    }

    /// The viewport the rows were copied from.
    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// `None` when the cursor is not in the viewport (scrolled into history).
    pub fn cursor(&self) -> Option<CursorSnapshot> {
        self.cursor
    }

    /// Default colours as of the last refresh.
    pub fn colors(&self) -> &SnapshotColors {
        &self.colors
    }

    /// Modes read at the last begin.
    pub fn modes(&self) -> SnapshotModes {
        self.modes
    }

    /// Visible Kitty placements and the pixels they show.
    pub fn kitty(&self) -> &KittyFrame {
        &self.kitty
    }

    /// The Kitty storage generation read in the same terminal-lock hold as the
    /// last copy; `None` while Kitty graphics are off. Deliberately outside the
    /// change detection that bumps [`Self::generation`].
    pub fn kitty_stamp(&self) -> Option<StorageStamp> {
        self.kitty_stamp
    }

    /// Bumped by each copy that changed something, and by `release_memory`; never decreases.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Per viewport row, libghostty's row id as of the last refresh, read for clean rows too: it
    /// stays with the row while it scrolls (output or viewport) and survives in-place writes;
    /// a new row gets a new id. Ids are hints, compared for equality only: they repeat across
    /// screens and a region scroll replaces them, even on rows it leaves clean. `[0, 0]`
    /// (blanked row, failed read) matches nothing.
    pub fn row_ids(&self) -> &[[u64; 2]] {
        &self.row_ids
    }

    /// The `generation()` at which each viewport row was last rewritten, one
    /// per row and never above `generation()`. A consumer that keeps the
    /// generation it last drew finds every row changed since, including rows
    /// of refreshes it never drew (hit-testing, selection).
    pub fn row_generations(&self) -> &[u64] {
        &self.row_generations
    }

    /// Viewport rows rewritten after generation `seen`, ascending. Covers
    /// cell content only: the consumer compares cursor, colours, modes,
    /// Kitty and selection itself.
    pub fn rows_changed_since(&self, seen: u64) -> impl Iterator<Item = usize> + '_ {
        self.row_generations
            .iter()
            .enumerate()
            .filter(move |&(_, &stamp)| stamp > seen)
            .map(|(row, _)| row)
    }

    /// Replaces the visible selection until the next copy reads the terminal's again.
    ///
    /// Public only for renderer and widget tests and goldens.
    #[doc(hidden)]
    pub fn set_selection(&mut self, selection: Option<SelectionSpan>) {
        self.selection = selection;
    }

    /// The selection as the copied rows show it: the first selected row's start to the last
    /// one's end, exact because selections are linear.
    pub fn visible_selection(&self) -> Option<SelectionSpan> {
        self.selection
    }

    /// The row numbering at begin time; `None` without a search anchor.
    pub fn origin(&self) -> Option<RowOrigin> {
        self.origin
    }

    /// The active screen at begin time.
    pub fn screen_key(&self) -> ScreenKey {
        self.screen_key
    }

    /// Sets the search highlights, scrollback-absolute with the basis they were
    /// computed for. Main thread, after a refresh; does not bump the generation.
    pub fn set_search(&mut self, search: SearchHighlights) {
        self.search = search;
    }

    /// The highlights as set, unclipped.
    pub fn search(&self) -> &SearchHighlights {
        &self.search
    }

    /// The highlights as viewport runs: the selected match first, so the run
    /// limit never drops it, then the plain matches. Empty when they were built for another screen or numbering, or
    /// for more rows than this frame holds. Wide spacers join their char,
    /// concealed cells are left out, at most rows × cols runs.
    pub fn visible_search(&self) -> Vec<SearchRun> {
        let mut runs = Vec::new();
        if self.rows() == 0 || self.cols() == 0 || !self.search_basis_holds() {
            return runs;
        }
        let limit = self.rows().saturating_mul(self.cols());
        let plain = self.search.matches.iter().map(|&span| (span, false));
        let current = self.search.selected.map(|span| (span, true));
        for (span, selected) in current.into_iter().chain(plain) {
            if runs.len() >= limit {
                break;
            }
            self.push_search_runs(span, selected, limit, &mut runs);
        }
        runs
    }

    /// Highlights hold for this frame when built for its screen and its
    /// origin with no more rows than it has; another screen, another
    /// numbering or fewer rows do not.
    fn search_basis_holds(&self) -> bool {
        let basis = self.search.basis;
        basis.screen == self.screen_key
            && basis.origin == self.origin
            && self.viewport.total >= basis.total
    }

    /// Appends `span`'s runs on the visible rows: columns clamped, a run ending
    /// on a wide character's head extended over its spacer, concealed cells left
    /// out (a run of only concealed cells disappears), `limit` runs at most.
    fn push_search_runs(
        &self,
        ((sr, sc), (er, ec)): AbsSpan,
        selected: bool,
        limit: usize,
        runs: &mut Vec<SearchRun>,
    ) {
        let (rows, cols) = (self.rows(), self.cols());
        let Ok(top) = usize::try_from(self.viewport.offset) else {
            return;
        };
        let bottom = top.saturating_add(rows - 1);
        if (sr, sc) > (er, ec) || er < top || sr > bottom {
            return;
        }
        for abs in sr.max(top)..=er.min(bottom) {
            let row = abs - top;
            let from = if abs == sr { sc.min(cols - 1) } else { 0 };
            let mut to = if abs == er {
                ec.min(cols - 1)
            } else {
                cols - 1
            };
            if to + 1 < cols
                && self
                    .screen
                    .cell(row, to)
                    .flags
                    .contains(CellFlags::WIDE_CHAR)
                && self
                    .screen
                    .cell(row, to + 1)
                    .flags
                    .contains(CellFlags::WIDE_CHAR_SPACER)
            {
                to += 1;
            }
            let mut start = None;
            for col in from..=to {
                match (self.concealed(row, col), start) {
                    (false, None) => start = Some(col),
                    (true, Some(first)) => {
                        runs.push(SearchRun {
                            row,
                            first,
                            last: col - 1,
                            selected,
                        });
                        start = None;
                    }
                    _ => {}
                }
            }
            if let Some(first) = start {
                runs.push(SearchRun {
                    row,
                    first,
                    last: to,
                    selected,
                });
            }
            if runs.len() >= limit {
                runs.truncate(limit);
                return;
            }
        }
    }

    /// An SGR 8 cell, or the spacer of a concealed wide character.
    fn concealed(&self, row: usize, col: usize) -> bool {
        let cell = self.screen.cell(row, col);
        cell.attrs.invisible
            || (col > 0
                && cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                && self.screen.cell(row, col - 1).attrs.invisible)
    }

    /// For each byte `read_rows` writes for viewport row `row`, the column of
    /// the cell that wrote it, in `out` (cleared first): a spacer (head or
    /// tail) writes no byte, a blank cell one, any other cell its grapheme's
    /// UTF-8 length. False, with `out` empty, when every cell writes exactly
    /// one byte (byte = column) or the row is outside the grid. Columns from
    /// the render state, bytes from the formatter: the
    /// `byte_columns_match_the_formatter` canary keeps them in agreement.
    pub fn row_byte_columns(&self, row: usize, out: &mut Vec<u16>) -> bool {
        out.clear();
        if row >= self.rows() {
            return false;
        }
        let cells = self.screen.row(row);
        let width = |cell: &crate::cell::Cell| -> usize {
            if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                0
            } else if !cell.has_text() {
                1
            } else if cell.flags.contains(CellFlags::HAS_EXTRA) {
                cell.extra
                    .as_ref()
                    .map_or(cell.c.len_utf8(), |e| e.iter().map(|c| c.len_utf8()).sum())
            } else {
                cell.c.len_utf8()
            }
        };
        if cells.iter().all(|cell| width(cell) == 1) {
            return false;
        }
        for (col, cell) in cells.iter().enumerate() {
            let col = u16::try_from(col).unwrap_or(u16::MAX);
            out.extend(std::iter::repeat_n(col, width(cell)));
        }
        true
    }

    /// Phase 2: records the viewport read with the terminal locked.
    pub(crate) fn note_viewport(&mut self, viewport: Viewport) {
        if viewport != self.viewport {
            self.viewport = viewport;
            self.begin_changed = true;
        }
    }

    /// Phase 2: records the modes read with the terminal locked.
    pub(crate) fn note_modes(&mut self, modes: SnapshotModes) {
        if modes != self.modes {
            self.modes = modes;
            self.begin_changed = true;
        }
    }

    /// Phase 2: records the Kitty key read from render state `source`; true when the Kitty
    /// frame must be rebuilt. A key from another render state never matches.
    fn note_kitty_key(&mut self, source: u64, key: KittyKey) -> bool {
        let previous = self
            .kitty_key
            .filter(|(from, _)| *from == source)
            .map(|(_, key)| key);
        self.kitty_key = Some((source, key));
        kitty_changed(previous, key)
    }

    /// Frees the grid and image cache (hidden pane); the next refresh does a full copy.
    pub fn release_memory(&mut self) {
        self.screen = Screen::new(0, 0);
        self.kitty = KittyFrame::default();
        self.kitty_key = None;
        self.kitty_stamp = None;
        self.cursor = None;
        self.generation += 1;
        self.needs_full_copy = true;
        self.row_generations.clear();
        self.row_ids.clear();
    }
}

impl Default for Snapshot {
    fn default() -> Self {
        Self::new()
    }
}

/// A process-unique id per snapshot value, so a render state knows whose
/// rows its dirty flags describe.
fn next_consumer_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A process-unique id per render state, so a Kitty key is only compared within one.
fn next_render_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Clone for Snapshot {
    /// A clone is a separate consumer, so its first refresh is a full copy;
    /// image pixels are shared, not copied.
    fn clone(&self) -> Self {
        Self {
            screen: self.screen.clone(),
            viewport: self.viewport,
            cursor: self.cursor,
            colors: self.colors,
            modes: self.modes,
            kitty: self.kitty.clone(),
            kitty_key: self.kitty_key,
            kitty_stamp: self.kitty_stamp,
            generation: self.generation,
            row_generations: self.row_generations.clone(),
            row_ids: self.row_ids.clone(),
            selection: self.selection,
            origin: self.origin,
            screen_key: self.screen_key,
            search: self.search.clone(),
            begin_changed: self.begin_changed,
            needs_full_copy: true,
            consumer: next_consumer_id(),
            rows_copied: 0,
        }
    }
}

/// The terminal's effective default fg and bg, read at begin time because the
/// copy runs without the terminal. The render state's own pair is swapped
/// under DECSCNM; this one never is. `None` when unset.
#[derive(Clone, Copy, Default)]
struct DefaultColors {
    fg: Option<ffi::GhosttyColorRgb>,
    bg: Option<ffi::GhosttyColorRgb>,
}

/// The render state behind the render mutex, with scratch buffers every copy reuses.
struct RenderInner {
    handles: ffi::RenderStateHandles,
    defaults: DefaultColors,
    codepoints: Vec<u32>,
    grapheme: Vec<char>,
    /// Consumer id of the snapshot the dirty flags were last cleaned for; 0 = none.
    last_consumer: u64,
    /// Process-unique; a Kitty key is only comparable within one render state.
    id: u64,
    /// Entries of the last list read, before ordering; reused across frames. Capped at
    /// `MAX_READ_ENTRIES`, so it never needs shrinking.
    image_scratch: Vec<ImageEntry>,
}

/// Shared by every [`RenderHandle`] clone; the render state is freed when
/// the last clone drops, so a handle may outlive its terminal.
struct RenderShared {
    inner: Mutex<RenderInner>,
}

/// libghostty's render state and its row iterators, behind the render mutex. Clone + Send + Sync.
#[derive(Clone)]
pub struct RenderHandle(Arc<RenderShared>);

/// The locked render state; dropping it releases the render mutex.
pub struct RenderGuard<'a>(MutexGuard<'a, RenderInner>);

impl RenderHandle {
    /// Allocates the render state of one terminal.
    pub(crate) fn new() -> Result<Self, VtError> {
        let handles =
            ffi::RenderStateHandles::new().map_err(|(step, rc)| VtError::InitFailed(step, rc))?;
        Ok(Self(Arc::new(RenderShared {
            inner: Mutex::new(RenderInner {
                handles,
                defaults: DefaultColors::default(),
                codepoints: Vec::with_capacity(16),
                grapheme: Vec::with_capacity(16),
                last_consumer: 0,
                id: next_render_id(),
                image_scratch: Vec::new(),
            }),
        })))
    }

    /// Takes the render mutex. Order is terminal → render: take it inside the
    /// terminal lock or with no lock held, never the reverse. A mutex
    /// poisoned by a panic is taken anyway and its next copy is a full one,
    /// which repairs a half-copied snapshot.
    pub fn lock(&self) -> RenderGuard<'_> {
        RenderGuard(self.0.inner.lock().unwrap_or_else(|poisoned| {
            let mut inner = poisoned.into_inner();
            inner.last_consumer = 0;
            inner
        }))
    }
}

impl Terminal {
    /// The render state this terminal's snapshots copy from. Fetch it once and
    /// keep it; it may outlive the terminal.
    pub fn render_handle(&self) -> RenderHandle {
        self.render.clone()
    }

    /// Phase 2: needs &mut Terminal and the render guard. begin_update +
    /// viewport + the Kitty image list/new pixels + the unswapped default fg/bg
    /// (two FFI reads). `Held` while a render hold is active: nothing is read
    /// from the terminal.
    pub fn begin_snapshot(
        &mut self,
        render: &mut RenderGuard<'_>,
        snap: &mut Snapshot,
    ) -> BeginOutcome {
        // Synchronized output: the render state holds the frame captured at
        // hold begin. Skip begin_update (and the viewport, Kitty and colour
        // reads that go with it); finish_snapshot then copies that frame,
        // whole if this snapshot needs a full copy. A pending `force_full`
        // stays set for the first refresh after the hold.
        if self.callback_state.hold.held() {
            return BeginOutcome::Held;
        }
        if std::mem::take(&mut self.force_full) {
            snap.needs_full_copy = true;
        }
        let color = |data| ffi::terminal_color(self.raw_handle(), data);
        render.0.defaults = DefaultColors {
            fg: color(ffi::GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND),
            bg: color(ffi::GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND),
        };
        render.begin_update(self.raw_handle_mut());
        let (total, offset, len) = self.scrollbar_state();
        snap.note_viewport(Viewport { total, offset, len });
        snap.note_modes(SnapshotModes {
            reverse_video: ffi::terminal_mode(self.raw_handle(), ffi::GHOSTTY_MODE_REVERSE_COLORS)
                .unwrap_or(false),
            mouse_tracking: self.is_mouse_tracking(),
            alt_screen: ffi::terminal_alternate_screen(self.raw_handle()),
            cursor_pending_wrap: ffi::terminal_cursor_pending_wrap(self.raw_handle()),
        });
        self.collect_kitty(render, snap);
        snap.kitty_stamp = self.kitty_stamp();
        snap.screen_key = self.active_screen();
        // One SCREEN conversion, only while the search keeps an anchor.
        snap.origin = self.row_anchor().and_then(|at| {
            at.mark.abs.checked_sub(at.y).map(|base| RowOrigin {
                base,
                epoch: at.mark.epoch,
            })
        });
        BeginOutcome::Updated
    }

    /// Phase 2, same lock hold as `begin_update`: rebuilds the Kitty frame from the render
    /// state's image list when its key moved. Pixels are copied only for images whose
    /// generation is new; the list and the pixels agree because nothing mutates the terminal
    /// in between.
    fn collect_kitty(&mut self, render: &mut RenderGuard<'_>, snap: &mut Snapshot) {
        let inner = &mut *render.0;
        let key = KittyKey {
            active_screen: self.active_screen(),
            placements_generation: inner.handles.image_placements_generation(),
        };
        if !snap.note_kitty_key(inner.id, key) {
            return;
        }
        read_entries(&mut inner.handles, &mut inner.image_scratch);
        snap.kitty.placements_read = inner.image_scratch.len();
        let order = draw_order(&inner.image_scratch);
        let previous = std::mem::take(&mut snap.kitty.images);
        snap.kitty.entries.clear();
        if let Some(graphics) = KittyGraphics::from_terminal(self) {
            for &i in &order {
                let entry = inner.image_scratch[i];
                if let Entry::Vacant(slot) = snap.kitty.images.entry(entry.image_id) {
                    let kept = previous.get(&entry.image_id);
                    match graphics.pixels(entry.image_id, kept) {
                        Some(pixels) => {
                            slot.insert(pixels);
                        }
                        None => continue,
                    }
                }
                snap.kitty.entries.push(entry);
            }
        }
        snap.begin_changed = true;
    }

    /// Convenience for tests (allocates; not for the hot path).
    pub fn snapshot(&mut self) -> Snapshot {
        let render = self.render.clone();
        let mut guard = render.lock();
        let mut snap = Snapshot::new();
        self.begin_snapshot(&mut guard, &mut snap);
        guard.finish_snapshot(&mut snap);
        snap
    }
}

/// Whether phase 2 captured the terminal or found a render hold active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeginOutcome {
    Updated,
    /// Hold active, `begin_update` skipped: the frame captured at hold begin is drawn.
    Held,
}

impl RenderGuard<'_> {
    /// Phase 4, no terminal access: end_update, copy dirty rows (all if
    /// needs_full_copy), render_state_clean. When the render state cannot be
    /// read, `snap` is left as it was and the dirty flags are kept for the next try.
    pub fn finish_snapshot(&mut self, snap: &mut Snapshot) {
        let inner = &mut *self.0;
        let rc = inner.handles.end_update();
        if rc != ffi::GHOSTTY_SUCCESS {
            log::debug!("ghostty_render_state_end_update failed with code {rc}");
        }
        if inner.copy_into(snap) {
            let rc = inner.handles.clean();
            if rc != ffi::GHOSTTY_SUCCESS {
                log::debug!("ghostty_render_state_clean failed with code {rc}");
            }
        }
    }

    /// Hold begin only (feeding thread, terminal locked): one-shot update so
    /// the render state holds the frame the program wants left on screen.
    pub(crate) fn capture_hold_frame(&mut self, terminal: ffi::GhosttyTerminal) {
        let rc = self.0.handles.update(terminal);
        if rc != ffi::GHOSTTY_SUCCESS {
            log::warn!("render hold: capturing the held frame failed with code {rc}; the previous frame stays");
        }
    }

    /// Phase 2, render side; `terminal` is the live handle of the locked terminal.
    pub(crate) fn begin_update(&mut self, terminal: ffi::GhosttyTerminal) {
        let rc = self.0.handles.begin_update(terminal);
        if rc != ffi::GHOSTTY_SUCCESS {
            log::debug!("ghostty_render_state_begin_update failed with code {rc}");
        }
    }
}

impl RenderInner {
    /// Copies the captured frame into `snap`; false when the colours could not be read.
    ///
    /// Cells are resolved with the unswapped default fg/bg read at begin time.
    /// A default fg/bg or palette that moved since `snap`'s last copy forces a
    /// full one: libghostty flags palette changes but not OSC 10/11.
    fn copy_into(&mut self, snap: &mut Snapshot) -> bool {
        let Some(mut colors) = self.handles.colors() else {
            return false;
        };
        if let Some(fg) = self.defaults.fg {
            colors.foreground = fg;
        }
        if let Some(bg) = self.defaults.bg {
            colors.background = bg;
        }
        let new_colors = SnapshotColors {
            foreground: colors.foreground.into(),
            background: colors.background.into(),
            cursor: colors.cursor_has_value.then(|| colors.cursor.into()),
            palette: colors.palette.map(Rgb::from),
        };
        let recoloured = new_colors.foreground != snap.colors.foreground
            || new_colors.background != snap.colors.background
            || new_colors.palette != snap.colors.palette;
        let foreign = self.last_consumer != snap.consumer;
        self.last_consumer = snap.consumer;
        let (rows, cols) = self.handles.size();
        let dirty = self.handles.dirty();
        let full = foreign
            || recoloured
            || snap.needs_full_copy
            || dirty == ffi::GHOSTTY_RENDER_STATE_DIRTY_FULL
            || (rows, cols) != (snap.screen.rows(), snap.screen.cols());
        let before = snap.screen.generation();
        snap.screen.ensure_capacity(rows, cols);
        snap.row_generations.resize(rows, 0);
        snap.row_ids.resize(rows, [0, 0]);
        // Rows rewritten now carry the generation this copy bumps to below.
        let stamp = snap.generation + 1;
        let mode = if full {
            RowCopy::All
        } else if dirty != ffi::GHOSTTY_RENDER_STATE_DIRTY_FALSE {
            RowCopy::Dirty
        } else {
            RowCopy::IdsOnly
        };
        (snap.rows_copied, snap.selection) = self.copy_rows(
            &mut snap.screen,
            &colors,
            mode,
            &mut snap.row_generations,
            &mut snap.row_ids,
            stamp,
        );
        snap.needs_full_copy = false;
        let cursor = cursor_snapshot(self.handles.cursor());
        let changed = snap.begin_changed
            || snap.screen.generation() != before
            || new_colors != snap.colors
            || cursor != snap.cursor
            || snap.rows_copied > 0;
        snap.colors = new_colors;
        snap.cursor = cursor;
        snap.begin_changed = false;
        if changed {
            snap.generation += 1;
        }
        true
    }

    /// Rewrites the captured rows `mode` selects, sets `stamps[row] = stamp` for each, and returns
    /// how many it rewrote and the visible selection. Every captured row's id and selected columns
    /// are read, even when nothing is dirty: a region scroll renews the ids of rows it leaves
    /// clean, and a clean row keeps its selection. Rows the render state did not provide get id
    /// `[0, 0]`; unless `IdsOnly`, they are also blanked, stamped and counted.
    fn copy_rows(
        &mut self,
        screen: &mut Screen,
        colors: &ffi::GhosttyRenderStateColors,
        mode: RowCopy,
        stamps: &mut [u64],
        ids: &mut [[u64; 2]],
        stamp: u64,
    ) -> (usize, Option<SelectionSpan>) {
        let (rows, cols) = (screen.rows(), screen.cols());
        let (mut row, mut copied, mut selection) = (0, 0, None);
        if self.handles.load_rows() {
            while row < rows && self.handles.next_row() {
                let rewrite = match mode {
                    RowCopy::All => true,
                    RowCopy::Dirty => self.handles.row_dirty(),
                    RowCopy::IdsOnly => false,
                };
                if rewrite {
                    self.copy_row(screen, row, cols, colors);
                    stamps[row] = stamp;
                    copied += 1;
                }
                ids[row] = self.handles.row_id();
                if let Some((start, end)) = self.handles.row_selection() {
                    let first = selection.map_or((row, usize::from(start)), |(first, _)| first);
                    selection = Some((first, (row, usize::from(end))));
                }
                row += 1;
            }
        }
        ids[row..rows].fill([0, 0]);
        if mode == RowCopy::IdsOnly {
            return (copied, selection);
        }
        for blank in row..rows {
            blank_row(screen, blank, cols);
        }
        stamps[row..rows].fill(stamp);
        (copied + (rows - row), selection)
    }

    /// Rewrites one row from the current row iterator position, padding to `cols`.
    fn copy_row(
        &mut self,
        screen: &mut Screen,
        row: usize,
        cols: usize,
        colors: &ffi::GhosttyRenderStateColors,
    ) {
        let mut col = 0;
        if self.handles.load_cells() {
            while col < cols && self.handles.next_cell() {
                let raw = self.handles.cell(&mut self.codepoints);
                let (c, flags, attrs, extra) =
                    resolve_cell(&raw, &self.codepoints, colors, &mut self.grapheme);
                screen.update_cell(row, col, c, flags, attrs, extra);
                col += 1;
            }
        }
        for pad in col..cols {
            screen.update_cell(
                row,
                pad,
                ' ',
                CellFlags::empty(),
                CellAttributes::default(),
                None,
            );
        }
        screen.set_row_wrap(row, self.handles.row_wrap());
    }
}

/// Which captured rows a copy rewrites; every mode reads every row's id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowCopy {
    All,
    /// Only rows the render state flags dirty.
    Dirty,
    /// None: the render state is clean, but ids may have moved (region scroll off-screen).
    IdsOnly,
}

/// Clears a row the render state did not provide.
fn blank_row(screen: &mut Screen, row: usize, cols: usize) {
    for col in 0..cols {
        screen.update_cell(
            row,
            col,
            ' ',
            CellFlags::empty(),
            CellAttributes::default(),
            None,
        );
    }
    screen.set_row_wrap(row, false);
}

/// A cell in Tililix's resolved form: `(char, flags, attributes, grapheme overflow)`.
type ResolvedCell = (char, CellFlags, CellAttributes, Option<Arc<Vec<char>>>);

/// Resolves one render-state cell: palette indices become RGB through the
/// effective palette, bold makes ANSI 0–7 bright, inverse is applied by
/// swapping, and a cell with no background keeps `Color::Default` so the
/// pane's own background shows. The `*_IS_DEFAULT_*` flags record which final
/// colours are the terminal defaults, so a renderer can substitute its own.
fn resolve_cell(
    raw: &ffi::RawCell,
    codepoints: &[u32],
    colors: &ffi::GhosttyRenderStateColors,
    grapheme: &mut Vec<char>,
) -> ResolvedCell {
    let style = &raw.style;
    let resolve = |color: ffi::GhosttyStyleColor, default: ffi::GhosttyColorRgb| {
        resolve_style_color(color, default, &colors.palette)
    };
    let mut flags = match raw.wide {
        ffi::GHOSTTY_CELL_WIDE_WIDE => CellFlags::WIDE_CHAR,
        ffi::GHOSTTY_CELL_WIDE_SPACER_TAIL => CellFlags::WIDE_CHAR_SPACER,
        ffi::GHOSTTY_CELL_WIDE_SPACER_HEAD => {
            CellFlags::WIDE_CHAR_SPACER | CellFlags::WIDE_CHAR_SPACER_HEAD
        }
        _ => CellFlags::empty(),
    };
    if raw.hyperlink {
        flags = flags | CellFlags::HYPERLINK;
    }

    if codepoints.is_empty() {
        if style.has(ffi::GHOSTTY_STYLE_FLAG_INVERSE) && !style.fg_color.is_set() {
            flags = flags | CellFlags::BG_IS_DEFAULT_FG;
        }
        let bg = if style.has(ffi::GHOSTTY_STYLE_FLAG_INVERSE) {
            rgb(resolve(style.fg_color, colors.foreground))
        } else if style.bg_color.is_set() {
            rgb(resolve(style.bg_color, colors.background))
        } else {
            Color::Default
        };
        let c = if flags.contains(CellFlags::WIDE_CHAR_SPACER) {
            '\0'
        } else {
            ' '
        };
        return (
            c,
            flags,
            CellAttributes {
                bg,
                ..CellAttributes::default()
            },
            None,
        );
    }

    let (c, extra) = if let [cp] = codepoints {
        (char::from_u32(*cp).unwrap_or(' '), None)
    } else {
        grapheme.clear();
        grapheme.extend(codepoints.iter().filter_map(|&cp| char::from_u32(cp)));
        match grapheme.as_slice() {
            [] => (' ', None),
            [only] => (*only, None),
            [first, ..] => {
                flags = flags | CellFlags::HAS_EXTRA;
                (*first, Some(Arc::new(grapheme.clone())))
            }
        }
    };
    if !flags.contains(CellFlags::WIDE_CHAR)
        && !flags.contains(CellFlags::WIDE_CHAR_SPACER)
        && c.width() == Some(2)
    {
        flags = flags | CellFlags::WIDE_CHAR;
    }

    let fg_color = match style.fg_color.palette_index() {
        Some(index) if style.has(ffi::GHOSTTY_STYLE_FLAG_BOLD) && index < 8 => {
            ffi::GhosttyStyleColor::from_palette(index + 8)
        }
        _ => style.fg_color,
    };
    let fg = resolve(fg_color, colors.foreground);
    let (bg, has_bg) = if style.bg_color.is_set() {
        (resolve(style.bg_color, colors.background), true)
    } else {
        (colors.background, false)
    };
    let (fg, bg, has_bg) = if style.has(ffi::GHOSTTY_STYLE_FLAG_INVERSE) {
        (bg, fg, true)
    } else {
        (fg, bg, has_bg)
    };
    flags = flags | default_colour_flags(style);
    let attrs = CellAttributes {
        fg: rgb(fg),
        bg: if has_bg { rgb(bg) } else { Color::Default },
        bold: style.has(ffi::GHOSTTY_STYLE_FLAG_BOLD),
        italic: style.has(ffi::GHOSTTY_STYLE_FLAG_ITALIC),
        underline: underline_style(style.underline()),
        underline_color: if style.underline_color.is_set() {
            rgb(resolve(style.underline_color, colors.foreground))
        } else {
            Color::Default
        },
        strikethrough: style.has(ffi::GHOSTTY_STYLE_FLAG_STRIKETHROUGH),
        inverse: false,
        dim: style.has(ffi::GHOSTTY_STYLE_FLAG_FAINT),
        invisible: style.has(ffi::GHOSTTY_STYLE_FLAG_INVISIBLE),
    };
    (c, flags, attrs, extra)
}

/// Which final colours of a text cell are the terminal defaults: with inverse, the
/// unset background becomes the foreground and the unset foreground the background.
fn default_colour_flags(style: &ffi::GhosttyStyle) -> CellFlags {
    let (fg_set, bg_set) = (style.fg_color.is_set(), style.bg_color.is_set());
    let mut flags = CellFlags::empty();
    if style.has(ffi::GHOSTTY_STYLE_FLAG_INVERSE) {
        if !bg_set {
            flags = flags | CellFlags::FG_IS_DEFAULT_BG;
        }
        if !fg_set {
            flags = flags | CellFlags::BG_IS_DEFAULT_FG;
        }
    } else if !fg_set {
        flags = flags | CellFlags::FG_IS_DEFAULT_FG;
    }
    flags
}

/// libghostty's underline style; an unknown non-zero value draws as a single line.
fn underline_style(raw: i32) -> Underline {
    match raw {
        ffi::GHOSTTY_SGR_UNDERLINE_NONE => Underline::None,
        ffi::GHOSTTY_SGR_UNDERLINE_DOUBLE => Underline::Double,
        ffi::GHOSTTY_SGR_UNDERLINE_CURLY => Underline::Curly,
        ffi::GHOSTTY_SGR_UNDERLINE_DOTTED => Underline::Dotted,
        ffi::GHOSTTY_SGR_UNDERLINE_DASHED => Underline::Dashed,
        _ => Underline::Single,
    }
}

/// A resolved colour as an explicit (non-default) cell colour.
fn rgb(c: ffi::GhosttyColorRgb) -> Color {
    Color::Rgb(c.r, c.g, c.b)
}

/// RGB for a style colour: direct RGB as is; a palette index through
/// `palette`; anything else (none, an unknown tag) as `default`.
fn resolve_style_color(
    color: ffi::GhosttyStyleColor,
    default: ffi::GhosttyColorRgb,
    palette: &[ffi::GhosttyColorRgb; 256],
) -> ffi::GhosttyColorRgb {
    if let Some(direct) = color.rgb() {
        return direct;
    }
    match color.palette_index() {
        Some(index) => palette[usize::from(index)],
        None => default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_snapshot_is_empty() {
        let snap = Snapshot::new();
        assert_eq!((snap.rows(), snap.cols(), snap.generation()), (0, 0, 0));
        assert_eq!(snap.cursor(), None);
        assert_eq!(snap.viewport(), Viewport::default());
        assert_eq!(snap.modes(), SnapshotModes::default());
        assert!(snap.kitty().entries.is_empty() && snap.kitty().images.is_empty());
    }

    #[test]
    fn release_memory_frees_the_grid_and_images() {
        let mut snap = Snapshot::new();
        snap.screen = Screen::new(24, 80);
        snap.kitty.images.insert(
            1,
            Arc::new(ImagePixels {
                id: 1,
                fingerprint: 1,
                width: 1,
                height: 1,
                rgba: Box::new([0; 4]),
            }),
        );
        let before = snap.generation();
        snap.release_memory();
        assert_eq!((snap.rows(), snap.cols()), (0, 0));
        assert!(snap.kitty().images.is_empty());
        assert!(snap.generation() > before);
    }
    use crate::Terminal;

    // A handle is shared with the hold callback (parse thread) and the draw path.
    const _: () = {
        const fn shareable<T: Send + Sync + 'static>() {}
        shareable::<RenderHandle>();
    };

    /// The render state is freed by the last handle, not by the terminal.
    #[test]
    fn render_handle_outlives_its_terminal() {
        let mut term = Terminal::new(4, 10, 100).expect("terminal");
        term.feed(b"x");
        let handle = term.render_handle();
        assert_eq!(
            handle.lock().0.handles.begin_update(term.raw_handle_mut()),
            ffi::GHOSTTY_SUCCESS
        );
        drop(term);
        assert_eq!(handle.lock().0.handles.end_update(), ffi::GHOSTTY_SUCCESS);
    }

    #[test]
    fn render_handle_moves_between_threads() {
        let term = Terminal::new(4, 10, 100).expect("terminal");
        let handle = term.render_handle();
        let rc = std::thread::spawn(move || handle.lock().0.handles.end_update())
            .join()
            .expect("thread");
        assert_eq!(rc, ffi::GHOSTTY_SUCCESS);
    }
    use crate::cell::{CellFlags, Color};

    fn snap_of(bytes: &[u8]) -> Snapshot {
        let mut term = Terminal::new(24, 80, 100).expect("terminal");
        term.feed(bytes);
        term.snapshot()
    }

    fn row_text(snap: &Snapshot, row: usize, cols: usize) -> String {
        snap.screen().row(row)[..cols].iter().map(|c| c.c).collect()
    }

    #[test]
    fn snapshot_copies_cells_and_viewport() {
        let snap = snap_of(b"Hello");
        assert_eq!((snap.rows(), snap.cols()), (24, 80));
        assert_eq!(row_text(&snap, 0, 5), "Hello");
        assert_eq!(
            snap.viewport(),
            Viewport {
                total: 24,
                offset: 0,
                len: 24
            }
        );
        assert!(snap.generation() > 0);
    }

    #[test]
    fn sgr_colours_resolve_to_rgb() {
        let snap = snap_of(b"\x1b[38;2;255;0;128mX");
        assert_eq!(snap.screen().cell(0, 0).attrs.fg, Color::Rgb(255, 0, 128));
    }

    /// Bold ANSI 0–7 use the bright entries 8–15, as VTE does.
    #[test]
    fn bold_makes_ansi_colours_bright() {
        let snap = snap_of(b"\x1b[1;31mA\x1b[0m\x1b[91mB");
        assert_eq!(
            snap.screen().cell(0, 0).attrs.fg,
            snap.screen().cell(0, 1).attrs.fg
        );
    }

    #[test]
    fn inverse_swaps_into_an_explicit_background() {
        let cell = snap_of(b"\x1b[7mI").screen().cell(0, 0).clone();
        assert!(matches!(cell.attrs.bg, Color::Rgb(..)));
        assert!(!cell.attrs.inverse, "inverse is resolved by the swap");
    }

    /// SGR 8 marks concealed text and SGR 28 ends it; the character is kept for copying.
    #[test]
    fn sgr_8_conceals_and_28_reveals() {
        let snap = snap_of(b"\x1b[8mA\x1b[28mB");
        let (hidden, shown) = (snap.screen().cell(0, 0), snap.screen().cell(0, 1));
        assert!(hidden.attrs.invisible, "SGR 8");
        assert_eq!(hidden.c, 'A', "the character stays");
        assert!(!shown.attrs.invisible, "SGR 28");
    }

    #[test]
    fn a_print_into_the_last_column_leaves_a_pending_wrap() {
        let mut term = Terminal::new(2, 3, 0).expect("terminal");
        term.feed(b"ab");
        assert!(
            !term.snapshot().modes().cursor_pending_wrap,
            "a column left"
        );
        term.feed(b"c");
        let snap = term.snapshot();
        assert!(snap.modes().cursor_pending_wrap);
        let cursor = snap.cursor().expect("cursor");
        assert_eq!((cursor.row, cursor.col), (0, 2), "on the last column");
        term.feed(b"d");
        assert!(!term.snapshot().modes().cursor_pending_wrap, "wrapped");
    }

    #[test]
    fn a_wide_character_that_wraps_leaves_a_spacer_head() {
        let mut term = Terminal::new(2, 3, 0).expect("terminal");
        term.feed("ab中".as_bytes());
        let snap = term.snapshot();
        let screen = snap.screen();
        let head = screen.cell(0, 2).flags;
        assert!(head.contains(CellFlags::WIDE_CHAR_SPACER), "still a spacer");
        assert!(head.contains(CellFlags::WIDE_CHAR_SPACER_HEAD));
        assert!(screen.cell(1, 0).flags.contains(CellFlags::WIDE_CHAR));
        let tail = screen.cell(1, 1).flags;
        assert!(tail.contains(CellFlags::WIDE_CHAR_SPACER));
        assert!(!tail.contains(CellFlags::WIDE_CHAR_SPACER_HEAD), "a tail");
    }

    #[test]
    fn wide_and_grapheme_cells() {
        let snap = snap_of("中e\u{301}".as_bytes());
        let screen = snap.screen();
        assert!(screen.cell(0, 0).flags.contains(CellFlags::WIDE_CHAR));
        assert!(screen
            .cell(0, 1)
            .flags
            .contains(CellFlags::WIDE_CHAR_SPACER));
        assert_eq!(screen.cell(0, 1).c, '\0');
        let accented = screen.cell(0, 2);
        assert!(accented.flags.contains(CellFlags::HAS_EXTRA));
        let mut text = String::new();
        accented.write_grapheme(&mut text);
        assert_eq!(text, "e\u{301}");
    }

    #[test]
    fn soft_wrap_is_copied() {
        let mut term = Terminal::new(5, 10, 0).expect("terminal");
        term.feed(b"short\r\n0123456789abc");
        let snap = term.snapshot();
        assert!(!snap.screen().is_row_wrapped(0));
        assert!(snap.screen().is_row_wrapped(1));
        assert!(!snap.screen().is_row_wrapped(2));
    }

    /// The bit marks exactly the linked cells.
    #[test]
    fn a_printed_link_flags_its_cells_only() {
        let mut bytes = b"ab".to_vec();
        bytes.extend(crate::osc8("https://a.example/", "link"));
        bytes.extend_from_slice(b"cd");
        let snap = snap_of(&bytes);
        let linked: Vec<bool> = (0..8)
            .map(|c| {
                snap.screen()
                    .cell(0, c)
                    .flags
                    .contains(CellFlags::HYPERLINK)
            })
            .collect();
        assert_eq!(linked, [false, false, true, true, true, true, false, false]);
    }

    /// Incremental and full copies both carry the bit; a rewritten row loses it.
    #[test]
    fn the_link_bit_follows_the_rows_it_is_copied_with() {
        let (mut term, render, mut snap) = live(4, 20);
        let linked = |snap: &Snapshot, col| {
            snap.screen()
                .cell(0, col)
                .flags
                .contains(CellFlags::HYPERLINK)
        };
        term.feed(&crate::osc8("https://a.example/", "link"));
        refresh(&mut term, &render, &mut snap);
        assert!((1..4).contains(&snap.rows_copied), "an incremental copy");
        assert!(linked(&snap, 0), "incremental");
        term.scroll_viewport_bottom();
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.rows_copied, 4, "a full copy");
        assert!(linked(&snap, 3), "full");
        term.feed(b"\rplai");
        refresh(&mut term, &render, &mut snap);
        assert!(!linked(&snap, 0) && !linked(&snap, 3), "overwritten");
    }

    /// A tag from a newer libghostty-vt reads as "no colour".
    #[test]
    fn unknown_style_colour_tag_reads_as_default() {
        let default_rgb = ffi::GhosttyColorRgb { r: 1, g: 2, b: 3 };
        let palette = [ffi::GhosttyColorRgb { r: 9, g: 9, b: 9 }; 256];
        let unknown = ffi::GhosttyStyleColor {
            tag: 3,
            value: ffi::GhosttyStyleColorValue { palette: 0 },
        };
        assert_eq!(
            resolve_style_color(unknown, default_rgb, &palette),
            default_rgb
        );
    }

    #[test]
    fn cursor_follows_output() {
        let cursor = snap_of(b"Hello").cursor().expect("cursor in the viewport");
        assert_eq!((cursor.row, cursor.col), (0, 5));
        assert!(cursor.visible);
    }

    /// Browsing history moves the cursor out of the copied viewport.
    #[test]
    fn cursor_is_none_when_scrolled_out() {
        let mut term = Terminal::new(5, 20, 10_000).expect("terminal");
        for _ in 0..50 {
            term.feed(b"line\r\n");
        }
        assert!(term.snapshot().cursor().is_some());
        term.scroll_viewport_delta(-1000);
        let scrolled = term.snapshot();
        assert_eq!(scrolled.cursor(), None);
        assert_eq!(scrolled.viewport().offset, 0);
        term.scroll_viewport_bottom();
        assert!(term.snapshot().cursor().is_some());
    }

    #[test]
    fn decscusr_sets_the_cursor_shape() {
        for (seq, shape) in [
            (&b"\x1b[5 q"[..], CursorShape::Bar),
            (b"\x1b[1 q", CursorShape::Block),
            (b"\x1b[3 q", CursorShape::Underline),
            (b"\x1b[2 q", CursorShape::Block),
        ] {
            let cursor = snap_of(seq).cursor().expect("cursor");
            assert_eq!(cursor.shape, shape, "{seq:?}");
        }
        let blinking = snap_of(b"\x1b[5 q").cursor().expect("cursor").blinking;
        let steady = snap_of(b"\x1b[6 q").cursor().expect("cursor").blinking;
        assert_ne!(blinking, steady, "DECSCUSR 5 blinks, 6 does not");
    }

    #[test]
    fn osc12_sets_the_cursor_colour() {
        assert_eq!(snap_of(b"").colors().cursor, None);
        let colors = *snap_of(b"\x1b]12;rgb:ff/00/00\x07").colors();
        assert_eq!(colors.cursor, Some(Rgb { r: 255, g: 0, b: 0 }));
    }

    #[test]
    fn modes_are_read_at_begin() {
        assert_eq!(snap_of(b"").modes(), SnapshotModes::default());
        assert_eq!(
            snap_of(b"\x1b[?5h\x1b[?1000h").modes(),
            SnapshotModes {
                reverse_video: true,
                mouse_tracking: true,
                alt_screen: false,
                cursor_pending_wrap: false,
            }
        );
    }

    #[test]
    fn alt_screen_mode_follows_1049_enter_and_exit() {
        let (mut term, render, mut snap) = live(4, 10);
        assert!(!snap.modes().alt_screen);
        term.feed(b"\x1b[?1049h");
        refresh(&mut term, &render, &mut snap);
        assert!(snap.modes().alt_screen, "entered");
        term.feed(b"\x1b[?1049l");
        refresh(&mut term, &render, &mut snap);
        assert!(!snap.modes().alt_screen, "left");
    }

    fn refresh(term: &mut Terminal, render: &RenderHandle, snap: &mut Snapshot) {
        let mut guard = render.lock();
        term.begin_snapshot(&mut guard, snap);
        guard.finish_snapshot(snap);
    }

    fn live(rows: usize, cols: usize) -> (Terminal, RenderHandle, Snapshot) {
        let mut term = Terminal::new(rows, cols, 100).expect("terminal");
        let render = term.render_handle();
        let mut snap = Snapshot::new();
        refresh(&mut term, &render, &mut snap);
        (term, render, snap)
    }

    #[test]
    fn idle_refresh_copies_nothing_and_keeps_the_generation() {
        let (mut term, render, mut snap) = live(24, 80);
        assert_eq!(snap.rows_copied, 24, "first refresh is full");
        let generation = snap.generation();
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.rows_copied, 0);
        assert_eq!(snap.generation(), generation);
    }

    /// `feed` no longer forces a full rebuild: one changed row, one row copied.
    #[test]
    fn output_copies_only_dirty_rows() {
        let (mut term, render, mut snap) = live(24, 80);
        term.feed(b"x");
        refresh(&mut term, &render, &mut snap);
        assert!(
            (1..24).contains(&snap.rows_copied),
            "copied {}",
            snap.rows_copied
        );
        assert_eq!(snap.screen().cell(0, 0).c, 'x');
    }

    /// Rust-side changes libghostty does not track force a full copy.
    #[test]
    fn scroll_resize_and_reset_force_a_full_copy() {
        /// A named Rust-side operation libghostty does not mark dirty.
        type Op = (&'static str, fn(&mut Terminal));
        let ops: [Op; 4] = [
            ("scroll", |t| t.scroll_viewport_delta(-1)),
            ("bottom", |t| t.scroll_viewport_bottom()),
            ("resize", |t| t.resize(24, 81).expect("valid size")),
            ("reset", |t| t.reset()),
        ];
        for (name, op) in ops {
            let (mut term, render, mut snap) = live(24, 80);
            op(&mut term);
            refresh(&mut term, &render, &mut snap);
            assert_eq!(snap.rows_copied, 24, "{name}");
        }
    }

    /// A render state's dirty flags describe the last snapshot it filled;
    /// any other snapshot gets a full copy.
    #[test]
    fn another_consumer_forces_a_full_copy() {
        let (mut term, render, mut snap) = live(24, 80);
        let _other = term.snapshot();
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.rows_copied, 24);
        let clone = snap.clone();
        assert_ne!(clone.consumer, snap.consumer);
    }

    #[test]
    fn row_ids_follow_rows_through_output_and_viewport_scrolling() {
        let (mut term, render, mut snap) = live(5, 10);
        term.feed(b"a\r\nb\r\nc\r\nd\r\ne");
        refresh(&mut term, &render, &mut snap);
        let before = snap.row_ids().to_vec();
        assert_eq!(before.len(), snap.rows());
        assert!(before.iter().all(|id| *id != [0, 0]), "{before:?}");
        let mut distinct = before.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), 5, "one id per row");
        term.feed(b"\r\nf");
        refresh(&mut term, &render, &mut snap);
        let after = snap.row_ids().to_vec();
        assert_eq!(&after[..4], &before[1..], "output scroll: every row up one");
        term.scroll_viewport_delta(-1);
        refresh(&mut term, &render, &mut snap);
        assert_eq!(
            &snap.row_ids()[1..],
            &after[..4],
            "viewport scroll: down one"
        );
        assert_eq!(snap.row_ids()[0], before[0], "the row back from history");
        term.scroll_viewport_bottom();
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.row_ids(), &after[..]);
    }

    #[test]
    fn row_ids_survive_in_place_writes_and_erase_display() {
        let (mut term, render, mut snap) = live(3, 10);
        term.feed(b"a\r\nb");
        refresh(&mut term, &render, &mut snap);
        let before = snap.row_ids().to_vec();
        for bytes in [&b"x"[..], b"\x1b[H\x1b[2J", b"\x1b[1;1Hhello"] {
            term.feed(bytes);
            refresh(&mut term, &render, &mut snap);
            assert_eq!(snap.row_ids(), &before[..], "after {bytes:?}");
        }
    }

    #[test]
    fn a_new_row_gets_an_id_not_on_screen_before() {
        let (mut term, render, mut snap) = live(3, 10);
        term.feed(b"a\r\nb\r\nc");
        refresh(&mut term, &render, &mut snap);
        let before = snap.row_ids().to_vec();
        term.feed(b"\r\nd");
        refresh(&mut term, &render, &mut snap);
        let new = snap.row_ids()[2];
        assert_ne!(new, [0, 0]);
        assert!(!before.contains(&new), "{new:?} in {before:?}");
        snap.release_memory();
        assert!(
            snap.row_ids().is_empty(),
            "a forced full copy starts from no ids"
        );
        let clone = snap.clone();
        assert_eq!(clone.row_ids(), snap.row_ids());
    }

    /// The renderer reveals a screen switch or a resize by repacking every row: the snapshot
    /// must rewrite them all.
    #[test]
    fn a_screen_switch_and_a_resize_rewrite_every_row() {
        let (mut term, render, mut snap) = live(4, 10);
        term.feed(b"a\r\nb");
        refresh(&mut term, &render, &mut snap);
        for bytes in [&b"\x1b[?1049h"[..], b"\x1b[?1049l"] {
            term.feed(bytes);
            refresh(&mut term, &render, &mut snap);
            assert_eq!(snap.rows_copied, 4, "after {bytes:?}");
        }
        term.resize(5, 12).expect("valid size");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.rows_copied, 5, "resize");
        assert_eq!(snap.row_ids().len(), 5);
    }

    /// Canary (Ghostty bump): a DECSTBM region scroll replaces the id of every row on the
    /// page, so the renderer must align rows by content there.
    #[test]
    fn a_region_scroll_replaces_every_row_id() {
        let (mut term, render, mut snap) = live(5, 10);
        term.feed(b"a\r\nb\r\nc\r\nd\r\ne");
        refresh(&mut term, &render, &mut snap);
        let before = snap.row_ids().to_vec();
        term.feed(b"\x1b[2;4r\x1b[4;1H\n\x1b[r");
        refresh(&mut term, &render, &mut snap);
        for (row, id) in snap.row_ids().iter().enumerate() {
            assert!(!before.contains(id), "row {row} kept {id:?}");
        }
    }

    /// Canary (Ghostty bump): ids are unique per screen only; the alternate screen's ids
    /// repeat the primary's.
    #[test]
    fn alternate_screen_row_ids_may_repeat_primary_ids() {
        let (mut term, render, mut snap) = live(4, 10);
        term.feed(b"a\r\nb");
        refresh(&mut term, &render, &mut snap);
        let primary = snap.row_ids().to_vec();
        term.feed(b"\x1b[?1049h");
        refresh(&mut term, &render, &mut snap);
        assert!(
            snap.row_ids().iter().any(|id| primary.contains(id)),
            "{:?} vs {primary:?}",
            snap.row_ids()
        );
    }

    /// A region scroll renews the id of a row outside the region without marking it dirty:
    /// the incremental copy must still hold the full copy's ids.
    #[test]
    fn a_region_scroll_updates_the_id_of_a_clean_row_below_it() {
        let (mut term, render, mut snap) = live(6, 10);
        term.feed(b"abc\r\n");
        refresh(&mut term, &render, &mut snap);
        term.feed(b"\x1b[2;5r\x1b[2;1H\x1bM\x1b[r");
        refresh(&mut term, &render, &mut snap);
        assert!(
            snap.rows_copied < 6,
            "row 6 stays clean: {}",
            snap.rows_copied
        );
        assert_eq!(snap.row_ids(), term.snapshot().row_ids());
    }

    /// Scrolled into history, a region scroll in the active area renews the visible rows'
    /// page ids yet leaves the render state clean: an idle refresh must still read them,
    /// without copying a row or moving the generation.
    #[test]
    fn a_region_scroll_below_a_scrolled_up_viewport_updates_its_row_ids() {
        let (mut term, render, mut snap) = live(6, 10);
        term.feed(&b"line\r\n".repeat(40));
        term.scroll_viewport_delta(-5);
        refresh(&mut term, &render, &mut snap);
        term.feed(b"abc\r\n");
        refresh(&mut term, &render, &mut snap);
        let generation = snap.generation();
        term.feed(b"\x1b[2;5r\x1b[2;1H\x1bM\x1b[r");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.row_ids(), term.snapshot().row_ids());
        assert_eq!(snap.rows_copied, 0);
        assert_eq!(snap.generation(), generation);
    }

    /// The scheme defaults, as the app gives them: fg 10,20,30, bg 40,50,60,
    /// cursor 70,80,90, palette 1 = 1,2,3.
    fn scheme(term: &mut Terminal) {
        let mut ansi = [(0, 0, 0); 16];
        ansi[1] = (1, 2, 3);
        term.set_default_colors((10, 20, 30), (40, 50, 60), Some((70, 80, 90)), &ansi);
    }

    /// A new scheme re-resolves cells already copied on the next refresh.
    #[test]
    fn a_scheme_change_re_resolves_existing_cells() {
        let (mut term, render, mut snap) = live(24, 80);
        term.feed(b"\x1b[31mR");
        refresh(&mut term, &render, &mut snap);
        scheme(&mut term);
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.screen().cell(0, 0).attrs.fg, Color::Rgb(1, 2, 3));
        assert_eq!(snap.rows_copied, 24);
    }

    #[test]
    fn the_scheme_defaults_reach_the_snapshot() {
        let mut term = Terminal::new(4, 10, 0).expect("terminal");
        assert_eq!(term.snapshot().colors().cursor, None, "nothing set yet");
        scheme(&mut term);
        let colors = *term.snapshot().colors();
        assert_eq!(
            colors.foreground,
            Rgb {
                r: 10,
                g: 20,
                b: 30
            }
        );
        assert_eq!(
            colors.background,
            Rgb {
                r: 40,
                g: 50,
                b: 60
            }
        );
        assert_eq!(
            colors.cursor,
            Some(Rgb {
                r: 70,
                g: 80,
                b: 90
            })
        );
        assert_eq!(colors.palette[1], Rgb { r: 1, g: 2, b: 3 });
    }

    /// OSC 11 replaces the default background of cells already on screen;
    /// OSC 111 brings the scheme's back.
    #[test]
    fn a_program_background_is_drawn_until_reset() {
        let (mut term, render, mut snap) = live(4, 10);
        scheme(&mut term);
        term.feed(b"A\x1b[7mB");
        refresh(&mut term, &render, &mut snap);
        term.feed(b"\x1b]11;rgb:10/20/30\x1b\\");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(
            snap.colors().background,
            Rgb {
                r: 0x10,
                g: 0x20,
                b: 0x30
            }
        );
        assert_eq!(
            snap.rows_copied, 4,
            "the colour change re-resolves every row"
        );
        assert_eq!(
            snap.screen().cell(0, 1).attrs.fg,
            Color::Rgb(0x10, 0x20, 0x30),
            "an inverse cell's text is the new background"
        );
        term.feed(b"\x1b]111\x1b\\");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(
            snap.colors().background,
            Rgb {
                r: 40,
                g: 50,
                b: 60
            }
        );
        assert_eq!(snap.screen().cell(0, 1).attrs.fg, Color::Rgb(40, 50, 60));
    }

    /// Every SGR underline form lands in the snapshot: `4` and `4:1` single, `4:2`–`4:5`,
    /// `21` double, `4:0` and `24` clear.
    #[test]
    fn underline_styles_reach_the_snapshot() {
        let (mut term, render, mut snap) = live(2, 20);
        term.feed(b"a\x1b[4mb\x1b[4:1mc\x1b[4:2md\x1b[4:3me\x1b[4:4mf\x1b[4:5mg");
        term.feed(b"\x1b[24mh\x1b[21mi\x1b[4:0mj\x1b[4:3m\x1b[24mk");
        refresh(&mut term, &render, &mut snap);
        let styles: Vec<Underline> = (0..11)
            .map(|col| snap.screen().cell(0, col).attrs.underline)
            .collect();
        use Underline::*;
        assert_eq!(
            styles,
            [None, Single, Single, Double, Curly, Dotted, Dashed, None, Double, None, None]
        );
    }

    /// SGR 58 sets the underline colour (RGB as is, a palette index through the effective
    /// palette, OSC 4 included), SGR 59 and SGR 0 clear it; inverse leaves it alone.
    #[test]
    fn underline_colour_is_resolved_and_cleared() {
        let (mut term, render, mut snap) = live(2, 20);
        scheme(&mut term);
        term.feed(b"\x1b[4;58:2::9:8:7ma\x1b[58:5:1mb\x1b[59mc\x1b[58:2::1:1:1;7md\x1b[0;4me");
        refresh(&mut term, &render, &mut snap);
        let colour = |snap: &Snapshot, col| snap.screen().cell(0, col).attrs.underline_color;
        assert_eq!(colour(&snap, 0), Color::Rgb(9, 8, 7));
        assert_eq!(
            colour(&snap, 1),
            Color::Rgb(1, 2, 3),
            "palette 1 of the scheme"
        );
        assert_eq!(colour(&snap, 2), Color::Default);
        assert_eq!(colour(&snap, 3), Color::Rgb(1, 1, 1), "inverse keeps it");
        assert_eq!(colour(&snap, 4), Color::Default);
        term.feed(b"\x1b]4;1;rgb:ff/80/00\x07");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(
            colour(&snap, 1),
            Color::Rgb(0xff, 0x80, 0x00),
            "OSC 4 entry"
        );
    }

    /// OSC 4 recolours cells using that entry, OSC 104 restores the scheme's;
    /// OSC 10 and OSC 12 reach the snapshot and OSC 110/112 undo them.
    #[test]
    fn program_palette_foreground_and_cursor_are_drawn_until_reset() {
        let (mut term, render, mut snap) = live(4, 10);
        scheme(&mut term);
        term.feed(b"\x1b[31mR\x1b[0m");
        refresh(&mut term, &render, &mut snap);
        term.feed(b"\x1b]4;1;rgb:ff/80/00\x07\x1b]10;rgb:01/01/01\x07\x1b]12;rgb:02/02/02\x07");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(
            snap.screen().cell(0, 0).attrs.fg,
            Color::Rgb(0xff, 0x80, 0x00)
        );
        assert_eq!(
            snap.colors().palette[1],
            Rgb {
                r: 0xff,
                g: 0x80,
                b: 0
            }
        );
        assert_eq!(snap.colors().foreground, Rgb { r: 1, g: 1, b: 1 });
        assert_eq!(snap.colors().cursor, Some(Rgb { r: 2, g: 2, b: 2 }));
        term.feed(b"\x1b]104\x07\x1b]110\x07\x1b]112\x07");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.screen().cell(0, 0).attrs.fg, Color::Rgb(1, 2, 3));
        assert_eq!(
            snap.colors().foreground,
            Rgb {
                r: 10,
                g: 20,
                b: 30
            }
        );
        assert_eq!(
            snap.colors().cursor,
            Some(Rgb {
                r: 70,
                g: 80,
                b: 90
            })
        );
    }

    /// A scheme change keeps what a program set, as in Ghostty.
    #[test]
    fn a_scheme_change_keeps_program_colours() {
        let mut term = Terminal::new(4, 10, 0).expect("terminal");
        scheme(&mut term);
        term.feed(b"\x1b]11;rgb:10/20/30\x07\x1b]4;1;rgb:ff/80/00\x07");
        term.set_default_colors((9, 9, 9), (8, 8, 8), None, &[(6, 6, 6); 16]);
        let colors = *term.snapshot().colors();
        assert_eq!(
            colors.background,
            Rgb {
                r: 0x10,
                g: 0x20,
                b: 0x30
            }
        );
        assert_eq!(colors.foreground, Rgb { r: 9, g: 9, b: 9 });
        assert_eq!(
            colors.palette[1],
            Rgb {
                r: 0xff,
                g: 0x80,
                b: 0
            }
        );
        assert_eq!(colors.palette[2], Rgb { r: 6, g: 6, b: 6 });
    }

    /// Resolves one cell against fixed engine defaults (fg 1,2,3; bg 4,5,6) after `edit`
    /// sets up its style.
    fn resolve_with(
        codepoints: &[u32],
        edit: impl FnOnce(&mut ffi::GhosttyStyle),
    ) -> (CellFlags, crate::cell::CellAttributes) {
        let mut style = ffi::GhosttyStyle::default();
        edit(&mut style);
        let raw = ffi::RawCell {
            len: codepoints.len(),
            wide: ffi::GHOSTTY_CELL_WIDE_NARROW,
            hyperlink: false,
            style,
        };
        let mut colors = ffi::GhosttyRenderStateColors::init_sized();
        colors.foreground = ffi::GhosttyColorRgb { r: 1, g: 2, b: 3 };
        colors.background = ffi::GhosttyColorRgb { r: 4, g: 5, b: 6 };
        let (_, flags, attrs, _) = resolve_cell(&raw, codepoints, &colors, &mut Vec::new());
        (flags, attrs)
    }

    /// A direct RGB style colour.
    fn style_rgb(r: u8, g: u8, b: u8) -> ffi::GhosttyStyleColor {
        ffi::GhosttyStyleColor {
            tag: ffi::GHOSTTY_STYLE_COLOR_RGB,
            value: ffi::GhosttyStyleColorValue {
                rgb: ffi::GhosttyColorRgb { r, g, b },
            },
        }
    }

    /// `[FG_IS_DEFAULT_FG, FG_IS_DEFAULT_BG, BG_IS_DEFAULT_FG]` of `flags`.
    fn default_flags(flags: CellFlags) -> [bool; 3] {
        [
            CellFlags::FG_IS_DEFAULT_FG,
            CellFlags::FG_IS_DEFAULT_BG,
            CellFlags::BG_IS_DEFAULT_FG,
        ]
        .map(|f| flags.contains(f))
    }

    const A: u32 = 'A' as u32;

    #[test]
    fn plain_text_uses_the_default_foreground() {
        let (flags, attrs) = resolve_with(&[A], |_| {});
        assert_eq!(default_flags(flags), [true, false, false]);
        assert_eq!((attrs.fg, attrs.bg), (Color::Rgb(1, 2, 3), Color::Default));
    }

    #[test]
    fn an_sgr_foreground_is_not_a_default() {
        let (flags, _) = resolve_with(&[A], |s| s.fg_color = style_rgb(9, 9, 9));
        assert_eq!(default_flags(flags), [false; 3]);
        let (flags, _) = resolve_with(&[A], |s| {
            s.fg_color = ffi::GhosttyStyleColor::from_palette(1)
        });
        assert_eq!(default_flags(flags), [false; 3]);
    }

    #[test]
    fn inverse_without_colours_swaps_both_defaults() {
        let (flags, attrs) = resolve_with(&[A], |s| s.set(ffi::GHOSTTY_STYLE_FLAG_INVERSE, true));
        assert_eq!(default_flags(flags), [false, true, true]);
        assert_eq!(
            (attrs.fg, attrs.bg),
            (Color::Rgb(4, 5, 6), Color::Rgb(1, 2, 3))
        );
    }

    #[test]
    fn inverse_with_a_background_leaves_the_default_foreground_as_bg() {
        let (flags, attrs) = resolve_with(&[A], |s| {
            s.set(ffi::GHOSTTY_STYLE_FLAG_INVERSE, true);
            s.bg_color = style_rgb(7, 8, 9);
        });
        assert_eq!(default_flags(flags), [false, false, true]);
        assert_eq!(
            (attrs.fg, attrs.bg),
            (Color::Rgb(7, 8, 9), Color::Rgb(1, 2, 3))
        );
    }

    #[test]
    fn inverse_with_a_foreground_leaves_the_default_background_as_fg() {
        let (flags, attrs) = resolve_with(&[A], |s| {
            s.set(ffi::GHOSTTY_STYLE_FLAG_INVERSE, true);
            s.fg_color = style_rgb(7, 8, 9);
        });
        assert_eq!(default_flags(flags), [false, true, false]);
        assert_eq!(
            (attrs.fg, attrs.bg),
            (Color::Rgb(4, 5, 6), Color::Rgb(7, 8, 9))
        );
    }

    #[test]
    fn inverse_with_both_colours_has_no_default() {
        let (flags, _) = resolve_with(&[A], |s| {
            s.set(ffi::GHOSTTY_STYLE_FLAG_INVERSE, true);
            s.fg_color = style_rgb(7, 8, 9);
            s.bg_color = style_rgb(9, 8, 7);
        });
        assert_eq!(default_flags(flags), [false; 3]);
    }

    #[test]
    fn an_inverted_blank_cell_flags_the_default_foreground_background() {
        let (flags, attrs) = resolve_with(&[], |s| s.set(ffi::GHOSTTY_STYLE_FLAG_INVERSE, true));
        assert_eq!(default_flags(flags), [false, false, true]);
        assert_eq!(attrs.bg, Color::Rgb(1, 2, 3));
        let (flags, _) = resolve_with(&[], |s| {
            s.set(ffi::GHOSTTY_STYLE_FLAG_INVERSE, true);
            s.fg_color = style_rgb(7, 8, 9);
        });
        assert_eq!(default_flags(flags), [false; 3]);
        let (flags, attrs) = resolve_with(&[], |_| {});
        assert_eq!(default_flags(flags), [false; 3]);
        assert_eq!(attrs.bg, Color::Default);
    }

    #[test]
    fn sgr_and_inverse_reach_the_default_colour_flags() {
        let snap = snap_of(b"A\x1b[31mB\x1b[0m\x1b[7mC\x1b[0m");
        let flags = |col| default_flags(snap.screen().cell(0, col).flags);
        assert_eq!(flags(0), [true, false, false]);
        assert_eq!(flags(1), [false, false, false]);
        assert_eq!(flags(2), [false, true, true]);
    }

    /// libghostty's render state swaps fg/bg under DECSCNM; the snapshot
    /// undoes that, scheme and program colours alike, so the renderer swaps
    /// once by itself when `reverse_video` is set.
    #[test]
    fn decscnm_leaves_the_default_colours_unswapped() {
        for program in [
            &b""[..],
            &b"\x1b]10;rgb:11/22/33\x07\x1b]11;rgb:44/55/66\x07"[..],
        ] {
            let mut term = Terminal::new(4, 10, 0).expect("terminal");
            scheme(&mut term);
            term.feed(program);
            let plain = *term.snapshot().colors();
            term.feed(b"\x1b[?5hA");
            let snap = term.snapshot();
            assert!(snap.modes().reverse_video);
            assert_eq!(snap.colors().foreground, plain.foreground);
            assert_eq!(snap.colors().background, plain.background);
            let fg = plain.foreground;
            let cell = snap.screen().cell(0, 0);
            assert_eq!(cell.attrs.fg, Color::Rgb(fg.r, fg.g, fg.b));
            assert_eq!(default_flags(cell.flags), [true, false, false]);
        }
    }
    mod incremental {
        use super::*;
        use crate::cell::CellAttributes;
        use proptest::prelude::*;

        #[derive(Debug, Clone)]
        enum Op {
            Feed(Vec<u8>),
            Scroll(i8),
            Bottom,
            Resize(u8, u8),
            /// An OSC colour set or reset (palette 0-15, fg, bg).
            Colour(Vec<u8>),
        }

        fn op() -> impl Strategy<Value = Op> {
            let chunk = prop::sample::select(vec![
                b"abc".to_vec(),
                b"\r\n".to_vec(),
                b"0123456789".to_vec(),
                b"\x1b[31m".to_vec(),
                b"\x1b[1;7m".to_vec(),
                b"\x1b[0m".to_vec(),
                b"\x1b[2J".to_vec(),
                b"\x1b[H".to_vec(),
                b"\x1b[3;5H".to_vec(),
                b"\x1b[K".to_vec(),
                b"\x1b[L".to_vec(),
                b"\x1b[?1049h".to_vec(),
                b"\x1b[?1049l".to_vec(),
                "中".as_bytes().to_vec(),
                "e\u{301}".as_bytes().to_vec(),
            ]);
            prop_oneof![
                4 => prop::collection::vec(chunk, 1..6).prop_map(|c| Op::Feed(c.concat())),
                1 => (-5i8..5).prop_map(Op::Scroll),
                1 => Just(Op::Bottom),
                1 => (2u8..8, 2u8..12).prop_map(|(r, c)| Op::Resize(r, c)),
                1 => prop_oneof![
                    (0u8..16, any::<(u8, u8, u8)>()).prop_map(|(i, (r, g, b))| {
                        format!("\x1b]4;{i};rgb:{r:02x}/{g:02x}/{b:02x}\x07")
                    }),
                    (10u8..12, any::<(u8, u8, u8)>()).prop_map(|(n, (r, g, b))| {
                        format!("\x1b]{n};rgb:{r:02x}/{g:02x}/{b:02x}\x07")
                    }),
                    Just("\x1b]104\x07\x1b]110\x07\x1b]111\x07".to_owned()),
                ]
                .prop_map(|osc| Op::Colour(osc.into_bytes())),
            ]
        }

        fn apply(term: &mut Terminal, op: &Op) {
            match op {
                Op::Feed(bytes) => term.feed(bytes),
                Op::Scroll(delta) => term.scroll_viewport_delta(isize::from(*delta)),
                Op::Bottom => term.scroll_viewport_bottom(),
                Op::Resize(rows, cols) => term
                    .resize(usize::from(*rows), usize::from(*cols))
                    .expect("valid size"),
                Op::Colour(osc) => term.feed(osc),
            }
        }

        type GridCell = (char, CellFlags, CellAttributes, Option<Vec<char>>, bool);

        /// Every visible property of the grid, for equality.
        fn grid(snap: &Snapshot) -> Vec<GridCell> {
            let screen = snap.screen();
            (0..screen.rows())
                .flat_map(|r| {
                    screen.row(r).iter().map(move |c| {
                        (
                            c.c,
                            c.flags,
                            c.attrs.clone(),
                            c.extra.as_deref().cloned(),
                            screen.is_row_wrapped(r),
                        )
                    })
                })
                .collect()
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(64))]

            /// The dirty-row skip never loses a change: a long-lived snapshot
            /// equals a full copy of a twin terminal fed the same operations.
            #[test]
            fn incremental_snapshot_matches_a_fresh_one(ops in prop::collection::vec(op(), 1..24)) {
                let mut term = Terminal::new(6, 10, 50).expect("terminal");
                let mut twin = Terminal::new(6, 10, 50).expect("terminal");
                let render = term.render_handle();
                let mut snap = Snapshot::new();
                for op in &ops {
                    apply(&mut term, op);
                    apply(&mut twin, op);
                    refresh(&mut term, &render, &mut snap);
                    let fresh = twin.snapshot();
                    prop_assert_eq!(grid(&snap), grid(&fresh), "after {:?}", op);
                    prop_assert_eq!(snap.cursor(), fresh.cursor());
                    prop_assert_eq!(snap.viewport(), fresh.viewport());
                }
            }
        }

        type GridRow = Vec<GridCell>;

        /// One row of `grid`, for a consumer that rebuilds rows one by one.
        fn grid_row(snap: &Snapshot, r: usize) -> GridRow {
            let screen = snap.screen();
            screen
                .row(r)
                .iter()
                .map(|c| {
                    (
                        c.c,
                        c.flags,
                        c.attrs.clone(),
                        c.extra.as_deref().cloned(),
                        screen.is_row_wrapped(r),
                    )
                })
                .collect()
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(64))]

            /// A consumer that skips some refreshes (no draw after them) and
            /// rebuilds only `rows_changed_since(seen)` when it does draw
            /// always holds the same grid as a fresh full copy.
            #[test]
            fn skipping_consumer_matches_a_fresh_copy(
                steps in prop::collection::vec((op(), any::<bool>()), 1..24),
            ) {
                let mut term = Terminal::new(6, 10, 50).expect("terminal");
                let render = term.render_handle();
                let mut snap = Snapshot::new();
                let mut mirror: Vec<GridRow> = Vec::new();
                let mut seen = 0;
                for (op, draws) in &steps {
                    apply(&mut term, op);
                    refresh(&mut term, &render, &mut snap);
                    if !draws {
                        continue;
                    }
                    mirror.resize(snap.rows(), GridRow::new());
                    for r in snap.rows_changed_since(seen) {
                        mirror[r] = grid_row(&snap, r);
                    }
                    seen = snap.generation();
                    let fresh = term.snapshot();
                    let expected: Vec<GridRow> = (0..fresh.rows()).map(|r| grid_row(&fresh, r)).collect();
                    prop_assert_eq!(&mirror, &expected, "after {:?}", op);
                }
            }
        }

        /// Byte chunks that move, replace or keep row ids: output, DECSTBM region scrolls, ED,
        /// the alternate screen, RIS, and enough lines to prune at the scrollback cap.
        fn id_chunk() -> impl Strategy<Value = Vec<u8>> {
            prop::sample::select(vec![
                b"abc\r\n".to_vec(),
                b"x".to_vec(),
                b"\x1b[2;4r\x1b[4;1H\n\x1b[r".to_vec(),
                b"\x1b[2;5r\x1b[2;1H\x1bM\x1b[r".to_vec(),
                b"\x1b[H\x1b[2J".to_vec(),
                b"\x1b[3J".to_vec(),
                b"\x1b[?1049h".to_vec(),
                b"\x1b[?1049l".to_vec(),
                b"\x1bc".to_vec(),
                b"line\r\n".repeat(40),
            ])
        }

        fn id_op() -> impl Strategy<Value = Op> {
            prop_oneof![
                4 => prop::collection::vec(id_chunk(), 1..4).prop_map(|c| Op::Feed(c.concat())),
                1 => (-5i8..5).prop_map(Op::Scroll),
                1 => Just(Op::Bottom),
                1 => (2u8..8, 2u8..12).prop_map(|(r, c)| Op::Resize(r, c)),
            ]
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(64))]

            /// A long-lived snapshot that copies only dirty rows holds the same row ids as a
            /// fresh full copy of a twin terminal fed the same operations (ids are per-page
            /// serials, deterministic for equal histories).
            #[test]
            fn incremental_row_ids_equal_a_full_copy(ops in prop::collection::vec(id_op(), 1..24)) {
                let mut term = Terminal::new(6, 10, 10).expect("terminal");
                let mut twin = Terminal::new(6, 10, 10).expect("terminal");
                let render = term.render_handle();
                let mut snap = Snapshot::new();
                for op in &ops {
                    apply(&mut term, op);
                    apply(&mut twin, op);
                    refresh(&mut term, &render, &mut snap);
                    let fresh = twin.snapshot();
                    prop_assert_eq!(snap.row_ids().len(), snap.rows());
                    prop_assert_eq!(snap.row_ids(), fresh.row_ids(), "after {:?}", op);
                }
            }
        }
    }

    use crate::kitty_graphics::enable_kitty_graphics;
    use crate::kitty_list::PlacementLayer;

    /// 1x1 red RGBA, transmitted and placed over 4x2 cells as image 7.
    const RED: &[u8] = b"\x1b_Ga=T,f=32,s=1,v=1,c=4,r=2,i=7,q=2;/wAA/w==\x1b\\";
    /// The same id with blue pixels.
    const BLUE: &[u8] = b"\x1b[H\x1b_Ga=T,f=32,s=1,v=1,c=4,r=2,i=7,q=2;AAD//w==\x1b\\";
    /// 1x1 green RGB (no alpha) as image 8.
    const GREEN_RGB: &[u8] = b"\x1b_Ga=T,f=24,s=1,v=1,c=2,r=1,i=8,q=2;AP8A\x1b\\";
    const DELETE_ALL: &[u8] = b"\x1b_Ga=d,d=A,q=2\x1b\\";

    fn kitty_terminal() -> (Terminal, RenderHandle, Snapshot) {
        let mut term = Terminal::new(24, 80, 100).expect("terminal");
        enable_kitty_graphics(&mut term, 1 << 20).expect("kitty graphics");
        term.set_cell_size(10, 20);
        let render = term.render_handle();
        (term, render, Snapshot::new())
    }

    #[test]
    fn kitty_placement_and_pixels_are_copied() {
        let (mut term, render, mut snap) = kitty_terminal();
        term.feed(RED);
        refresh(&mut term, &render, &mut snap);
        let kitty = snap.kitty();
        assert_eq!(kitty.entries.len(), 1);
        let entry = kitty.entries[0];
        assert_eq!(entry.image_id, 7);
        assert_eq!((entry.pixel_width, entry.pixel_height), (40, 40));
        assert_eq!(entry.layer, PlacementLayer::AboveText);
        let image = &kitty.images[&7];
        assert_eq!((image.width, image.height), (1, 1));
        assert_eq!(&image.rgba[..], &[255, 0, 0, 255]);
        assert_ne!(image.fingerprint, 0);
    }

    #[test]
    fn unchanged_image_keeps_its_pixels() {
        let (mut term, render, mut snap) = kitty_terminal();
        term.feed(RED);
        refresh(&mut term, &render, &mut snap);
        let first = Arc::clone(&snap.kitty().images[&7]);
        term.feed(b"more text");
        refresh(&mut term, &render, &mut snap);
        assert!(
            Arc::ptr_eq(&first, &snap.kitty().images[&7]),
            "pixels were copied again"
        );
    }

    #[test]
    fn retransmitted_image_gets_new_pixels() {
        let (mut term, render, mut snap) = kitty_terminal();
        term.feed(RED);
        refresh(&mut term, &render, &mut snap);
        let red = Arc::clone(&snap.kitty().images[&7]);
        term.feed(BLUE);
        refresh(&mut term, &render, &mut snap);
        let blue = &snap.kitty().images[&7];
        assert_ne!(blue.fingerprint, red.fingerprint);
        assert_eq!(&blue.rgba[..], &[0, 0, 255, 255]);
    }

    #[test]
    fn rgb_images_become_rgba() {
        let (mut term, render, mut snap) = kitty_terminal();
        term.feed(GREEN_RGB);
        refresh(&mut term, &render, &mut snap);
        assert_eq!(&snap.kitty().images[&8].rgba[..], &[0, 255, 0, 255]);
    }

    #[test]
    fn deleted_images_leave_the_snapshot() {
        let (mut term, render, mut snap) = kitty_terminal();
        term.feed(RED);
        refresh(&mut term, &render, &mut snap);
        term.feed(DELETE_ALL);
        refresh(&mut term, &render, &mut snap);
        assert!(snap.kitty().entries.is_empty());
        assert!(snap.kitty().images.is_empty());
    }

    /// ED 3 erases the scrollback: a placement already scrolled into it is
    /// removed (upstream keeps the unplaced image until quota eviction). The
    /// placement is seen in history first, so the test cannot pass on an
    /// image that never was there.
    #[test]
    fn clearing_the_scrollback_removes_placements_anchored_in_it() {
        let (mut term, render, mut snap) = kitty_terminal();
        term.feed(RED);
        term.feed(&b"\r\n".repeat(30));
        refresh(&mut term, &render, &mut snap);
        assert!(
            snap.kitty().entries.is_empty(),
            "image scrolled out of the active area"
        );
        term.scroll_viewport_delta(-1000);
        refresh(&mut term, &render, &mut snap);
        assert_eq!(
            snap.kitty().entries.len(),
            1,
            "the placement is visible in history"
        );
        term.feed(b"\x1b[H\x1b[2J\x1b[3J");
        term.scroll_viewport_delta(-1000);
        refresh(&mut term, &render, &mut snap);
        assert!(
            snap.kitty().entries.is_empty(),
            "{:?}",
            snap.kitty().entries
        );
    }

    /// `C=0` leaves the cursor on the image's last row, however tall the image,
    /// so the next line of output starts below it.
    #[test]
    fn the_cursor_ends_below_an_image_taller_than_the_screen() {
        let (mut term, render, mut snap) = kitty_terminal();
        term.feed(b"\x1b_Ga=T,f=32,s=1,v=1,c=4,r=60,i=9,q=2;/wAA/w==\x1b\\\r\n");
        refresh(&mut term, &render, &mut snap);
        let info = snap.kitty().entries[0];
        assert_eq!(info.grid_rows, 60);
        let last_image_row = info.viewport_row + 59;
        let cursor = snap.cursor().expect("cursor in viewport");
        assert_eq!(cursor.row as i32, last_image_row + 1);
    }

    /// A tiny image declaring billions of rows scrolls no further than the
    /// tallest loadable image (10,000 px) needs, so the command stays cheap.
    #[test]
    fn a_huge_row_count_scrolls_no_more_than_the_tallest_image() {
        let mut term = Terminal::new(24, 80, 10_000).expect("terminal");
        enable_kitty_graphics(&mut term, 1 << 20).expect("kitty graphics");
        term.set_cell_size(10, 20);
        let start = std::time::Instant::now();
        term.feed(b"\x1b_Ga=T,f=32,s=1,v=1,c=1,r=4294967295,i=9,q=2;/wAA/w==\x1b\\");
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        // One more row than the 500 rows a 10,000 px image spans in 20 px cells.
        assert!(term.scrollback_rows() <= 501, "{}", term.scrollback_rows());
        let render = term.render_handle();
        let mut snap = Snapshot::new();
        refresh(&mut term, &render, &mut snap);
        let cursor = snap.cursor().expect("cursor in viewport");
        assert_eq!((cursor.row, cursor.col), (23, 1));
    }

    /// Renderer boundary: a frame clone copies placements, never pixels.
    #[test]
    fn cloning_a_snapshot_shares_pixels() {
        let (mut term, render, mut snap) = kitty_terminal();
        term.feed(RED);
        refresh(&mut term, &render, &mut snap);
        let clone = snap.clone();
        assert!(Arc::ptr_eq(
            &clone.kitty().images[&7],
            &snap.kitty().images[&7]
        ));
    }

    /// Two refreshes without a draw in between: the second must not hide
    /// the first one's rows from a consumer that saw neither.
    #[test]
    fn row_generations_survive_refreshes_the_consumer_skipped() {
        let (mut term, render, mut snap) = live(24, 80);
        assert_eq!(snap.row_generations().len(), 24);
        assert!(
            snap.rows_changed_since(0).eq(0..24),
            "first refresh is full"
        );
        let seen = snap.generation();
        refresh(&mut term, &render, &mut snap);
        assert_eq!(
            snap.rows_changed_since(seen).count(),
            0,
            "idle refresh stamps nothing"
        );
        term.feed(b"\x1b[3;1Hx");
        refresh(&mut term, &render, &mut snap); // e.g. a hit-test refresh
        term.feed(b"\x1b[6;1Hy");
        refresh(&mut term, &render, &mut snap); // the next draw
        let dirty: Vec<usize> = snap.rows_changed_since(seen).collect();
        assert!(dirty.contains(&2) && dirty.contains(&5), "{dirty:?}");
        assert!(!dirty.contains(&20), "{dirty:?}");
        assert!(snap
            .row_generations()
            .iter()
            .all(|&g| g <= snap.generation()));
        assert_eq!(snap.rows_changed_since(snap.generation()).count(), 0);
    }

    /// `release_memory`, a resize and a clone's first refresh restamp every
    /// row above any generation a consumer saw before.
    #[test]
    fn full_copies_restamp_every_row() {
        let (mut term, render, mut snap) = live(24, 80);
        let seen = snap.generation();
        snap.release_memory();
        assert!(snap.row_generations().is_empty());
        refresh(&mut term, &render, &mut snap);
        assert!(
            snap.rows_changed_since(seen).eq(0..24),
            "after release_memory"
        );

        let seen = snap.generation();
        term.resize(30, 80).expect("valid size");
        refresh(&mut term, &render, &mut snap);
        assert!(snap.rows_changed_since(seen).eq(0..30), "after resize");

        let mut clone = snap.clone();
        assert_eq!(clone.row_generations(), snap.row_generations());
        let seen = clone.generation();
        refresh(&mut term, &render, &mut clone);
        assert!(
            clone.rows_changed_since(seen).eq(0..30),
            "clone's first refresh"
        );
    }

    #[test]
    fn the_span_is_the_visible_part_of_the_terminal_selection() {
        let (mut term, render, mut snap) = live(3, 10);
        term.feed(b"l0\r\nl1\r\nl2\r\nl3\r\nl4");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.visible_selection(), None);
        term.set_selection(term.grid_ref(1, 1).zip(term.grid_ref(2, 0)));
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.visible_selection(), Some(((1, 1), (2, 0))));
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.rows_copied, 0, "premise: nothing dirty");
        assert_eq!(
            snap.visible_selection(),
            Some(((1, 1), (2, 0))),
            "clean rows"
        );
        term.feed(b"\x1b[1;5Hx");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(
            snap.visible_selection(),
            Some(((1, 1), (2, 0))),
            "a partial copy"
        );
        term.scroll_viewport_delta(-2);
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.visible_selection(), None, "below the viewport");
        term.scroll_viewport_delta(1);
        refresh(&mut term, &render, &mut snap);
        assert_eq!(
            snap.visible_selection(),
            Some(((2, 1), (2, 9))),
            "its first row shows"
        );
    }

    #[test]
    fn a_selection_change_is_one_new_generation() {
        let (mut term, render, mut snap) = live(3, 10);
        let seen = snap.generation();
        term.set_selection(term.grid_ref(0, 0).zip(term.grid_ref(0, 3)));
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.generation(), seen + 1);
        refresh(&mut term, &render, &mut snap);
        assert_eq!(
            snap.generation(),
            seen + 1,
            "nothing more until the next change"
        );
    }

    #[test]
    fn a_set_span_lasts_until_the_next_copy() {
        let (mut term, render, mut snap) = live(3, 10);
        snap.set_selection(Some(((0, 1), (2, 4))));
        assert_eq!(snap.visible_selection(), Some(((0, 1), (2, 4))));
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.visible_selection(), None, "the terminal has none");
    }

    /// The search's own scroll is invisible to libghostty's dirty tracking.
    #[test]
    fn scroll_viewport_to_row_sets_force_full() {
        let (mut term, render, mut snap) = live(4, 20);
        for i in 0..30 {
            term.feed(format!("{i}\r\n").as_bytes());
        }
        refresh(&mut term, &render, &mut snap);
        term.scroll_viewport_to_row(3);
        assert!(
            term.force_full,
            "the next copy is full whatever libghostty marks"
        );
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.rows_copied, 4);
        assert_eq!(snap.viewport().offset, 3);
        assert_eq!(snap.screen().cell(0, 0).c, '3');
    }

    #[test]
    fn snapshot_copies_the_origin_and_screen_at_begin() {
        use crate::reader::AnchorMark;
        let (mut term, render, mut snap) = live(4, 20);
        assert_eq!(snap.origin(), None, "no anchor");
        assert_eq!(snap.screen_key(), ScreenKey::Primary);
        for i in 0..20 {
            term.feed(format!("line {i}\r\n").as_bytes());
        }
        term.set_row_anchor(5, AnchorMark { abs: 105, epoch: 7 })
            .expect("anchor");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(
            snap.origin(),
            Some(RowOrigin {
                base: 100,
                epoch: 7
            })
        );
        term.set_row_anchor(5, AnchorMark { abs: 3, epoch: 7 })
            .expect("anchor");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.origin(), None, "abs < y names no base");
        term.clear_row_anchor();
        term.feed(b"\x1b[?1049h");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.screen_key(), ScreenKey::Alternate);
        assert_eq!(snap.origin(), None);
    }

    /// Like the selection, the highlights belong to the widget: a refresh and a
    /// clone keep them.
    #[test]
    fn search_highlights_survive_refreshes_and_clones() {
        let (mut term, render, mut snap) = live(4, 20);
        let highlights = SearchHighlights {
            matches: vec![((0, 0), (0, 2))],
            selected: Some(((0, 0), (0, 2))),
            basis: SpanBasis::default(),
        };
        snap.set_search(highlights.clone());
        term.feed(b"x");
        refresh(&mut term, &render, &mut snap);
        assert_eq!(snap.search(), &highlights);
        assert_eq!(snap.clone().search(), &highlights);
    }

    /// A 3×10 snapshot of blank cells whose view is absolute rows 5..=7 of 8.
    fn search_snap() -> Snapshot {
        let mut snap = Snapshot::new();
        snap.screen = Screen::new(3, 10);
        snap.viewport = Viewport {
            total: 8,
            offset: 5,
            len: 3,
        };
        snap
    }

    fn highlights(matches: Vec<AbsSpan>, selected: Option<AbsSpan>) -> SearchHighlights {
        SearchHighlights {
            matches,
            selected,
            basis: SpanBasis::default(),
        }
    }

    fn run(row: usize, first: usize, last: usize, selected: bool) -> SearchRun {
        SearchRun {
            row,
            first,
            last,
            selected,
        }
    }

    #[test]
    fn visible_search_clips_to_the_viewport() {
        let mut snap = search_snap();
        snap.set_search(highlights(
            vec![
                ((1, 0), (2, 3)),
                ((4, 8), (6, 2)),
                ((6, 4), (6, 6)),
                ((7, 9), (9, 0)),
            ],
            None,
        ));
        assert_eq!(
            snap.visible_search(),
            vec![
                run(0, 0, 9, false),
                run(1, 0, 2, false),
                run(1, 4, 6, false),
                run(2, 9, 9, false)
            ]
        );
    }

    #[test]
    fn visible_search_is_empty_on_a_basis_mismatch() {
        let mut snap = search_snap();
        let base = highlights(vec![((5, 0), (5, 2))], Some(((6, 0), (6, 1))));
        snap.set_search(base.clone());
        assert_eq!(
            snap.visible_search().len(),
            2,
            "precondition: the basis holds"
        );
        let mismatched = [
            SpanBasis {
                screen: ScreenKey::Alternate,
                ..base.basis
            },
            SpanBasis {
                origin: Some(RowOrigin { base: 1, epoch: 9 }),
                ..base.basis
            },
            SpanBasis {
                total: 9,
                ..base.basis
            },
        ];
        for basis in mismatched {
            snap.set_search(SearchHighlights {
                basis,
                ..base.clone()
            });
            assert!(snap.visible_search().is_empty(), "{basis:?}");
        }
        snap.set_search(SearchHighlights {
            basis: SpanBasis {
                total: 7,
                ..base.basis
            },
            ..base
        });
        assert_eq!(
            snap.visible_search().len(),
            2,
            "rows appended since keep the basis valid"
        );
    }

    #[test]
    fn visible_search_puts_the_selected_match_first() {
        let mut snap = search_snap();
        snap.set_search(highlights(
            vec![((5, 0), (5, 2)), ((6, 0), (6, 2))],
            Some(((5, 0), (5, 2))),
        ));
        assert_eq!(
            snap.visible_search(),
            vec![run(0, 0, 2, true), run(0, 0, 2, false), run(1, 0, 2, false)]
        );
    }

    #[test]
    fn visible_search_keeps_the_selected_match_when_plain_runs_fill_the_limit() {
        let mut snap = search_snap();
        let cells: Vec<AbsSpan> = (5..8)
            .flat_map(|r| (0..10).map(move |c| ((r, c), (r, c))))
            .collect();
        snap.set_search(highlights(cells, Some(((7, 8), (7, 9)))));
        let runs = snap.visible_search();
        assert_eq!(runs.len(), 30, "still at most rows × cols runs");
        assert!(runs.contains(&run(2, 8, 9, true)), "{runs:?}");
    }

    /// Writes `c` at viewport `(row, col)` with `flags`, concealed when `hidden`.
    fn put(snap: &mut Snapshot, row: usize, col: usize, c: char, flags: CellFlags, hidden: bool) {
        let attrs = CellAttributes {
            invisible: hidden,
            ..CellAttributes::default()
        };
        snap.screen.update_cell(row, col, c, flags, attrs, None);
    }

    #[test]
    fn visible_search_skips_concealed_cells() {
        let mut snap = search_snap();
        for col in [2, 3] {
            put(&mut snap, 0, col, 'x', CellFlags::empty(), true);
        }
        for col in 0..3 {
            put(&mut snap, 1, col, 'x', CellFlags::empty(), true);
        }
        snap.set_search(highlights(vec![((5, 0), (5, 5)), ((6, 0), (6, 2))], None));
        assert_eq!(
            snap.visible_search(),
            vec![run(0, 0, 1, false), run(0, 4, 5, false)],
            "split around SGR 8 cells; a run made only of them disappears"
        );
    }

    #[test]
    fn visible_search_extends_over_a_wide_spacer() {
        let mut snap = search_snap();
        put(&mut snap, 0, 3, '中', CellFlags::WIDE_CHAR, false);
        put(&mut snap, 0, 4, '\0', CellFlags::WIDE_CHAR_SPACER, false);
        snap.set_search(highlights(vec![((5, 3), (5, 3))], None));
        assert_eq!(snap.visible_search(), vec![run(0, 3, 4, false)]);
    }

    #[test]
    fn visible_search_returns_at_most_rows_times_cols_runs() {
        let mut snap = search_snap();
        for row in 0..3 {
            for col in (1..10).step_by(2) {
                put(&mut snap, row, col, 'x', CellFlags::empty(), true);
            }
        }
        let rows: Vec<AbsSpan> = (5..8).map(|r| ((r, 0), (r, 9))).collect();
        snap.set_search(highlights(rows.repeat(3), None)); // 9 spans × 5 runs
        assert_eq!(snap.visible_search().len(), 30);
    }

    mod search_props {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(128))]

            /// Whatever the spans and cells: runs stay in the grid, never cover
            /// a concealed cell, never stop on a wide head, and number at most
            /// rows × cols.
            #[test]
            fn visible_search_stays_in_the_grid_and_off_concealed_cells(
                rows in 1usize..6,
                cols in 1usize..9,
                offset in 0usize..6,
                cells in proptest::collection::vec(0u8..4, 48),
                spans in proptest::collection::vec(((0usize..14, 0usize..12), (0usize..14, 0usize..12)), 0..8),
                selected in proptest::option::of(((0usize..14, 0usize..12), (0usize..14, 0usize..12))),
            ) {
                let mut snap = Snapshot::new();
                snap.screen = Screen::new(rows, cols);
                snap.viewport = Viewport { total: (offset + rows) as u64, offset: offset as u64, len: rows as u64 };
                // 0 plain, 1 concealed, 2 wide head + spacer, 3 concealed wide head + spacer.
                for row in 0..rows {
                    let mut col = 0;
                    while col < cols {
                        let kind = cells[(row * cols + col) % cells.len()];
                        if kind >= 2 && col + 1 < cols {
                            put(&mut snap, row, col, '中', CellFlags::WIDE_CHAR, kind == 3);
                            put(&mut snap, row, col + 1, '\0', CellFlags::WIDE_CHAR_SPACER, false);
                            col += 2;
                        } else {
                            put(&mut snap, row, col, 'x', CellFlags::empty(), kind == 1);
                            col += 1;
                        }
                    }
                }
                let order = |(a, b): AbsSpan| if a <= b { (a, b) } else { (b, a) };
                snap.set_search(highlights(spans.into_iter().map(order).collect(), selected.map(order)));
                let runs = snap.visible_search();
                prop_assert!(runs.len() <= rows * cols);
                for r in &runs {
                    prop_assert!(r.row < rows && r.first <= r.last && r.last < cols, "{:?}", r);
                    for col in r.first..=r.last {
                        prop_assert!(!snap.concealed(r.row, col), "{:?} covers a concealed cell", r);
                    }
                    let end = snap.screen().cell(r.row, r.last);
                    prop_assert!(
                        !(end.flags.contains(CellFlags::WIDE_CHAR) && r.last + 1 < cols),
                        "{:?} stops on a wide head", r
                    );
                }
            }
        }
    }

    #[test]
    fn a_single_byte_row_reports_byte_equals_column() {
        let mut term = Terminal::new(2, 10, 0).expect("terminal");
        term.feed(b"ab \x1b[2Ccd");
        let snap = term.snapshot();
        let mut out = vec![9];
        assert!(
            !snap.row_byte_columns(0, &mut out),
            "every cell writes one byte"
        );
        assert!(out.is_empty(), "nothing to map");
        assert!(
            !snap.row_byte_columns(7, &mut out),
            "a row past the grid maps nothing"
        );
    }

    mod byte_columns {
        use super::*;
        use proptest::prelude::*;

        /// The bytes and columns the table predicts for viewport row `row`:
        /// a spacer writes nothing, a blank cell one space, any other cell its
        /// grapheme's UTF-8.
        fn predicted(snap: &Snapshot, row: usize) -> (Vec<u8>, Vec<u16>) {
            let (mut bytes, mut cols) = (Vec::new(), Vec::new());
            for (col, cell) in snap.screen().row(row).iter().enumerate() {
                let mut text = String::new();
                if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                } else if cell.has_text() {
                    cell.write_grapheme(&mut text);
                } else {
                    text.push(' ');
                }
                bytes.extend_from_slice(text.as_bytes());
                cols.extend(std::iter::repeat_n(col as u16, text.len()));
            }
            (bytes, cols)
        }

        /// One piece of row content: ASCII, CJK, emoji, a combining mark, or a
        /// gap of never-written cells.
        fn piece() -> impl Strategy<Value = String> {
            prop_oneof![
                "[a-z ]{1,3}",
                Just("中".to_owned()),
                Just("😀".to_owned()),
                Just("e\u{301}".to_owned()),
                (1u8..3).prop_map(|n| format!("\x1b[{n}C")),
            ]
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(128))]
            #[test]
            fn byte_columns_match_the_formatter(pieces in proptest::collection::vec(piece(), 1..10)) {
                let mut term = Terminal::new(3, 9, 0).expect("terminal");
                term.feed(pieces.concat().as_bytes());
                let snap = term.snapshot();
                let mut text = crate::reader::RowText::new();
                term.read_rows(0..2, &mut text).expect("read");
                for row in 0..2 {
                    let read = text.row(row);
                    let (bytes, cols) = predicted(&snap, row);
                    prop_assert!(bytes.starts_with(read), "row {row}: read {:?} predicted {:?}",
                        String::from_utf8_lossy(read), String::from_utf8_lossy(&bytes));
                    let mut map = Vec::new();
                    let mapped = snap.row_byte_columns(row, &mut map);
                    let map = if mapped { map } else { (0..read.len() as u16).collect() };
                    prop_assert!(map.len() >= read.len());
                    prop_assert_eq!(&map[..read.len()], &cols[..read.len()], "row {}", row);
                }
            }
        }
    }
}
