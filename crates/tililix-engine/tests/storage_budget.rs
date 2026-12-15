//! Table budgets: defaults, clamping and the cluster caps.

use tililix_engine::storage::{
    cluster_fits, ClusterBudget, LinkBudget, StyleBudget, TableBudgets, MAX_CLUSTER_BYTES,
    MAX_CLUSTER_SCALARS,
};

#[test]
fn the_cluster_caps_are_ghosttys() {
    assert_eq!(MAX_CLUSTER_SCALARS, 65);
    assert_eq!(MAX_CLUSTER_BYTES, 260);
    assert_eq!(
        MAX_CLUSTER_SCALARS * 4,
        MAX_CLUSTER_BYTES,
        "a maximal cluster is 65 four-byte scalars"
    );
}

#[test]
fn cluster_fits_checks_both_caps() {
    assert!(cluster_fits(65, 260));
    assert!(!cluster_fits(66, 260));
    assert!(!cluster_fits(65, 261));
    assert!(cluster_fits(1, 1));
}

#[test]
fn defaults_are_the_specs() {
    let b = TableBudgets::default();
    assert_eq!(b.styles.max_ids, 65_536);
    assert_eq!(b.clusters.max_entries, 262_144);
    assert_eq!(b.clusters.max_bytes, 8 * 1024 * 1024);
    assert_eq!(b.links.max_entries, 65_536);
    assert_eq!(b.links.max_bytes, 8 * 1024 * 1024);
    assert_eq!(b.max_pinned_bytes, 32 * 1024 * 1024);
}

#[test]
fn clamping_pulls_every_value_into_range() {
    let wild = TableBudgets {
        styles: StyleBudget { max_ids: 0 },
        clusters: ClusterBudget {
            max_entries: 0,
            max_bytes: 0,
        },
        links: LinkBudget {
            max_entries: 0,
            max_bytes: 0,
        },
        max_pinned_bytes: 0,
    };
    let c = wild.clamped();
    assert_eq!(c.styles.max_ids, 2);
    assert_eq!(c.clusters.max_entries, 1);
    assert_eq!(c.clusters.max_bytes, 260);
    assert_eq!(c.links.max_entries, 1);
    assert_eq!(c.links.max_bytes, 2083 + 256);
    assert_eq!(
        c.max_pinned_bytes, 0,
        "a zero pin cap is legal: it refuses every shared-chunk write"
    );

    let huge = TableBudgets {
        styles: StyleBudget { max_ids: u32::MAX },
        clusters: ClusterBudget {
            max_entries: u32::MAX,
            max_bytes: u32::MAX,
        },
        links: LinkBudget {
            max_entries: u32::MAX,
            max_bytes: u32::MAX,
        },
        max_pinned_bytes: u64::MAX,
    };
    let c = huge.clamped();
    assert_eq!(c.styles.max_ids, 65_536);
    assert_eq!(c.clusters.max_entries, 0x4000_0000);
    assert_eq!(c.links.max_entries, 0x4000_0000);
}

#[test]
fn clamping_leaves_valid_budgets_alone() {
    let b = TableBudgets::default();
    assert_eq!(b.clamped(), b);
}
