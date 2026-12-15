//! Cells, styles, grids, scroll and erase, frozen scrollback blocks, history, resize and anchors.

pub mod budget;
pub mod cell;
mod hash;
pub mod ids;
pub mod kernels;
pub mod screen_key;
pub mod style;
// `crate::sync` re-exports the std types the lint list bans; the tables only use the re-exports.
#[allow(clippy::disallowed_types)]
pub mod tables;
pub mod usage;

pub use budget::{
    cluster_fits, ClusterBudget, LinkBudget, StyleBudget, TableBudgets, MAX_CLUSTER_BYTES,
    MAX_CLUSTER_SCALARS,
};
pub use cell::{Cell, CellFlags, Content, Semantic, Wide};
pub use ids::{Gen, LineId, Pos, RowKey, RowUid};
pub use screen_key::ScreenKey;
pub use style::{nearest_palette, Attrs, Color, LinkId, Style, StyleId, StylePen, Underline};
pub use tables::{
    LinkRef, Marks, SkipReason, SweepOutcome, SweepReport, TableSnapshot, TableUsage, Tables,
};
pub use usage::MemoryUsage;
