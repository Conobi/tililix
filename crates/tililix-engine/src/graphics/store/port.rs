//! The slice of a screen that graphics needs, and the anchor types it speaks.
//!
//! Until storage's anchors exist these stand-ins have their shapes (an `Anchor` is a slot and
//! a generation, a dropped anchor carries a reason), and only `graphics` names them: swapping
//! them for storage's is one `pub use`.

use std::ops::Range;

use crate::storage::{Pos, Region, ScrollReport, Size};

/// A tracked position in a screen's lines; storage owns where it points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Anchor {
    slot: u32,
    generation: u32,
}

impl Anchor {
    /// An anchor value; only a screen implementation makes them.
    pub const fn new(slot: u32, generation: u32) -> Anchor {
        Anchor { slot, generation }
    }

    /// The slot number.
    pub const fn slot(self) -> u32 {
        self.slot
    }

    /// The generation of the slot.
    pub const fn generation(self) -> u32 {
        self.generation
    }
}

/// Why storage dropped an anchor; Kitty treats every reason alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // the variant names are storage's reasons
pub enum DropReason {
    Pruned,
    Cleared,
    Discarded,
    Stale,
    RegionChanged,
}

/// What an anchor does when its line changes under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // the variant names are the policies
pub enum AnchorPolicy {
    DropOnChange,
    ClampOnChange,
}

/// Where an anchor is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // the variant names are the states
pub enum AnchorState {
    At(Pos),
    Clamped(Pos),
    Dropped(DropReason),
}

/// Why `track` refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // the variant names are the reasons
pub enum AnchorError {
    Full,
    AlreadyPruned,
}

/// An anchor whose state changed, as storage reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnchorEvent {
    /// The anchor.
    pub anchor: Anchor,
    /// Its new state.
    pub state: AnchorState,
}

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
