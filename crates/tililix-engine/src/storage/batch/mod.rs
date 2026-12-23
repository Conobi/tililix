//! Work the host schedules after output: `maintain`, its budget and its report.

mod maintain;

use crate::storage::block::INLINE_COMPRESS_BYTES;

/// Ceiling of the width scan one `maintain` may do under the lock: one block's text, about 2 ms.
/// Each call decodes the block it resumes and walks the block list from the oldest, so a smaller
/// step pays that fixed cost for too little scanning: at 16 KiB a 1.5 GB journal flood needed
/// 34 000 steps, minutes of idle timer fires, before the view could move.
pub const INLINE_WIDTH_SCAN_BYTES: usize = 1 << 20;
/// Closed payload at which an idle or busy `maintain` seals the tail.
pub const MAINTAIN_SEAL_BYTES: usize = 32 << 10;
/// Staged lines one idle `maintain` encodes.
pub const IDLE_FLUSH_LINES: usize = 4_096;

/// Bit set of work still waiting after a `maintain`.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct WorkRemaining(u8);

impl WorkRemaining {
    /// Nothing waits.
    pub const NONE: WorkRemaining = WorkRemaining(0);
    /// Width progress is unfinished (set by the readers).
    pub const WIDTHS: WorkRemaining = WorkRemaining(1);
    /// Raw blocks wait for compression.
    pub const COMPRESS: WorkRemaining = WorkRemaining(2);
    /// A tail waits to be sealed (set by regions).
    pub const SEAL: WorkRemaining = WorkRemaining(4);
    /// Staged lines wait to be encoded.
    pub const STAGE: WorkRemaining = WorkRemaining(8);

    /// The union.
    #[must_use]
    pub const fn with(self, other: WorkRemaining) -> WorkRemaining {
        WorkRemaining(self.0 | other.0)
    }

    /// Whether every bit of `other` is set.
    pub const fn contains(self, other: WorkRemaining) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether no bit is set: the host stops its timer.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// What the host grants one `maintain`; each size is `min(requested, ceiling)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MaintainBudget {
    /// Bytes fed since the previous call: zero means idle.
    pub fed_bytes: u32,
    /// Bytes of raw blocks to compress when idle: at least one block, which can hold 1 MiB and take 2 ms; 0
    /// compresses none, for a caller that only wants rows sealed.
    pub compress_bytes: u32,
    /// Bytes of width scan; 0 skips the scan, and `WIDTHS` is then never reported.
    pub width_scan_bytes: u32,
}

impl MaintainBudget {
    /// An idle call with the default budgets (compress 256 KiB, width scan 1 MiB).
    pub const IDLE: MaintainBudget = MaintainBudget {
        fed_bytes: 0,
        compress_bytes: 256 << 10,
        width_scan_bytes: 1 << 20,
    };

    /// Compression budget after the ceiling.
    pub fn effective_compress(&self) -> usize {
        usize::try_from(self.compress_bytes)
            .unwrap_or(usize::MAX)
            .min(INLINE_COMPRESS_BYTES)
    }

    /// Width scan budget after the ceiling.
    pub fn effective_width_scan(&self) -> usize {
        usize::try_from(self.width_scan_bytes)
            .unwrap_or(usize::MAX)
            .min(INLINE_WIDTH_SCAN_BYTES)
    }
}

/// What one `maintain` did and what still waits.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct MaintainReport {
    /// Work waiting: the host calls again on a short timer while this is not empty.
    pub work_remaining: WorkRemaining,
    /// Pending rows frozen.
    pub rows_frozen: usize,
    /// Staged lines encoded.
    pub lines_encoded: usize,
    /// Blocks compressed.
    pub blocks_compressed: u64,
    /// Payload bytes of the blocks compressed.
    pub bytes_compressed: u64,
    /// Blocks sealed.
    pub blocks_sealed: u64,
}
