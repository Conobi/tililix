//! Anchors: positions storage keeps on the same text while rows scroll, freeze, thaw, reflow,
//! prune and clear. Storage owns where an anchor is; consumers keep the handle only.

mod above;
mod registry;
mod remap;
mod screen;

/// Bytes one anchor is charged in the memory usage (a charge, not a measurement).
pub(crate) const ANCHOR_BYTES: u64 = 64;

pub(crate) use above::TailRows;
pub use above::{AboveScan, ROWS_ABOVE_CAP};
pub use registry::{AnchorQuota, HOST_ANCHORS, MAX_ANCHORS};
pub(crate) use registry::{Place, Registry, RowMove};
pub(crate) use remap::Landing;

/// A handle to a tracked position: a slot and the slot's generation, so a handle that outlived
/// its anchor never resolves to another one.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Anchor {
    slot: u32,
    generation: u32,
}

impl Anchor {
    /// A handle value. Real handles come from `Screen::track`; fakes and tests forge them, and a
    /// forged one can only name an entry that really exists.
    #[doc(hidden)]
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
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DropReason {
    /// A prune, or rows leaving the top of a screen that keeps no history.
    Pruned,
    /// ED 3, RIS, history switched off, or the budget lowered below the anchor.
    Cleared,
    /// IL, DL, a region scroll or a truncate removed the row.
    Discarded,
    /// The handle is not (or no longer) in the registry.
    Stale,
    /// A history region was replaced or evicted (regions only).
    RegionChanged,
}

/// What an anchor does when its row goes away under it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AnchorPolicy {
    /// Drop it and report the reason.
    DropOnChange,
    /// Move it to the nearest surviving place and report `Clamped`.
    ClampOnChange,
}

/// Where an anchor is now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AnchorState {
    /// On its text.
    At(crate::storage::ids::Pos),
    /// Moved to the nearest surviving place after its row went away.
    Clamped(crate::storage::ids::Pos),
    /// Gone; the slot stays until `untrack`.
    Dropped(DropReason),
}

/// Why `track` refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum AnchorError {
    /// The registry (or the host's reserved part) is full.
    Full,
    /// The line is below the oldest kept one.
    AlreadyPruned,
}

/// An anchor whose state changed, as storage reports it; the latest state wins per anchor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AnchorEvent {
    /// The anchor.
    pub anchor: Anchor,
    /// Its new state.
    pub state: AnchorState,
}
