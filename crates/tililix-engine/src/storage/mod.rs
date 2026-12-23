//! Cells, styles, grids, scroll and erase, frozen scrollback blocks, history, resize and anchors.

/// Adds to a work counter under test or the `work-counters` feature; expands to nothing otherwise.
#[cfg(any(test, feature = "work-counters"))]
macro_rules! work_add {
    ($field:ident, $n:expr) => {
        $crate::storage::work::add(|w| &mut w.$field, $n)
    };
}
/// Adds to a work counter under test or the `work-counters` feature; expands to nothing otherwise.
#[cfg(not(any(test, feature = "work-counters")))]
macro_rules! work_add {
    ($field:ident, $n:expr) => {};
}

pub mod anchor;
pub mod batch;
pub mod block;
pub mod budget;
pub mod cell;
pub mod codec;
#[cfg(any(test, feature = "harness"))]
#[doc(hidden)]
pub mod digest;
pub mod freeze;
pub mod grid;
mod hash;
pub mod history;
pub mod ids;
pub mod kernels;
pub mod line_api;
pub mod notice;
pub mod resize;
pub mod screen;
pub mod screen_key;
pub mod stamp;
pub mod style;
pub mod tables;
pub mod usage;
pub mod view;
#[cfg(any(test, feature = "work-counters"))]
pub mod work;
pub mod wrap;

pub use anchor::{
    AboveScan, Anchor, AnchorError, AnchorEvent, AnchorPolicy, AnchorQuota, AnchorState,
    DropReason, HOST_ANCHORS, MAX_ANCHORS, ROWS_ABOVE_CAP,
};
pub use budget::{
    cluster_fits, ClusterBudget, LinkBudget, StyleBudget, TableBudgets, MAX_CLUSTER_BYTES,
    MAX_CLUSTER_SCALARS,
};
pub use cell::{Cell, CellFlags, Content, Semantic, Wide};
pub use codec::{BlockCodec, CodecError, Lz4Safe};
pub use freeze::{FreezeLimits, FreezeReport, Frozen, FrozenLine};
pub use grid::{
    CellAttrs, ExtendResult, Fill, FillKind, Flag, FlagEffect, Grid, GridFault, HeadFill, LiveRow,
    MixedRun, NarrowRun, NoRoom, Op, PutOutcome, Region, RowFlags, RowPrompt, Size, SizeError,
    Stale, Stats, Width, MAX_GRID_CELLS,
};
pub use history::{
    BudgetError, ClearEpoch, HistoryBudget, HistoryMode, HistorySnapshot, HistoryState,
    HistoryView, ReadError,
};
pub use ids::{Gen, LineId, Pos, RowKey, RowUid};
pub use line_api::{
    scan_block_calls, state_of_calls, BlockCache, BlockSpan, LineBounds, LineCell, LineCellRel,
    LineRead, LineResume, LineSource, LineWindow, LocateLimits, LocateResume, Located, ReadLimits,
    RowCount, RowGuess, RowIndex, RowRef, RowSpan, Rows, ScreenLines, SealedRows, WidthProgress,
    WidthStep, DEFAULT_CACHE_BYTES, MAX_READ_BYTES, MIN_CACHE_BYTES, REFINE_MAX_BYTES,
};
pub use notice::{EventFlags, Notice, NoticeKind, NoticeQueue, NoticeRegion, NOTICE_QUEUE_MAX};
pub use resize::{
    cells_of_line, choose_window, place_cells, CursorTrack, PlacedRow, PromptRedraw, ResizeError,
    ResizeOpts, ResizeReport, TruncateReport, Window, TRUNCATE_MAX_BYTES, TRUNCATE_MAX_LINES,
};
pub use screen::{Screen, ScreenSet, ScrollReport};
pub use screen_key::ScreenKey;
pub use stamp::{changed_since, UNSEEN};
pub use style::{nearest_palette, Attrs, Color, LinkId, Style, StyleId, StylePen, Underline};
pub use tables::{
    LinkRef, Marks, SkipReason, SweepOutcome, SweepReport, TableSnapshot, TableUsage, Tables,
};
pub use usage::MemoryUsage;
pub use view::{HeldRow, RowSink, ViewPlan, ViewTop};
