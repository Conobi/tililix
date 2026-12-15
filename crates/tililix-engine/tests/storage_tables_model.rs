//! Random operation sequences against small tables, checked against what the model knows must hold.

use proptest::prelude::*;
use tililix_engine::storage::{
    ClusterBudget, Color, LinkBudget, LinkId, Style, StyleBudget, StyleId, SweepOutcome,
    TableBudgets, Tables,
};

#[derive(Clone, Debug)]
enum Op {
    Style(u8),
    Cluster(u8),
    Link(u8),
    Sweep(u32),
    Reset,
}

// proptest's `prop_oneof!` expands to `std::sync::Arc`, which the engine lint list bans.
#[allow(clippy::disallowed_types)]
fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => (0..40_u8).prop_map(Op::Style),
        2 => (0..12_u8).prop_map(Op::Cluster),
        2 => (0..10_u8).prop_map(Op::Link),
        2 => any::<u32>().prop_map(Op::Sweep),
        1 => Just(Op::Reset),
    ]
}

fn budgets() -> TableBudgets {
    TableBudgets {
        styles: StyleBudget { max_ids: 12 },
        clusters: ClusterBudget {
            max_entries: 8,
            max_bytes: 4096,
        },
        links: LinkBudget {
            max_entries: 6,
            max_bytes: 4096,
        },
        ..TableBudgets::default()
    }
}

fn pool_style(n: u8) -> Style {
    Style {
        fg: Color::Palette(n),
        ..Style::default()
    }
}

fn bit(mask: u32, n: usize) -> bool {
    (mask >> (n % 16)) & 1 == 1
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn tables_agree_with_a_reference_model(ops in prop::collection::vec(op(), 1..150)) {
        let mut t = Tables::new(budgets(), 99);
        let mut styles: Vec<(StyleId, Style)> = Vec::new();
        let mut clusters: Vec<(u32, String)> = Vec::new();
        let mut links: Vec<LinkId> = Vec::new();
        for op in ops {
            match op {
                Op::Style(n) => {
                    let want = pool_style(n);
                    let id = t.intern_style(want);
                    prop_assert!(t.is_style_live(id));
                    prop_assert!(u32::from(id.get()) < 12);
                    if t.style(id) == want && !styles.iter().any(|(known, _)| *known == id) {
                        styles.push((id, want));
                    }
                }
                Op::Cluster(n) => {
                    let text = format!("e{n}\u{301}");
                    match t.intern_cluster(&text) {
                        Some(index) => {
                            prop_assert!(index >= 1);
                            prop_assert_eq!(t.cluster(index), text.as_str());
                            if !clusters.iter().any(|(known, _)| *known == index) {
                                clusters.push((index, text));
                            }
                        }
                        None => prop_assert_eq!(t.usage().cluster_entries, 8),
                    }
                }
                Op::Link(n) => {
                    if let Some(link) = t.intern_link(Some(&format!("id{n}")), "https://example.test/a") {
                        prop_assert_eq!(t.link(link).map(|l| l.uri), Some("https://example.test/a"));
                        let named = Style { link, fg: Color::Palette(100 + n), ..Style::default() };
                        let id = t.intern_style(named);
                        if t.style(id) == named && !styles.iter().any(|(known, _)| *known == id) {
                            styles.push((id, named));
                        }
                        if !links.contains(&link) {
                            links.push(link);
                        }
                    }
                }
                Op::Sweep(mask) => {
                    let mut marks = t.marks();
                    for (n, (id, _)) in styles.iter().enumerate() {
                        if bit(mask, n) {
                            marks.style(*id);
                        }
                    }
                    for (n, (index, _)) in clusters.iter().enumerate() {
                        if bit(mask >> 16, n) {
                            marks.cluster(*index);
                        }
                    }
                    if let SweepOutcome::Swept(_) = t.sweep(&marks) {
                        let kept_styles: Vec<bool> = (0..styles.len()).map(|n| bit(mask, n)).collect();
                        let kept_clusters: Vec<bool> = (0..clusters.len()).map(|n| bit(mask >> 16, n)).collect();
                        let mut k = kept_styles.iter();
                        styles.retain(|_| *k.next().expect("one flag per style"));
                        let mut k = kept_clusters.iter();
                        clusters.retain(|_| *k.next().expect("one flag per cluster"));
                        links.retain(|link| styles.iter().any(|(_, style)| style.link == *link));
                        prop_assert_eq!(t.usage().style_entries as usize, styles.len() + 1);
                        prop_assert_eq!(t.usage().cluster_entries as usize, clusters.len());
                    }
                }
                Op::Reset => {
                    t.reset();
                    styles.clear();
                    clusters.clear();
                    links.clear();
                    prop_assert_eq!(t.usage().style_entries, 1);
                    prop_assert_eq!(t.usage().cluster_entries, 0);
                    prop_assert_eq!(t.usage().link_entries, 0);
                }
            }
            for (id, style) in &styles {
                prop_assert_eq!(t.style(*id), *style);
            }
            for (index, text) in &clusters {
                prop_assert_eq!(t.cluster(*index), text.as_str());
            }
            for link in &links {
                prop_assert!(t.link(*link).is_some(), "a tracked link was freed while a style names it");
            }
            for (i, (a, _)) in styles.iter().enumerate() {
                prop_assert!(styles.iter().skip(i + 1).all(|(b, _)| a != b), "two tracked styles share an id");
            }
            prop_assert!(t.usage().style_entries <= 12);
            prop_assert!(t.usage().cluster_entries <= 8);
            prop_assert!(t.usage().link_entries <= 6);
        }
    }
}
