//! History policy and the published, lock-free view of sealed blocks.

pub mod budget;
pub(crate) mod held;
pub mod list;
pub mod prune;
pub mod view;

pub use budget::{BudgetError, HistoryBudget, HistoryMode};
pub use held::MAX_LIVE_SNAPSHOTS;
pub use list::{BlockList, Entry};
pub use prune::{prune_plan, PruneCaps, PrunePlan};
pub use view::{CacheStats, HistorySnapshot, HistoryView, ReadError};

use crate::storage::ids::LineId;

/// A shared counter of scrollback clears (ED 3, RIS, history off); a prune does not move it.
/// Readers keep a handle and compare it to the value they cached against.
#[derive(Clone, Debug)]
pub struct ClearEpoch(pub(crate) crate::sync::Arc<crate::sync::atomic::AtomicU64>);

impl ClearEpoch {
    /// The number of clears so far.
    pub fn current(&self) -> u64 {
        self.0.load(crate::sync::atomic::Ordering::Acquire)
    }
}

/// A read-only summary of one screen's history, for hosts and tests.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HistoryState {
    /// The mode in force.
    pub mode: HistoryMode,
    /// The oldest stored line.
    pub first_line: LineId,
    /// One past the newest stored line.
    pub frozen_end: LineId,
    /// One past the last sealed line: the part snapshots can read.
    pub sealed_end: LineId,
    /// Stored lines (`frozen_end - first_line`).
    pub lines: u64,
    /// Bytes of sealed blocks.
    pub stored_bytes: u64,
    /// Bumps on ED3, RIS and history off.
    pub clear_epoch: u64,
    /// Bumps when stored lines retreat or are cut.
    pub tail_epoch: u64,
    /// Notices were dropped since the last `take_notices`.
    pub notices_overflowed: bool,
    /// Lines of regions not yet sealed (always 0 until regions exist).
    pub unsealed_region_lines: u64,
}
