//! Typed budgets of the shared tables and the cluster and link limits they enforce.

/// Scalars in one cluster: the base plus up to 64 marks (Ghostty's `grapheme_max_len`).
pub const MAX_CLUSTER_SCALARS: usize = 65;
/// Bytes in one cluster: 65 scalars of at most 4 bytes.
pub const MAX_CLUSTER_BYTES: usize = 260;
/// Longest hyperlink URI that is stored.
pub const MAX_URI_BYTES: usize = 2083;
/// Longest hyperlink id that is stored.
pub const MAX_LINK_ID_BYTES: usize = 256;

const STYLE_IDS_MIN: u32 = 2;
const STYLE_IDS_MAX: u32 = 65_536;
const ENTRIES_CEILING: u32 = 0x4000_0000;
const MIN_CLUSTER_BYTES: u32 = 260;
const MIN_LINK_BYTES: u32 = 2339;
const EIGHT_MIB: u32 = 0x0080_0000;
const THIRTY_TWO_MIB: u64 = 0x0200_0000;

/// Whether a cluster of this many scalars and bytes is within both caps.
pub const fn cluster_fits(scalars: usize, bytes: usize) -> bool {
    scalars <= MAX_CLUSTER_SCALARS && bytes <= MAX_CLUSTER_BYTES
}

/// Style table size.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StyleBudget {
    /// Ids including the default style's id 0; clamped to `2..=65_536`.
    pub max_ids: u32,
}

impl Default for StyleBudget {
    fn default() -> StyleBudget {
        StyleBudget {
            max_ids: STYLE_IDS_MAX,
        }
    }
}

/// Cluster pool size.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ClusterBudget {
    /// Issued entries.
    pub max_entries: u32,
    /// Bytes of live cluster text; at least one maximal cluster.
    pub max_bytes: u32,
}

impl Default for ClusterBudget {
    fn default() -> ClusterBudget {
        ClusterBudget {
            max_entries: 262_144,
            max_bytes: EIGHT_MIB,
        }
    }
}

/// Link table size.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LinkBudget {
    /// Issued entries.
    pub max_entries: u32,
    /// Bytes of live ids and URIs; at least one maximal link.
    pub max_bytes: u32,
}

impl Default for LinkBudget {
    fn default() -> LinkBudget {
        LinkBudget {
            max_entries: 65_536,
            max_bytes: EIGHT_MIB,
        }
    }
}

/// The budgets of one table set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TableBudgets {
    /// Style ids.
    pub styles: StyleBudget,
    /// Cluster pool.
    pub clusters: ClusterBudget,
    /// Link table.
    pub links: LinkBudget,
    /// Bytes of replaced chunks that live snapshots may pin; past it a write to a shared chunk degrades.
    pub max_pinned_bytes: u64,
}

impl Default for TableBudgets {
    fn default() -> TableBudgets {
        TableBudgets {
            styles: StyleBudget::default(),
            clusters: ClusterBudget::default(),
            links: LinkBudget::default(),
            max_pinned_bytes: THIRTY_TWO_MIB,
        }
    }
}

impl TableBudgets {
    /// The budgets pulled into their legal ranges (`Tables::new` never fails).
    #[must_use]
    pub fn clamped(self) -> TableBudgets {
        TableBudgets {
            styles: StyleBudget {
                max_ids: self.styles.max_ids.clamp(STYLE_IDS_MIN, STYLE_IDS_MAX),
            },
            clusters: ClusterBudget {
                max_entries: self.clusters.max_entries.clamp(1, ENTRIES_CEILING),
                max_bytes: self.clusters.max_bytes.max(MIN_CLUSTER_BYTES),
            },
            links: LinkBudget {
                max_entries: self.links.max_entries.clamp(1, ENTRIES_CEILING),
                max_bytes: self.links.max_bytes.max(MIN_LINK_BYTES),
            },
            max_pinned_bytes: self.max_pinned_bytes,
        }
    }
}
