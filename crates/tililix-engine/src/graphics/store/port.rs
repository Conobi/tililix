//! The slice of a screen that graphics needs. The anchor types are storage's; `ScreenPort` is
//! what graphics asks of a screen.

use std::ops::Range;

pub use crate::storage::{Anchor, AnchorError, AnchorEvent, AnchorPolicy, AnchorState, DropReason};
use crate::storage::{Pos, Region, ScrollReport, Size};

/// Where an eviction hands back the anchors of the placements it removes.
pub trait AnchorSink {
    /// Forgets `a`; a dropped anchor stays registered until this is called.
    fn untrack(&mut self, a: Anchor);
}

/// The slice of the screen graphics needs; the facade builds it on the stack over its
/// terminal and screen. Object safe.
pub trait ScreenPort: AnchorSink {
    /// Rows and columns.
    fn size(&self) -> Size;
    /// Cell size in pixels; `(0, 0)` while unknown.
    fn cell_px(&self) -> (u32, u32);
    /// The cursor's row and column.
    fn cursor(&self) -> (u16, u16);
    /// Storage position of the cursor cell.
    fn cursor_pos(&self) -> Pos;
    /// Moves the cursor.
    fn set_cursor(&mut self, row: u16, col: u16);
    /// The scroll region in force.
    fn region(&self) -> Region;
    /// One line feed with regions respected; storage only, no graphics hooks.
    fn index(&mut self) -> ScrollReport;
    /// Tracks `pos`.
    fn track(&mut self, pos: Pos, policy: AnchorPolicy) -> Result<Anchor, AnchorError>;
    /// Where `a` is now.
    fn anchor_pos(&mut self, a: Anchor) -> AnchorState;
    /// Moves `a` to `pos` (after a region scroll).
    fn retarget(&mut self, a: Anchor, pos: Pos);
    /// Anchors on the live rows, in row order.
    fn anchors_in_rows(&mut self, rows: Range<u16>) -> Vec<(Anchor, Pos)>;
    /// How many rows above the first live row `a` sits: 0 on a live row, `None` once dropped.
    fn rows_above_live(&mut self, a: Anchor) -> Option<u32>;
    /// Storage position of a live cell.
    fn pos_of_cell(&mut self, row: u16, col: u16) -> Pos;
}

/// A screen port as the anchor sink eviction needs (trait upcasting, stable since Rust 1.86;
/// the project is on 1.95; `ScreenPort: AnchorSink` is object safe).
pub(crate) fn sink(scr: &mut dyn ScreenPort) -> &mut dyn AnchorSink {
    scr
}
