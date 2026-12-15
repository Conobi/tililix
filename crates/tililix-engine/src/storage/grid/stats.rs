//! Per-operation counters the performance and bound checks read.

/// Incremental counters of one grid (the screen set adds the tables'); reset by the caller.
/// Fields owned by later plans stay 0 until those plans land.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct Stats {
    /// Rows stamped by a mutator (including each fresh row a scroll makes).
    pub rows_stamped: u64,
    /// Cells written by band copies and non-default fills.
    pub cells_copied: u64,
    /// Cells shifted inside a row by ICH or DCH.
    pub cells_moved: u64,
    /// Frozen blocks decoded.
    pub blocks_decoded: u64,
    /// Blocks compressed.
    pub blocks_compressed: u64,
    /// Table chunks cloned because a snapshot held them.
    pub chunks_cloned: u64,
    /// View chunks copied by a publish.
    pub chunks_copied: u64,
    /// Bytes scanned for widths.
    pub width_bytes_scanned: u64,
    /// Anchors touched by a scroll.
    pub anchors_touched: u64,
    /// Rows frozen inline by backpressure.
    pub rows_frozen_inline: u64,
    /// Style sweeps run.
    pub sweeps: u64,
    /// Pending rows dropped because the ring was full and nothing could freeze them yet.
    pub pending_dropped: u64,
}

impl Stats {
    /// Adds `other`'s counters to `self`'s.
    pub(crate) fn add(&mut self, other: &Stats) {
        self.rows_stamped = self.rows_stamped.saturating_add(other.rows_stamped);
        self.cells_copied = self.cells_copied.saturating_add(other.cells_copied);
        self.cells_moved = self.cells_moved.saturating_add(other.cells_moved);
        self.blocks_decoded = self.blocks_decoded.saturating_add(other.blocks_decoded);
        self.blocks_compressed = self
            .blocks_compressed
            .saturating_add(other.blocks_compressed);
        self.chunks_cloned = self.chunks_cloned.saturating_add(other.chunks_cloned);
        self.chunks_copied = self.chunks_copied.saturating_add(other.chunks_copied);
        self.width_bytes_scanned = self
            .width_bytes_scanned
            .saturating_add(other.width_bytes_scanned);
        self.anchors_touched = self.anchors_touched.saturating_add(other.anchors_touched);
        self.rows_frozen_inline = self
            .rows_frozen_inline
            .saturating_add(other.rows_frozen_inline);
        self.sweeps = self.sweeps.saturating_add(other.sweeps);
        self.pending_dropped = self.pending_dropped.saturating_add(other.pending_dropped);
    }
}
