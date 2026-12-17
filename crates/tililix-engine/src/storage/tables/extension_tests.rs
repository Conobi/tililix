//! The extension index against a model of what it may hold, and its seeded layout.
#![allow(
    clippy::disallowed_types,
    reason = "proptest's prop_oneof! builds std::sync::Arc"
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "test code: indices and counts come from the generated input and are bounded by it"
)]

use super::*;
use crate::storage::budget::{ClusterBudget, StyleBudget};
use proptest::prelude::*;

const BASES: [char; 3] = ['a', 'b', '\u{4E16}'];
const MARKS: [char; 6] = [
    '\u{301}', '\u{302}', '\u{303}', '\u{200D}', '\u{FE0F}', '\u{308}',
];

fn tiny(max_entries: u32) -> Tables {
    Tables::new(
        TableBudgets {
            styles: StyleBudget { max_ids: 4 },
            clusters: ClusterBudget {
                max_entries,
                max_bytes: 1 << 20,
            },
            ..TableBudgets::default()
        },
        9,
    )
}

/// Every edge as `(parent, mark, child)`, decoded from the index's packed keys.
fn edges(t: &Tables) -> Vec<(ParentKey, char, u32)> {
    t.extensions
        .iter()
        .map(|(key, &child)| {
            let parent = if key.mark_and_tag & 1 == 1 {
                ParentKey::Cluster(key.parent)
            } else {
                ParentKey::Scalar(char::from_u32(key.parent).expect("a scalar parent"))
            };
            let mark = char::from_u32(key.mark_and_tag >> 1).expect("a scalar mark");
            (parent, mark, child)
        })
        .collect()
}

/// Panics unless every edge names a live child whose text is its live parent's text plus the mark,
/// and the index holds no more edges than the cluster entry budget.
fn check_edges(t: &Tables, max_entries: usize) {
    let all = edges(t);
    assert!(
        all.len() <= max_entries,
        "{} edges over the cap {max_entries}",
        all.len()
    );
    for (parent, mark, child) in all {
        let parent_text = match parent {
            ParentKey::Scalar(c) => c.to_string(),
            ParentKey::Cluster(i) => t.cluster(i).to_owned(),
        };
        assert!(
            !parent_text.is_empty(),
            "edge from a dead parent {parent:?}"
        );
        assert!(
            t.clusters.is_live(child),
            "edge to a dead child {child} from {parent:?}"
        );
        assert_eq!(
            t.cluster(child),
            format!("{parent_text}{mark}"),
            "edge {parent:?} + {mark:?}"
        );
    }
}

/// Live cluster indices, found by probing the first `limit` slots.
fn live(t: &Tables, limit: u32) -> Vec<u32> {
    (1..=limit)
        .filter(|&i| t.clusters.is_live(i) && !t.cluster(i).is_empty())
        .collect()
}

#[test]
fn tables_with_different_seeds_order_their_index_differently() {
    let order = |seed: u64| {
        let mut t = Tables::new(TableBudgets::default(), seed);
        for m in 0..64u32 {
            let _ = t.extend_cluster(
                ParentKey::Scalar('a'),
                char::from_u32(0x300 + m).expect("scalar"),
            );
        }
        t.extensions.values().copied().collect::<Vec<_>>()
    };
    assert_eq!(order(1), order(1), "the seed alone fixes the layout");
    assert_eq!(
        {
            let mut a = order(1);
            a.sort_unstable();
            a
        },
        {
            let mut b = order(2);
            b.sort_unstable();
            b
        },
        "same content under another seed"
    );
    assert_ne!(
        order(1),
        order(2),
        "another seed lays the index out differently"
    );
}

#[test]
fn single_scalar_clusters_double_the_edges_and_the_cap_stops_them() {
    // Key mutation: the edge cap is dropped. One scalar held both as a cluster and as a scalar parent
    // reaches the same child by two edges.
    let mut t = tiny(8);
    let single = t.intern_cluster("a").expect("room");
    for mark in MARKS {
        let _ = t.extend_cluster(ParentKey::Scalar('a'), mark);
        let _ = t.extend_cluster(ParentKey::Cluster(single), mark);
    }
    assert_eq!(t.cluster_extensions(), 8, "capped at the entry budget");
    check_edges(&t, 8);
    assert!(
        t.usage().extension_bytes > 0,
        "the index reports its heap bytes"
    );
}

#[derive(Clone, Debug)]
enum Op {
    Extend(u8, u8),
    Single(u8),
    Whole(u8, u8),
    Sweep(u16),
    Prune,
    Reset,
}

proptest! {
    #[test]
    fn every_edge_names_a_live_child_of_its_parent_plus_mark(ops in prop::collection::vec(
        prop_oneof![
            12 => (0u8..6, 0u8..4).prop_map(|(p, m)| Op::Extend(p, m)),
            3 => (0u8..3).prop_map(Op::Single),
            2 => (0u8..3, 0u8..6).prop_map(|(b, m)| Op::Whole(b, m)),
            1 => any::<u16>().prop_map(Op::Sweep),
            1 => Just(Op::Prune),
            1 => Just(Op::Reset),
        ], 0..120)) {
        let max_entries = 4usize;
        let mut t = tiny(4);
        for op in ops {
            match op {
                Op::Extend(p, m) => {
                    // Parents: the scalar 'a', the one-scalar cluster of 'a' (a second way to the same
                    // children), the scalar 'b', or one of the first live clusters.
                    let all = live(&t, 16);
                    let single_a = all.iter().copied().find(|&i| t.cluster(i) == "a");
                    let parent = match p {
                        0 => ParentKey::Scalar('a'),
                        1 => single_a.map_or(ParentKey::Scalar('a'), ParentKey::Cluster),
                        2 => ParentKey::Scalar('b'),
                        n => all
                            .get(usize::from(n) - 3)
                            .map_or(ParentKey::Scalar('b'), |&c| ParentKey::Cluster(c)),
                    };
                    let _ = t.extend_cluster(parent, MARKS[usize::from(m)]);
                }
                Op::Single(b) => {
                    let _ = t.intern_cluster(&BASES[usize::from(b)].to_string());
                }
                Op::Whole(b, m) => {
                    let _ = t.intern_cluster(&format!("{}{}", BASES[usize::from(b)], MARKS[usize::from(m)]));
                }
                Op::Sweep(keep) => {
                    let mut marks = t.marks();
                    for (n, c) in live(&t, 16).into_iter().enumerate() {
                        if keep >> (n % 16) & 1 == 1 {
                            marks.cluster(c);
                        }
                    }
                    let _ = t.sweep(&marks);
                }
                Op::Prune => t.prune_pinned(),
                Op::Reset => t.reset(),
            }
            check_edges(&t, max_entries);
        }
    }
}
