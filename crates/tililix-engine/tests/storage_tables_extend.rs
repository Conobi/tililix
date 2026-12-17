//! The cluster extension index: a derived cache of "parent plus mark" that content interning stays the truth for.
#![allow(
    clippy::disallowed_types,
    reason = "proptest's prop_oneof! builds std::sync::Arc"
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "test code: indices and counts come from the generated input and are bounded by it"
)]

use proptest::prelude::*;
use std::collections::BTreeMap;
use tililix_engine::storage::tables::ParentKey;
use tililix_engine::storage::{ClusterBudget, StyleBudget, SweepOutcome, TableBudgets, Tables};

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

#[test]
fn an_extension_is_the_content_interned_child_and_a_hit_reads_no_text() {
    let mut t = Tables::new(TableBudgets::default(), 1);
    let child = t
        .extend_cluster(ParentKey::Scalar('e'), '\u{301}')
        .expect("room");
    assert_eq!(t.cluster(child), "e\u{301}");
    assert_eq!(
        t.intern_cluster("e\u{301}"),
        Some(child),
        "same index as whole-text interning"
    );
    let grand = t
        .extend_cluster(ParentKey::Cluster(child), '\u{302}')
        .expect("room");
    assert_eq!(t.cluster(grand), "e\u{301}\u{302}");
    let misses = t.usage().misses_since_sweep;
    assert_eq!(
        t.extend_cluster(ParentKey::Cluster(child), '\u{302}'),
        Some(grand)
    );
    assert_eq!(
        t.usage().misses_since_sweep,
        misses,
        "a hit interns nothing"
    );
    assert_eq!(t.cluster_extensions(), 2);
}

#[test]
fn a_refused_extension_records_no_edge() {
    // Key mutation: an edge is inserted for a refused intern.
    let mut t = tiny(1);
    let a = t
        .extend_cluster(ParentKey::Scalar('e'), '\u{301}')
        .expect("room");
    assert_eq!(
        t.extend_cluster(ParentKey::Cluster(a), '\u{302}'),
        None,
        "the table is full"
    );
    assert_eq!(t.cluster_extensions(), 1);
    assert_eq!(
        t.extend_cluster(ParentKey::Cluster(0), 'x'),
        None,
        "index 0 has no text"
    );
    assert_eq!(
        t.extend_cluster(ParentKey::Cluster(77), 'x'),
        None,
        "a dead index has no text"
    );
    assert_eq!(t.cluster_extensions(), 1);
    let long = "e".to_owned() + &"\u{301}".repeat(200);
    let before = t.cluster_extensions();
    assert_eq!(t.intern_cluster(&long), None);
    assert_eq!(t.cluster_extensions(), before);
}

#[test]
fn a_swept_parent_id_reused_for_other_text_never_resolves_through_a_stale_edge() {
    // Key mutation: the extension index is not cleared when a sweep frees cluster ids.
    let mut t = tiny(4);
    let p = t.intern_cluster("e\u{301}").expect("room");
    let q = t.intern_cluster("o\u{301}").expect("room");
    let _c = t
        .extend_cluster(ParentKey::Cluster(p), '\u{302}')
        .expect("room");
    t.intern_cluster("u\u{301}").expect("room");
    assert_eq!(t.intern_cluster("w\u{301}"), None, "full: asks for a sweep");
    assert!(t.sweep_due());
    let mut marks = t.marks();
    marks.cluster(q);
    assert!(matches!(t.sweep(&marks), SweepOutcome::Swept(_)));
    assert_eq!(
        t.cluster_extensions(),
        0,
        "the index is cleared with the ids"
    );
    // Three freed ids (p, c and u): hand them out until p comes back for other text.
    let mut reused = None;
    for ch in ['x', 'y', 'z'] {
        let id = t.intern_cluster(&format!("{ch}\u{301}")).expect("room");
        if id == p {
            reused = Some(ch);
            break;
        }
    }
    let ch = reused.expect("the freed id comes back within three interns");
    // Fill the table, then sweep again keeping only q and p's new text: two ids are free, so the
    // extension below cannot be refused, and a stale edge would answer with the old child.
    let mut fill = 0;
    while t.intern_cluster(&format!("{fill}\u{301}")).is_some() {
        fill += 1;
    }
    assert!(t.sweep_due());
    let mut marks = t.marks();
    marks.cluster(q);
    marks.cluster(p);
    assert!(matches!(t.sweep(&marks), SweepOutcome::Swept(_)));
    // The second sweep frees p's neighbours but keeps p: no id the table reuses may collide with the old edge.
    let child = t
        .extend_cluster(ParentKey::Cluster(p), '\u{302}')
        .expect("two ids are free: the intern cannot be refused");
    assert_eq!(t.cluster(child), format!("{ch}\u{301}\u{302}"));
}

#[test]
fn reset_clears_the_index_and_an_old_edge_cannot_answer() {
    let mut t = Tables::new(TableBudgets::default(), 1);
    t.extend_cluster(ParentKey::Scalar('e'), '\u{301}')
        .expect("room");
    t.reset();
    assert_eq!(t.cluster_extensions(), 0);
    let b = t
        .extend_cluster(ParentKey::Scalar('o'), '\u{301}')
        .expect("room");
    assert_eq!(t.cluster(b), "o\u{301}");
    let again = t
        .extend_cluster(ParentKey::Scalar('e'), '\u{301}')
        .expect("room");
    assert_eq!(t.cluster(again), "e\u{301}");
}

#[test]
fn a_million_hostile_extensions_keep_the_index_within_the_entry_cap_and_8_mib() {
    // Key mutation: the index records every edge (twice the entry budget with single-scalar parents).
    let mut t = Tables::new(TableBudgets::default(), 7);
    let cap = usize::try_from(TableBudgets::default().clusters.max_entries).expect("fits");
    // Single-scalar clusters make a second parent for every scalar parent: two edges to one child.
    let mut singles = Vec::new();
    for i in 0..0x2000u32 {
        let base = char::from_u32(0x4E00 + i).expect("scalar");
        singles.push((base, t.intern_cluster(&base.to_string()).expect("room")));
    }
    let mut chains = Vec::new();
    for i in 0..1_000_000u32 {
        let mark = char::from_u32(0x300 + i % 0x70).expect("scalar");
        let (base, single) = singles[usize::try_from((i / 0x70) % 0x2000).expect("fits")];
        let parent = match i % 3 {
            0 => ParentKey::Scalar(base),
            1 => ParentKey::Cluster(single),
            // Chains: grow whatever the last miss produced.
            _ => chains
                .pop()
                .map_or(ParentKey::Scalar(base), ParentKey::Cluster),
        };
        if let Some(child) = t.extend_cluster(parent, mark) {
            if chains.len() < 64 {
                chains.push(child);
            }
        }
    }
    let usage = t.usage();
    assert!(
        t.cluster_extensions() <= cap,
        "{} edges over the cap {cap}",
        t.cluster_extensions()
    );
    assert!(usage.cluster_entries <= TableBudgets::default().clusters.max_entries);
    assert!(
        usage.extension_bytes < 8 << 20,
        "the index holds {} bytes",
        usage.extension_bytes
    );
    assert!(usage.extension_bytes > 0);
    assert!(usage.cluster_bytes <= u64::from(TableBudgets::default().clusters.max_bytes));
    assert!(
        t.cluster_extensions() > cap / 2,
        "the flood fills the index"
    );
}

#[derive(Clone, Debug)]
enum Op {
    Extend(u8, u8),
    Whole(u8, u8),
    Reset,
}

proptest! {
    #[test]
    fn extension_and_whole_text_interning_agree_with_a_content_model(ops in prop::collection::vec(
        prop_oneof![
            6 => (0u8..4, 0u8..6).prop_map(|(b, m)| Op::Extend(b, m)),
            3 => (0u8..4, 0u8..6).prop_map(|(b, m)| Op::Whole(b, m)),
            1 => Just(Op::Reset),
        ], 0..60)) {
        let base = ['a', 'b', '\u{4E16}', '\u{1100}'];
        let mark = ['\u{301}', '\u{302}', '\u{303}', '\u{200D}', '\u{FE0F}', '\u{308}'];
        let mut t = Tables::new(TableBudgets::default(), 3);
        // The model: the cluster each slot's cell holds, grown by mark or interned whole.
        let mut cells: BTreeMap<u8, u32> = BTreeMap::new();
        for op in ops {
            match op {
                Op::Extend(b, m) => {
                    let (parent, text) = match cells.get(&b) {
                        Some(&i) => (ParentKey::Cluster(i), t.cluster(i).to_owned()),
                        None => (ParentKey::Scalar(base[usize::from(b)]), base[usize::from(b)].to_string()),
                    };
                    let want = format!("{text}{}", mark[usize::from(m)]);
                    if let Some(child) = t.extend_cluster(parent, mark[usize::from(m)]) {
                        prop_assert_eq!(t.cluster(child), want.as_str());
                        cells.insert(b, child);
                    }
                }
                Op::Whole(b, m) => {
                    let text = format!("{}{}", base[usize::from(b)], mark[usize::from(m)]);
                    let id = t.intern_cluster(&text).expect("room");
                    prop_assert_eq!(t.cluster(id), text.as_str());
                    prop_assert_eq!(t.intern_cluster(&text), Some(id));
                }
                Op::Reset => {
                    t.reset();
                    cells.clear();
                }
            }
            prop_assert!(t.cluster_extensions() <= 2 * usize::try_from(t.usage().cluster_entries).expect("fits"));
        }
    }
}
