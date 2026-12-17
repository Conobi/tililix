//! Viewport reads: the rows a frame shows when it is scrolled into history, the numbers a
//! scrollbar needs, and hit tests that run on a frame without the terminal lock.

mod capture;
mod hit;
mod locals;
mod numbers;
mod rows;
mod tail;

/// Where a position falls relative to a frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// Before the first row the frame shows.
    Above,
    /// After the last row the frame shows.
    Below,
    /// In the cell at this frame row and column.
    At {
        /// Frame row.
        row: usize,
        /// Frame column.
        col: usize,
    },
    /// Between two rows of the frame whose lines it does not hold (a skipped block).
    Gap,
}

/// Frame (row, column) of the first and last cell, both inclusive, in reading order.
pub type SelectionSpan = ((usize, usize), (usize, usize));

/// Same shape as [`SelectionSpan`], for a span of any origin.
pub type CellSpan = SelectionSpan;

pub use locals::{FrameLocals, LOCAL_CLUSTER_BYTES_MAX, LOCAL_LINKS_MAX, LOCAL_LINK_BYTES_MAX};
pub(crate) use numbers::live_row_of;
pub use numbers::Viewport;
pub use rows::{Built, Counts, FrameRows};
pub use tail::{TailCount, TailStep, TAIL_LINES_MAX, TAIL_STEP_CELLS, TAIL_STEP_LINES};

use self::numbers::NumbersState;
use crate::readers::frame::CursorView;
use crate::storage::{
    BlockCache, HeldRow, Pos, RowKey, RowUid, ScreenKey, ViewPlan, DEFAULT_CACHE_BYTES,
};

/// Which kind of window the frame holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Mode {
    /// The live grid at the engine's size.
    #[default]
    Live,
    /// A window of this many rows scrolled by an anchor.
    At(u16),
}

/// What a viewport capture depends on: equal keys and a sealed-only window give equal rows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ViewKey {
    /// The anchor's resolved place; `None` when it is dropped and the view follows.
    pub(crate) top: Option<Pos>,
    pub(crate) window: u16,
    pub(crate) width: u16,
    pub(crate) first_line: u64,
    pub(crate) sealed_end: u64,
    pub(crate) tail_epoch: u64,
    pub(crate) clear_epoch: u64,
    pub(crate) layout_gen: u64,
    pub(crate) screen: ScreenKey,
}

/// The viewport half of a frame: the plan between `begin` and `complete`, the ids of frozen
/// rows, the block cache and what the last fill depended on.
pub(crate) struct ViewState {
    /// Ids of the frozen rows of the last fill.
    pub(crate) locals: FrameLocals,
    /// Blocks decoded by the fills of this frame; empty until a viewport read uses it.
    pub(crate) cache: BlockCache,
    pub(crate) mode: Mode,
    pub(crate) plan: Option<ViewPlan>,
    pub(crate) held: Vec<HeldRow>,
    pub(crate) key: Option<ViewKey>,
    pub(crate) sealed_only: bool,
    pub(crate) clear_epoch: u64,
    /// The cursor as the engine reported it at `begin`, placed by `complete`.
    pub(crate) cursor: CursorView,
    pub(crate) cursor_uid: Option<RowUid>,
    pub(crate) window: u16,
    /// The anchor's place at `begin`; `None` for a live view or a dropped anchor.
    pub(crate) top_pos: Option<Pos>,
    pub(crate) numbers: NumbersState,
    /// The key the frame's rows were filled for; `None` while they are not trusted.
    pub(crate) rows_key: Option<ViewKey>,
    /// This capture's key equals `rows_key`: the held rows are the rows it shows.
    pub(crate) rows_match: bool,
    /// Frame rows that carry a key, in order, for hit tests; rebuilt when the generation moved.
    pub(crate) keyed: Vec<u16>,
    pub(crate) keyed_generation: Option<u64>,
    /// Every row is keyed (a live frame): `keyed` is not kept.
    pub(crate) keyed_all: bool,
    /// Scratch: one key per live row, for placing Kitty images in a scrolled view.
    pub(crate) live_keys: Vec<RowKey>,
    /// A read error the next fill reports after it ran (tests of the failure rows).
    pub(crate) fault: Option<crate::storage::ReadError>,
}

impl Default for ViewState {
    fn default() -> ViewState {
        ViewState {
            locals: FrameLocals::default(),
            cache: BlockCache::new(DEFAULT_CACHE_BYTES),
            mode: Mode::Live,
            plan: None,
            held: Vec::new(),
            key: None,
            sealed_only: false,
            clear_epoch: 0,
            cursor: CursorView::default(),
            cursor_uid: None,
            window: 0,
            top_pos: None,
            numbers: NumbersState::default(),
            rows_key: None,
            rows_match: false,
            keyed: Vec::new(),
            keyed_generation: None,
            keyed_all: false,
            live_keys: Vec::new(),
            fault: None,
        }
    }
}

impl ViewState {
    /// Drops everything a hidden pane need not keep.
    pub(crate) fn release(&mut self) {
        *self = ViewState::default();
    }

    /// The screen's history was cleared: nothing read before it may be shown or reused.
    #[inline(never)]
    pub(crate) fn on_clear(&mut self, epoch: u64) {
        self.cache.clear();
        self.plan = None;
        self.key = None;
        self.rows_key = None;
        self.sealed_only = false;
        self.clear_epoch = epoch;
    }

    /// Bytes the viewport half holds.
    pub(crate) fn bytes(&self) -> usize {
        let cache = usize::try_from(self.cache.bytes()).unwrap_or(usize::MAX);
        self.locals.bytes().saturating_add(cache).saturating_add(
            self.held
                .capacity()
                .saturating_mul(std::mem::size_of::<HeldRow>()),
        )
    }
}
