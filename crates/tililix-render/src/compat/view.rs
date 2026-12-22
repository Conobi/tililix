//! The view the renderer takes: the engine's frame, the resolved grid over it, and what the
//! widget adds (selection, search) outside the frame's generation.

use std::sync::Arc;

use tililix_engine::engine::Colours;
use tililix_engine::graphics::resolve::KittyFrame;
use tililix_engine::parser::CursorShape as EngineShape;
use tililix_engine::readers::frame::{CaptureReport, Frame, RowId};
use tililix_engine::readers::search::SearchCells;
use tililix_engine::readers::view::{SelectionSpan, Viewport};
use tililix_engine::storage::ScreenKey;

use super::{
    CursorShape, CursorSnapshot, ResolvedGrid, SearchRun, SnapshotModes, COMPAT_FRAME_MAX_CELLS,
};

/// One pane's frame and everything the renderer reads of it. The widget captures into
/// [`Snapshot::frame_mut`] and calls [`Snapshot::finish`] once per capture.
pub struct Snapshot {
    frame: Frame,
    grid: ResolvedGrid,
    cursor: Option<CursorSnapshot>,
    modes: SnapshotModes,
    row_ids: Vec<[u64; 2]>,
    selection: Option<SelectionSpan>,
    search: Option<SearchCells>,
    test_runs: Option<Vec<SearchRun>>,
    needs_retry: bool,
}

impl Default for Snapshot {
    fn default() -> Self {
        Snapshot::new()
    }
}

/// A frame row's identity as two words, injective: a live row's uid, a history row's line and
/// start offset, `[0, 0]` for none. Ids stay far below 2^62, so the tag fits in the low bits.
fn encode(id: RowId) -> [u64; 2] {
    match id {
        RowId::None => [0, 0],
        RowId::Live(uid) => [uid.get().wrapping_shl(2) | 1, 0],
        RowId::Frozen(key) => [key.line.get().wrapping_shl(2) | 2, u64::from(key.start)],
    }
}

impl Snapshot {
    /// An empty view: no rows, no cursor, generation 0.
    pub fn new() -> Self {
        Snapshot {
            frame: Frame::with_cell_cap(COMPAT_FRAME_MAX_CELLS),
            grid: ResolvedGrid::default(),
            cursor: None,
            modes: SnapshotModes::default(),
            row_ids: Vec::new(),
            selection: None,
            search: None,
            test_runs: None,
            needs_retry: false,
        }
    }

    /// Folds in the capture the widget just completed: resolves the changed rows and refreshes
    /// the cursor, the modes and the row ids. Nothing else reads the frame's side state.
    pub fn finish(&mut self, report: &CaptureReport) {
        self.grid.update(&self.frame);
        self.needs_retry = report.needs_retry;
        let cell = self.frame.cursor();
        self.cursor = cell.map(|c| CursorSnapshot {
            row: c.row,
            col: c.col,
            shape: match c.shape {
                EngineShape::Block => CursorShape::Block,
                EngineShape::Underline => CursorShape::Underline,
                EngineShape::Bar => CursorShape::Bar,
            },
            visible: c.visible,
            blinking: c.blinking,
        });
        let m = self.frame.modes();
        self.modes = SnapshotModes {
            reverse_video: m.reverse_video,
            mouse_tracking: m.mouse_tracking,
            alt_screen: m.alt_screen,
            cursor_pending_wrap: cell.is_some_and(|c| c.pending_wrap),
        };
        if report.changed || self.row_ids.len() != self.frame.rows() {
            self.row_ids.clear();
            self.row_ids
                .extend(self.frame.row_ids().iter().map(|id| encode(*id)));
        }
    }

    /// The last capture left rows unread: ask for another frame.
    pub fn needs_retry(&self) -> bool {
        self.needs_retry
    }

    /// The frame, for hit-testing, links, search and the widget's own reads.
    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    /// The frame to capture into; call [`Snapshot::finish`] after `Pending::complete`.
    pub fn frame_mut(&mut self) -> &mut Frame {
        &mut self.frame
    }

    /// The resolved cells: `row(r)`, `cell(r, c)`, `rows()`, `cols()`.
    pub fn screen(&self) -> &ResolvedGrid {
        &self.grid
    }

    /// Rows resolved; 0 until the first capture.
    pub fn rows(&self) -> usize {
        self.grid.rows()
    }

    /// Columns of every row.
    pub fn cols(&self) -> usize {
        self.grid.cols()
    }

    /// The scrollbar numbers of the last capture.
    pub fn viewport(&self) -> Viewport {
        self.frame.viewport()
    }

    /// The cursor when it is inside the frame.
    pub fn cursor(&self) -> Option<CursorSnapshot> {
        self.cursor
    }

    /// The colours in force at the last capture; the engine's, not resolved again.
    pub fn colors(&self) -> &Colours {
        self.frame.colours()
    }

    /// Modes the renderer and the pointer read.
    pub fn modes(&self) -> SnapshotModes {
        self.modes
    }

    /// The Kitty draw list of the last capture.
    pub fn kitty(&self) -> &Arc<KittyFrame> {
        self.frame.kitty()
    }

    /// Counts changed Kitty lists; the tick scheduler's change key.
    pub fn kitty_generation(&self) -> u64 {
        self.frame.kitty().generation
    }

    /// Bumped by every capture that changed anything drawable; selection and search do not move
    /// it, and a viewport-only change does not either (the frame key reads the viewport).
    pub fn generation(&self) -> u64 {
        self.frame.generation()
    }

    /// Rows whose content changed after `seen`: what a renderer that drew at `seen` redraws.
    pub fn rows_changed_since(&self, seen: u64) -> impl Iterator<Item = usize> + '_ {
        self.frame.rows_changed_since(seen)
    }

    /// Identity of every row, two words each; equal ids mean the same row. `[0, 0]` is none.
    pub fn row_ids(&self) -> &[[u64; 2]] {
        &self.row_ids
    }

    /// The screen the last capture read.
    pub fn screen_key(&self) -> ScreenKey {
        self.frame.screen_key()
    }

    /// Sets the visible selection, in frame rows; it never moves the generation.
    pub fn set_selection(&mut self, selection: Option<SelectionSpan>) {
        self.selection = selection;
    }

    /// The selection as set.
    pub fn visible_selection(&self) -> Option<SelectionSpan> {
        self.selection
    }

    /// Sets the search runs built for a frame generation; stale ones draw nothing.
    pub fn set_search(&mut self, search: Option<SearchCells>) {
        self.search = search;
    }

    /// The search runs as set.
    pub fn search(&self) -> Option<&SearchCells> {
        self.search.as_ref()
    }

    /// Tests: replaces the runs `visible_search` returns.
    #[doc(hidden)]
    pub fn set_search_runs_for_test(&mut self, runs: Vec<SearchRun>) {
        self.test_runs = Some(runs);
    }

    /// The highlights as frame runs: the selected match first so a run limit never drops it,
    /// then the plain matches. Empty when the search was built for another frame.
    pub fn visible_search(&self) -> Vec<SearchRun> {
        if let Some(runs) = &self.test_runs {
            return runs.clone();
        }
        let Some(cells) = self
            .search
            .as_ref()
            .filter(|c| c.generation == self.frame.generation())
        else {
            return Vec::new();
        };
        let run = |r: &tililix_engine::readers::search::SearchRun, selected| SearchRun {
            row: r.row,
            first: r.first,
            last: r.last,
            selected,
        };
        cells
            .selected
            .iter()
            .map(|r| run(r, true))
            .chain(cells.matches.iter().map(|r| run(r, false)))
            .collect()
    }

    /// Drops the rows and resolved text of a hidden pane; the next capture is full.
    pub fn release_memory(&mut self) {
        self.frame.release();
        self.grid.release();
        self.row_ids = Vec::new();
        self.cursor = None;
    }
}
