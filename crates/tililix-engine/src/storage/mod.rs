//! Cells, styles, grids, scroll and erase, frozen scrollback blocks, history, resize and anchors.

pub mod block;
pub mod budget;
pub mod cell;
pub mod codec;
pub mod freeze;
pub mod grid;
mod hash;
pub mod history;
pub mod ids;
pub mod kernels;
pub mod notice;
pub mod resize;
pub mod screen;
pub mod screen_key;
pub mod stamp;
pub mod style;
pub mod tables;
pub mod usage;
pub mod wrap;

pub use budget::{
    cluster_fits, ClusterBudget, LinkBudget, StyleBudget, TableBudgets, MAX_CLUSTER_BYTES,
    MAX_CLUSTER_SCALARS,
};
pub use cell::{Cell, CellFlags, Content, Semantic, Wide};
pub use codec::{BlockCodec, CodecError, Lz4Safe};
pub use freeze::{FreezeLimits, FreezeReport, Frozen, FrozenLine};
pub use grid::{
    CellAttrs, ExtendResult, Fill, FillKind, Grid, GridFault, LiveRow, NoRoom, PutOutcome, Region,
    RowFlags, RowPrompt, Size, SizeError, Stats, MAX_GRID_CELLS,
};
pub use history::{
    BudgetError, HistoryBudget, HistoryMode, HistorySnapshot, HistoryState, HistoryView, ReadError,
};
pub use ids::{Gen, LineId, Pos, RowKey, RowUid};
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
