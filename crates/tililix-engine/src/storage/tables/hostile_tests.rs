//! Hostile table keys: bounded probes, no leaked entries, a sweep request and recovery, honest floods that
//! never degrade.

use super::*;
use crate::storage::style::Color;
use crate::storage::work;

fn rgb(i: u32) -> Style {
    Style {
        fg: Color::Rgb(
            (i & 255) as u8,
            ((i >> 8) & 255) as u8,
            ((i >> 16) & 255) as u8,
        ),
        ..Style::default()
    }
}

/// `n` values sharing the low 16 bits of `hash_of`: one home slot at every table size up to 65,536 slots.
fn colliding<T>(n: usize, make: impl Fn(u32) -> T, hash_of: impl Fn(&T) -> u64) -> Vec<T> {
    let (mut out, mut low) = (Vec::new(), None);
    for i in 1..(1_u32 << 24) {
        let v = make(i);
        let l = hash_of(&v) & 0xFFFF;
        if *low.get_or_insert(l) == l {
            out.push(v);
            if out.len() == n {
                return out;
            }
        }
    }
    panic!("only {} colliding keys in 2^24 candidates", out.len());
}

#[test]
fn a_collision_flood_costs_at_most_32_slots_per_probe_and_one_degrade_chain() {
    for distinct_first in [0_u32, 30_000] {
        let mut t = Tables::new(TableBudgets::default(), 0xC0FFEE);
        for i in 0..distinct_first {
            t.intern_style(rgb(0x80_0000 | i)); // distinct, spread over the table
        }
        let base = t.usage().style_entries;
        let styles = colliding(40, rgb, |s| t.style_hash_for_test(s));
        work::reset();
        let mut exact = 0;
        for s in &styles {
            let id = t.intern_style(*s);
            assert!(t.is_style_live(id), "a degraded id is still a live style");
            exact += usize::from(t.style(id) == *s);
        }
        let w = work::take();
        // Alone in its table the window takes 32 keys; among 30,000 others, some of its slots are taken.
        assert!(exact <= 32, "{exact} exact of 40");
        if distinct_first == 0 {
            assert_eq!(
                exact, 32,
                "the first 32 keys are indexed, the other 8 degrade"
            );
        }
        let refused = 40 - exact as u64;
        assert!(refused >= 8);
        assert_eq!(t.usage().style_degraded, refused);
        assert_eq!(
            u64::from(t.usage().style_entries),
            u64::from(base) + exact as u64,
            "a Capped probe leaks no slab entry"
        );
        assert!(t.sweep_requested(), "a refusal asks for a sweep");
        // 40 probes of at most 32 slots plus at most 7 degrade lookups of 32 slots for each refused one.
        assert!(
            w.probe_slots <= 40 * 32 + refused * 7 * 32,
            "{} slots",
            w.probe_slots
        );
    }
}

#[test]
fn the_crafted_styles_recover_once_a_sweep_runs_without_them() {
    let mut t = Tables::new(TableBudgets::default(), 0xC0FFEE);
    let styles = colliding(40, rgb, |s| t.style_hash_for_test(s));
    for s in &styles {
        t.intern_style(*s);
    }
    for i in 0..9_000 {
        t.intern_style(rgb(0x90_0000 | i)); // enough misses for `sweep_due`
    }
    assert!(t.sweep_due());
    let marks = t.marks(); // nothing marked: every style is dead
    assert!(matches!(t.sweep(&marks), SweepOutcome::Swept(_)));
    let id = t.intern_style(styles[39]);
    assert_eq!(
        t.style(id),
        styles[39],
        "the 40th crafted style is exact after the sweep"
    );
}

#[test]
fn a_cluster_flood_on_one_home_slot_refuses_without_leaking() {
    let mut t = Tables::new(TableBudgets::default(), 0xBEEF);
    let text = |i: u32| format!("a{i}\u{301}");
    let texts = colliding(40, text, |s| t.cluster_hash_for_test(s));
    work::reset();
    let stored = texts
        .iter()
        .filter(|s| t.intern_cluster(s).is_some())
        .count();
    assert_eq!(stored, 32);
    assert_eq!(
        t.usage().cluster_entries,
        32,
        "no pool entry for a refused text"
    );
    assert_eq!(t.usage().cluster_degraded, 8);
    assert!(t.sweep_requested(), "a refused cluster asks for a sweep");
    assert!(work::take().probe_slots <= 40 * 32);
}

#[test]
fn an_honest_style_flood_grows_its_index_and_never_degrades() {
    let mut t = Tables::new(TableBudgets::default(), 21);
    work::reset();
    for i in 0..30_000 {
        t.intern_style(rgb(0x10_0000 | i));
    }
    assert_eq!(
        t.usage().style_degraded,
        0,
        "growth keeps every window short"
    );
    assert_eq!(t.usage().unindexed, 0);
    let slots = work::take().probe_slots;
    assert!(slots <= 30_000 * 10, "{slots} slots for 30,000 styles");
    for i in 0..30_000 {
        let id = t.intern_style(rgb(0x10_0000 | i));
        assert_eq!(
            t.style(id),
            rgb(0x10_0000 | i),
            "style {i} is found exactly"
        );
    }
    assert_eq!(t.usage().style_entries, 30_001);
}

#[test]
fn an_honest_cluster_flood_grows_its_index_and_never_degrades() {
    let mut t = Tables::new(TableBudgets::default(), 22);
    for i in 0..5_000_u32 {
        assert!(
            t.intern_cluster(&format!("a{i}\u{301}")).is_some(),
            "cluster {i}"
        );
    }
    assert_eq!(t.usage().cluster_degraded, 0);
    assert_eq!(t.usage().cluster_entries, 5_000);
    for i in 0..5_000_u32 {
        assert!(t.intern_cluster(&format!("a{i}\u{301}")).is_some());
    }
    assert_eq!(
        t.usage().cluster_entries,
        5_000,
        "a known text is found, not added again"
    );
}
