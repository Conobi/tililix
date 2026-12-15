//! The memory and work counters one screen set reports to its host.

use super::tables::TableUsage;

/// Incremental counters, never a walk. This plan fills the table figures; the grid, history, region
/// and anchor plans fill the rest through the same struct.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct MemoryUsage {
    /// Bytes of the live grid cells, primary then alternate.
    pub live_grid_bytes: [u64; 2],
    /// Live styles, the default included.
    pub style_entries: u64,
    /// Issued cluster entries.
    pub cluster_entries: u64,
    /// Bytes of live cluster text.
    pub cluster_bytes: u64,
    /// Issued link entries.
    pub link_entries: u64,
    /// Clusters refused for budget.
    pub cluster_degraded: u64,
    /// Styles that degraded.
    pub style_degraded: u64,
    /// Links refused for budget.
    pub link_degraded: u64,
    /// Sweeps run.
    pub sweeps: u64,
    /// Rows waiting in the pending ring.
    pub pending_rows: u64,
    /// Bytes of the pending ring.
    pub pending_bytes: u64,
    /// Bytes of the open tail.
    pub open_tail_bytes: u64,
    /// Sealed blocks.
    pub sealed_blocks: u64,
    /// Sealed blocks still uncompressed.
    pub raw_blocks: u64,
    /// Bytes of those blocks.
    pub raw_bytes: u64,
    /// Bytes of history counted against the stored cap.
    pub stored_bytes: u64,
    /// Bytes of history text before compression.
    pub raw_text_bytes: u64,
    /// Frozen lines kept.
    pub lines: u64,
    /// Raw number of the oldest kept line id.
    pub first_line: u64,
    /// Bytes of blocks only snapshots keep alive.
    pub snapshot_held_bytes: u64,
    /// Snapshots revoked by the held-memory cap.
    pub snapshots_revoked: u64,
    /// Bytes of replaced table chunks that live snapshots pin.
    pub table_pinned_bytes: u64,
    /// Blocks that failed to decode and were quarantined.
    pub corrupt_blocks: u64,
    /// Line ids reserved by history regions.
    pub ids_reserved: u64,
    /// Bytes appended to region tails.
    pub region_bytes_appended: u64,
    /// Bytes rebuilt by region edits.
    pub region_bytes_rebuilt: u64,
    /// Rebuild credit available to region edits.
    pub region_credit: u64,
    /// Open history regions.
    pub regions_open: u64,
    /// Open and closed history regions.
    pub regions_total: u64,
    /// Lines held by history regions.
    pub regions_total_lines: u64,
    /// Tracked anchors.
    pub anchors: u64,
}

impl MemoryUsage {
    /// Copies the table counters in.
    pub fn set_tables(&mut self, tables: &TableUsage) {
        self.style_entries = u64::from(tables.style_entries);
        self.cluster_entries = u64::from(tables.cluster_entries);
        self.cluster_bytes = tables.cluster_bytes;
        self.link_entries = u64::from(tables.link_entries);
        self.style_degraded = tables.style_degraded;
        self.cluster_degraded = tables.cluster_degraded;
        self.link_degraded = tables.link_degraded;
        self.sweeps = tables.sweeps;
        self.table_pinned_bytes = tables.table_pinned_bytes;
    }
}
