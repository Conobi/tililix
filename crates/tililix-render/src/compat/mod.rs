//! The renderer's view of an engine pane: the cell types it draws and the resolution of engine
//! cells into them, so the frame code keeps reading cells shaped as before.

mod cell;
pub mod grid;
pub mod resolve;
#[doc(hidden)]
pub mod testing;
mod view;

pub use cell::{
    Cell, CellAttributes, CellFlags, Color, CursorShape, CursorSnapshot, ResolvedCell, SearchRun,
    SnapshotModes, Underline,
};
pub use grid::ResolvedGrid;
pub use resolve::resolve_cell;
pub use view::Snapshot;

/// Most cells (rows x columns) the compat view resolves; a larger frame stays empty.
pub const COMPAT_FRAME_MAX_CELLS: usize = 2 << 20;
