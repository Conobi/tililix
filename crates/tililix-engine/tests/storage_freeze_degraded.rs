//! A cluster the full pool refused must freeze to text and a cell count that agree.

mod history_support;
use history_support::{id_at, Rig};
use tililix_engine::storage::{ClusterBudget, TableBudgets, Tables};

fn rig_with_a_full_cluster_pool() -> Rig {
    let mut rig = Rig::new(4, 20).small_blocks(4);
    rig.t = Tables::new(
        TableBudgets {
            clusters: ClusterBudget {
                max_entries: 1,
                max_bytes: 4096,
            },
            ..TableBudgets::default()
        },
        5,
    );
    rig
}

#[test]
fn a_degraded_wide_keycap_never_corrupts_its_sealed_block() {
    let mut rig = rig_with_a_full_cluster_pool();
    rig.line("e\u{301}"); // takes the only pool entry
    for _ in 0..3 {
        rig.line("x1\u{FE0F}\u{20E3}");
    }
    rig.lines(30, "plain");
    rig.s.settle(&rig.t);
    assert!(
        rig.t.usage().cluster_degraded >= 3,
        "the pool refused the keycaps"
    );
    let snap = rig.s.history();
    let (first, end) = (snap.first_line().get(), snap.sealed_end().get());
    assert!(end - first >= 20, "blocks sealed");
    for raw in first..end {
        let line = snap
            .line(id_at(raw))
            .unwrap_or_else(|e| panic!("line {raw}: {e:?}"))
            .expect("in range");
        assert!(!line.text.is_empty());
    }
    let keycap = snap.line(id_at(first + 1)).unwrap().unwrap();
    assert_eq!(keycap.cells, 3, "x, then the wide cell");
    assert_eq!(
        keycap.text, "x1 ",
        "the first scalar and a blank as wide as the cell"
    );
}
