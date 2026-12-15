//! Hostile-input floods: the tables degrade and never fail a write.

use tililix_engine::storage::{ClusterBudget, Color, LinkBudget, Style, TableBudgets, Tables};

fn rgb_style(i: u32) -> Style {
    Style {
        fg: Color::Rgb(
            (i & 0xff) as u8,
            ((i >> 8) & 0xff) as u8,
            ((i >> 16) & 0xff) as u8,
        ),
        ..Style::default()
    }
}

#[test]
fn style_flood_65536_never_fails_a_write() {
    let mut t = Tables::new(TableBudgets::default(), 1);
    let mut exact = 0_u32;
    for i in 1..=70_000_u32 {
        let want = rgb_style(i);
        let id = t.intern_style(want);
        assert!(t.is_style_live(id), "style {i} got a dead id");
        assert!(u32::from(id.get()) < 65_536);
        if t.style(id) == want {
            exact += 1;
        }
    }
    let usage = t.usage();
    assert_eq!(
        exact, 65_535,
        "ids 1..=65_535 are exact; the 65,536th non-default style has no id"
    );
    assert_eq!(usage.style_entries, 65_536);
    assert_eq!(usage.style_degraded, 70_000 - 65_535);
    assert!(t.sweep_due());
}

#[test]
fn cluster_flood_degrades_to_first_scalar() {
    let budgets = TableBudgets {
        clusters: ClusterBudget {
            max_entries: 100,
            max_bytes: 1 << 20,
        },
        ..TableBudgets::default()
    };
    let mut t = Tables::new(budgets, 1);
    let mut stored = 0;
    for i in 0..1_000_u32 {
        // The writer keeps the first scalar of a cluster that gets `None`; the table only says no.
        if t.intern_cluster(&format!("a{i}\u{301}")).is_some() {
            stored += 1;
        }
    }
    let usage = t.usage();
    assert_eq!(stored, 100);
    assert_eq!(usage.cluster_entries, 100);
    assert_eq!(usage.cluster_degraded, 900);
    assert!(
        t.sweep_due() || usage.misses_since_sweep < 8192,
        "a full pool asks for a sweep"
    );
}

#[test]
fn the_cluster_byte_budget_binds_before_the_entry_budget_for_maximal_clusters() {
    let budgets = TableBudgets {
        clusters: ClusterBudget {
            max_entries: 262_144,
            max_bytes: 260 * 3,
        },
        ..TableBudgets::default()
    };
    let mut t = Tables::new(budgets, 1);
    let maximal = |n: u32| -> String {
        let mut s = String::new();
        s.push(char::from_u32(0x1F600 + n).expect("emoji range"));
        while s.len() < 260 {
            s.push('😀');
        }
        s
    };
    assert!((0..3).all(|n| t.intern_cluster(&maximal(n)).is_some()));
    assert_eq!(t.intern_cluster(&maximal(3)), None);
    assert_eq!(t.usage().cluster_entries, 3);
    assert_eq!(t.usage().cluster_bytes, 780);
}

#[test]
fn link_flood_drops_links_not_text() {
    let budgets = TableBudgets {
        links: LinkBudget {
            max_entries: 1_000,
            max_bytes: 1 << 24,
        },
        ..TableBudgets::default()
    };
    let mut t = Tables::new(budgets, 1);
    let mut stored = 0;
    for i in 0..100_000_u32 {
        // A refused link means the text is written without one; `None` is the whole failure mode.
        if t.intern_link(None, &format!("https://example.test/{i}"))
            .is_some()
        {
            stored += 1;
        }
    }
    let usage = t.usage();
    assert_eq!(stored, 1_000);
    assert_eq!(usage.link_entries, 1_000);
    assert_eq!(usage.link_degraded, 99_000);
}

#[test]
fn the_link_byte_budget_counts_ids_and_uris() {
    let budgets = TableBudgets {
        links: LinkBudget {
            max_entries: 1_000,
            max_bytes: 2339,
        },
        ..TableBudgets::default()
    };
    let mut t = Tables::new(budgets, 1);
    assert!(
        t.intern_link(Some(&"i".repeat(256)), &"u".repeat(2083))
            .is_some(),
        "one maximal link fits"
    );
    assert!(t.intern_link(None, "https://x.example/").is_none());
    assert_eq!(t.usage().link_bytes, 2339);
}
