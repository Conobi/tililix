//! Frame capture: a reader-owned copy of the live rows and the side state one drawing needs.
//!
//! [`Frame::begin`] runs under the terminal lock: it copies the rows that changed since the
//! frame's last capture (by the grid's row stamps), relocates the rows a scroll moved, and
//! refreshes the side state. [`Pending::complete`] ends the capture after the lock is released.
//! A frame belongs to one engine: handing it to another engine is a caller bug that the capture
//! catches only when the other engine's clock is behind (it then captures in full).

mod capture;
mod graphics;
mod plan;
mod row;
mod side;
#[cfg(test)]
mod tests;

pub use plan::RowPlan;
pub use row::{FrameRow, RowId, RowKind};
pub use side::{Colours, CursorCell, CursorView, FrameModes, SideState};

use crate::graphics::resolve::{KittyFrame, ViewLocator};
use crate::graphics::store::GraphicsState;
use crate::storage::{
    Anchor, Cell, Gen, RowKey, Screen, ScreenKey, Style, StyleId, TableSnapshot, Tables, ViewTop,
    UNSEEN,
};
use crate::sync::Arc;

/// Most cells (rows times columns) a frame may hold: 64 MiB of cells.
pub const FRAME_MAX_CELLS: usize = 8 << 20;

/// Most wrapped lines one capture walks to place Kitty images in history. Placements on the
/// grid, and those too far to reach the window, cost no walk; a placement refused for want of
/// walks is counted in `CaptureReport::locate_refused`.
pub const KITTY_LOCATE_MAX: usize = 4_096;

/// What `get`s past the end of a frame return.
static BLANK_ROW: FrameRow = FrameRow::EMPTY;

/// What the host asks of one capture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct ViewRequest {
    /// The widget's window height in rows. While the frame follows the live grid only "not zero"
    /// matters: the frame has the engine's size, whatever the widget allocated.
    pub window_rows: u16,
    /// Where the view starts.
    pub top: ViewTop,
}

impl ViewRequest {
    /// A request for the live grid; a zero window is refused as [`CaptureError::ZeroWindow`].
    pub const fn follow(window_rows: u16) -> ViewRequest {
        ViewRequest {
            window_rows,
            top: ViewTop::Follow,
        }
    }

    /// A view of `window_rows` rows starting at the row of `top`; a dropped anchor shows the
    /// newest rows.
    pub const fn at(top: Anchor, window_rows: u16) -> ViewRequest {
        ViewRequest {
            window_rows,
            top: ViewTop::At(top),
        }
    }
}

/// Everything `begin` reads: split borrows of the active screen, taken under the lock.
///
/// New inputs (the Kitty draw list) are added later as fields set by `with_*` methods, so build it
/// with [`FrameInputs::new`]; a struct literal is refused outside the crate:
///
/// ```compile_fail,E0639
/// # use tililix_engine::readers::frame::{FrameInputs, SideState};
/// # use tililix_engine::storage::{Screen, Tables};
/// # fn build<'a>(screen: &'a mut Screen, tables: &'a mut Tables, side: SideState<'a>) {
/// let _ = FrameInputs { screen, tables, side };
/// # }
/// ```
#[non_exhaustive]
pub struct FrameInputs<'a> {
    /// The active screen; `begin` advances its write clock.
    pub screen: &'a mut Screen,
    /// The tables its cells name.
    pub tables: &'a mut Tables,
    /// The state copied with the rows.
    pub side: SideState<'a>,
    graphics: Option<&'a mut GraphicsState>,
    now_ms: u64,
    locator: Option<&'a mut dyn ViewLocator>,
}

impl<'a> FrameInputs<'a> {
    /// The inputs of one capture.
    pub fn new(
        screen: &'a mut Screen,
        tables: &'a mut Tables,
        side: SideState<'a>,
    ) -> FrameInputs<'a> {
        FrameInputs {
            screen,
            tables,
            side,
            graphics: None,
            now_ms: 0,
            locator: None,
        }
    }

    /// Resolves this state's Kitty placements into the frame during `begin`.
    pub fn with_graphics(mut self, graphics: &'a mut GraphicsState) -> FrameInputs<'a> {
        self.graphics = Some(graphics);
        self
    }

    /// The clock the animation code reads, in milliseconds.
    pub fn with_now_ms(mut self, now_ms: u64) -> FrameInputs<'a> {
        self.now_ms = now_ms;
        self
    }

    /// Where anchors are and which placeholder cells show; without it the frame's own rows
    /// give the placeholders and no fixed placement is located.
    pub fn with_locator(mut self, locator: &'a mut dyn ViewLocator) -> FrameInputs<'a> {
        self.locator = Some(locator);
        self
    }
}

/// Why a capture was refused; the frame is untouched.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum CaptureError {
    /// More cells than the frame's cap.
    TooLarge {
        /// Rows asked for (saturated at `u16::MAX`).
        rows: u16,
        /// Columns asked for (saturated at `u16::MAX`).
        cols: u16,
    },
    /// No window: zero rows or zero columns.
    ZeroWindow,
    /// A reservation was refused by the allocator.
    NoMemory,
}

/// What one capture did, for the host's counters and the tests.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[non_exhaustive]
pub struct CaptureReport {
    /// Every row was rebuilt.
    pub full: bool,
    /// Something a reader could draw changed (a row, the cursor, modes, colours, or a full capture).
    pub changed: bool,
    /// Rows copied from the grid.
    pub rows_copied: u32,
    /// Rows relocated to another index without copying a cell.
    pub rows_moved: u32,
    /// Rows left where they were.
    pub rows_kept: u32,
    /// Cells copied from the grid.
    pub cells_copied: u64,
    /// A new table snapshot was taken.
    pub table_snapshot_taken: bool,
    /// Frozen rows filled (viewport reads; zero until it exists).
    pub frozen_rows_filled: u32,
    /// A read needs another try (viewport reads; false until it exists).
    pub needs_retry: bool,
    /// Corrupt-block marker rows (viewport reads).
    pub corrupt_rows: u32,
    /// Frozen cells that lost their style to the id cap (viewport reads).
    pub frozen_styles_degraded: u32,
    /// Frozen cells that lost their cluster text to the byte cap (viewport reads).
    pub frozen_clusters_degraded: u32,
    /// Frozen cells that lost their link to the count or byte cap (viewport reads).
    pub frozen_links_degraded: u32,
    /// Reads that failed for a reason a retry would repeat (viewport reads).
    pub fill_failures: u32,
    /// The scrollbar numbers differ from the last capture's.
    pub viewport_changed: bool,
    /// Anchor lookups spent placing Kitty images.
    pub locates: u32,
    /// Placements that needed a line walk past [`KITTY_LOCATE_MAX`] and were not placed.
    pub locate_refused: u32,
    /// Wrapped lines walked placing Kitty images: one per line, not per image.
    pub locate_walks: u32,
    /// Placeholder images wait for the rows of a scrolled view (retry).
    pub graphics_deferred: bool,
}

/// Where a frame is in its capture cycle.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::readers) enum State {
    /// Nothing held: new, or released.
    Empty,
    /// A capture started and was not completed; the rows may be a mix.
    Incomplete,
    /// The last capture completed.
    Valid,
}

/// Reader-owned copy of one drawing. `Send + Sync + 'static`; no borrow of the engine. Any number
/// of frames can capture the same engine: each keeps its own `seen` clock and none disturbs another.
pub struct Frame {
    pub(in crate::readers) rows: Vec<FrameRow>,
    pub(in crate::readers) scratch: Vec<FrameRow>,
    pub(in crate::readers) pool: Vec<FrameRow>,
    pub(in crate::readers) plan: Vec<RowPlan>,
    pub(in crate::readers) held: Vec<u64>,
    pub(in crate::readers) live: Vec<(u64, u64)>,
    pub(in crate::readers) used: Vec<bool>,
    pub(in crate::readers) keys: Vec<RowKey>,
    pub(in crate::readers) ids: Vec<RowId>,
    pub(in crate::readers) cols: usize,
    pub(in crate::readers) cap: usize,
    pub(in crate::readers) state: State,
    pub(in crate::readers) seen: Gen,
    pub(in crate::readers) generation: u64,
    pub(in crate::readers) screen_key: ScreenKey,
    pub(in crate::readers) layout_gen: u64,
    pub(in crate::readers) live_epoch: u64,
    pub(in crate::readers) table_epoch: u64,
    pub(in crate::readers) snapshot: Option<Arc<TableSnapshot>>,
    pub(in crate::readers) colours: Arc<Colours>,
    pub(in crate::readers) colours_gen: Option<u64>,
    pub(in crate::readers) cursor_cell: Option<CursorCell>,
    pub(in crate::readers) modes: FrameModes,
    pub(in crate::readers) cell_px: (u32, u32),
    pub(in crate::readers) report: CaptureReport,
    pub(in crate::readers) kitty: Arc<KittyFrame>,
    /// `(store mutations, cell size, rows)` of the last `reach_rows` answer.
    pub(in crate::readers) reach: Option<(u64, (u32, u32), u64)>,
    pub(in crate::readers) view: crate::readers::view::ViewState,
}

impl Default for Frame {
    fn default() -> Frame {
        Frame::new()
    }
}

impl Frame {
    /// An empty frame with the hard cell cap; the first `begin` is a full capture.
    pub fn new() -> Frame {
        Frame::with_cell_cap(FRAME_MAX_CELLS)
    }

    /// An empty frame that refuses windows over `cap` cells (never above [`FRAME_MAX_CELLS`]).
    pub fn with_cell_cap(cap: usize) -> Frame {
        Frame {
            rows: Vec::new(),
            scratch: Vec::new(),
            pool: Vec::new(),
            plan: Vec::new(),
            held: Vec::new(),
            live: Vec::new(),
            used: Vec::new(),
            keys: Vec::new(),
            ids: Vec::new(),
            cols: 0,
            cap: cap.min(FRAME_MAX_CELLS),
            state: State::Empty,
            seen: UNSEEN,
            generation: 0,
            screen_key: ScreenKey::Primary,
            layout_gen: 0,
            live_epoch: 0,
            table_epoch: 0,
            snapshot: None,
            colours: Arc::new(Colours::default()),
            colours_gen: None,
            cursor_cell: None,
            modes: FrameModes::default(),
            cell_px: (0, 0),
            report: CaptureReport::default(),
            kitty: Arc::new(KittyFrame::empty(ScreenKey::Primary)),
            reach: None,
            view: crate::readers::view::ViewState::default(),
        }
    }

    /// The Kitty draw list of the last capture; the same `Arc` while the list is unchanged.
    pub fn kitty(&self) -> &Arc<KittyFrame> {
        &self.kitty
    }

    /// Drops the rows, the table snapshot and every scratch buffer (a hidden pane); the next
    /// capture is full. `generation` keeps growing across it.
    pub fn release(&mut self) {
        self.rows = Vec::new();
        self.scratch = Vec::new();
        self.pool = Vec::new();
        self.plan = Vec::new();
        self.held = Vec::new();
        self.live = Vec::new();
        self.used = Vec::new();
        self.keys = Vec::new();
        self.ids = Vec::new();
        self.cols = 0;
        self.snapshot = None;
        self.cursor_cell = None;
        self.colours_gen = None;
        self.view.release();
        self.state = State::Empty;
    }

    /// Bumped by every capture that changed anything a reader could draw; never decreases.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Rows held.
    pub fn rows(&self) -> usize {
        self.rows.len()
    }

    /// Columns of every row.
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// `(rows, cols)`: the engine's size while the frame follows the live grid.
    pub fn size(&self) -> (usize, usize) {
        (self.rows.len(), self.cols)
    }

    /// Row `r`; a blank row with no cells past the end.
    pub fn row(&self, r: usize) -> &FrameRow {
        self.rows.get(r).unwrap_or(&BLANK_ROW)
    }

    /// The generation at which row `r` last changed in content, key or identity; 0 past the end.
    pub fn row_generation(&self, r: usize) -> u64 {
        self.rows.get(r).map_or(0, |row| row.stamp)
    }

    /// The rows whose generation is greater than `seen`: what a reader that drew at `seen` redraws.
    pub fn rows_changed_since(&self, seen: u64) -> impl Iterator<Item = usize> + '_ {
        self.rows
            .iter()
            .enumerate()
            .filter(move |(_, row)| row.stamp > seen)
            .map(|(index, _)| index)
    }

    /// The identity of every row, in order.
    pub fn row_ids(&self) -> &[RowId] {
        &self.ids
    }

    /// What the last capture did for each row.
    pub fn row_plan(&self) -> &[RowPlan] {
        &self.plan
    }

    /// The cursor, only while it is inside the frame.
    pub fn cursor(&self) -> Option<CursorCell> {
        self.cursor_cell
    }

    /// The colours of the last capture.
    pub fn colours(&self) -> &Colours {
        &self.colours
    }

    /// The modes of the last capture.
    pub fn modes(&self) -> FrameModes {
        self.modes
    }

    /// The screen the rows came from.
    pub fn screen_key(&self) -> ScreenKey {
        self.screen_key
    }

    /// The screen's `live_epoch` at the capture: a `Pos` taken from this frame is good until it moves.
    pub fn live_epoch(&self) -> u64 {
        self.live_epoch
    }

    /// The tables' epoch at the capture: it moves when a sweep or reset may have reused ids.
    pub fn table_epoch(&self) -> u64 {
        self.table_epoch
    }

    /// The report of the last capture.
    pub fn last_report(&self) -> &CaptureReport {
        &self.report
    }

    /// Cell size in device pixels, as the host gave it at the last capture.
    pub fn cell_px(&self) -> (u32, u32) {
        self.cell_px
    }

    /// The style of `id` for a cell of row `row`: a live row resolves through the frame's own
    /// table snapshot, never the live tables. The default style for an unknown row or id.
    pub fn style(&self, row: usize, id: StyleId) -> Style {
        match (self.rows.get(row).map(FrameRow::kind), &self.snapshot) {
            (Some(RowKind::Live), Some(snapshot)) => snapshot.style(id),
            (Some(RowKind::Frozen), _) => self.view.locals.resolve_style(id),
            _ => Style::default(),
        }
    }

    /// The text of a cluster cell of row `row`; empty for any other cell or an unknown row.
    pub fn cluster(&self, row: usize, cell: &Cell) -> &str {
        match (
            self.rows.get(row).map(FrameRow::kind),
            &self.snapshot,
            cell.cluster_index(),
        ) {
            (Some(RowKind::Live), Some(snapshot), Some(index)) => snapshot.cluster(index),
            (Some(RowKind::Frozen), _, Some(index)) => self.view.locals.resolve_cluster(index),
            _ => "",
        }
    }

    /// Bytes of decoded history blocks the frame's cache holds.
    #[doc(hidden)]
    pub fn cache_bytes(&self) -> u64 {
        self.view.cache.bytes()
    }

    /// Blocks the frame's cache has decoded so far.
    #[doc(hidden)]
    pub fn cache_decodes(&self) -> u64 {
        self.view.cache.decodes()
    }

    /// Lowers the number of distinct styles one fill may number, to test the overflow rule.
    #[doc(hidden)]
    pub fn debug_local_style_cap(&mut self, cap: usize) {
        self.view.locals.set_style_cap(cap);
    }

    /// Makes the next viewport fill report `error` after it ran, to test how each read error shows.
    #[doc(hidden)]
    pub fn debug_fail_next_fill(&mut self, error: crate::storage::ReadError) {
        self.view.fault = Some(error);
    }

    /// Bytes the frame holds: row cells and structs, shells, scratch vectors, the viewport ids
    /// and block cache (not the table snapshot).
    pub fn memory_bytes(&self) -> usize {
        let cell_slots = |rows: &[FrameRow]| {
            rows.iter()
                .map(|row| row.cells.capacity())
                .fold(0_usize, usize::saturating_add)
        };
        let cells = cell_slots(&self.rows)
            .saturating_add(cell_slots(&self.scratch))
            .saturating_add(cell_slots(&self.pool))
            .saturating_mul(std::mem::size_of::<Cell>());
        let row_structs = self
            .rows
            .capacity()
            .saturating_add(self.scratch.capacity())
            .saturating_add(self.pool.capacity())
            .saturating_mul(std::mem::size_of::<FrameRow>());
        let small = [
            self.plan
                .capacity()
                .saturating_mul(std::mem::size_of::<RowPlan>()),
            self.held
                .capacity()
                .saturating_mul(std::mem::size_of::<u64>()),
            self.live
                .capacity()
                .saturating_mul(std::mem::size_of::<(u64, u64)>()),
            self.used
                .capacity()
                .saturating_mul(std::mem::size_of::<bool>()),
            self.keys
                .capacity()
                .saturating_mul(std::mem::size_of::<RowKey>()),
            self.ids
                .capacity()
                .saturating_mul(std::mem::size_of::<RowId>()),
        ]
        .into_iter()
        .fold(0_usize, usize::saturating_add);
        cells
            .saturating_add(row_structs)
            .saturating_add(small)
            .saturating_add(self.view.bytes())
    }
}

/// A capture whose lock-held half is done; [`Pending::complete`] ends it after the lock is
/// released. Dropping it instead marks the frame incomplete, so the next `begin` is a full capture.
///
/// ```no_run
/// # use tililix_engine::readers::frame::{Frame, FrameInputs, ViewRequest};
/// # fn capture(frame: &mut Frame, inputs: FrameInputs<'_>) {
/// let pending = frame.begin(inputs, ViewRequest::follow(24)).unwrap();
/// drop(pending);
/// let _ = frame.generation();
/// # }
/// ```
///
/// The frame stays borrowed while a `Pending` is alive, so no half-written row can be read:
///
/// ```compile_fail
/// # use tililix_engine::readers::frame::{Frame, FrameInputs, ViewRequest};
/// # fn capture(frame: &mut Frame, inputs: FrameInputs<'_>) {
/// let pending = frame.begin(inputs, ViewRequest::follow(24)).unwrap();
/// let _ = frame.generation();
/// drop(pending);
/// # }
/// ```
#[must_use = "a capture is ended by `complete`; dropping it makes the next capture a full one"]
pub struct Pending<'f> {
    frame: &'f mut Frame,
}
