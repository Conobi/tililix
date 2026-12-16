//! Rows between an anchor and the live grid.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{AnchorPolicy, ROWS_ABOVE_CAP};

#[test]
fn a_live_anchor_is_zero_rows_above() {
    let mut rig = Rig::new(4, 20);
    let a = rig
        .s
        .track(at(&rig.s, 2, 0), AnchorPolicy::DropOnChange)
        .unwrap();
    assert_eq!(rig.s.rows_above_live(a), Some(0));
}

#[test]
fn rows_above_live_counts_history_rows_at_the_grid_width() {
    let mut rig = Rig::new(4, 10).small_blocks(8);
    let p = at(&rig.s, 0, 0);
    let top = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    rig.line(&"a".repeat(25)); // 3 rows
    rig.lines(10, "b"); // 10 rows
    rig.s.settle(&rig.t);
    let n = rig.s.rows_above_live(top).expect("tracked");
    assert_eq!(
        u64::from(n),
        rows_above_live_direct(&rig, p.line),
        "check against a direct count"
    );
    // 3 + 10 rows and the blank row after the last line feed fill 14 rows, 4 of them live
    assert_eq!(n, 10);
}

/// Catches: counting at the width the lines were frozen at, not the current one.
#[test]
fn rows_above_live_follows_a_width_change() {
    let mut rig = Rig::new(4, 10).small_blocks(8);
    let a = rig
        .s
        .track(at(&rig.s, 0, 0), AnchorPolicy::DropOnChange)
        .unwrap();
    rig.line(&"a".repeat(40));
    rig.lines(6, "b");
    rig.s.settle(&rig.t);
    let narrow = rig.s.rows_above_live(a).unwrap();
    rig.resize(4, 40, false, false);
    let wide = rig.s.rows_above_live(a).unwrap();
    assert!(wide < narrow);
}

#[test]
fn a_dropped_or_stale_anchor_has_no_rows_above() {
    let mut rig = Rig::new(4, 20);
    let a = rig
        .s
        .track(at(&rig.s, 0, 0), AnchorPolicy::DropOnChange)
        .unwrap();
    rig.s.untrack(a);
    assert_eq!(rig.s.rows_above_live(a), None);
}

#[test]
fn the_count_is_capped_and_a_flood_of_queries_stays_fast() {
    let mut rig = Rig::new(4, 20).small_blocks(64);
    let a = rig
        .s
        .track(at(&rig.s, 0, 0), AnchorPolicy::DropOnChange)
        .unwrap();
    rig.lines(40_000, "f");
    rig.s.settle(&rig.t);
    let t = std::time::Instant::now();
    for _ in 0..16_000 {
        assert_eq!(rig.s.rows_above_live(a), Some(ROWS_ABOVE_CAP));
    }
    assert!(t.elapsed() < std::time::Duration::from_secs(5));
}

/// Catches: a table rebuilt per query (the ED 2 flood) instead of per change.
#[test]
fn sixteen_thousand_queries_on_one_key_build_the_table_once() {
    let mut rig = Rig::new(4, 20).small_blocks(64);
    let a = rig
        .s
        .track(at(&rig.s, 0, 0), AnchorPolicy::DropOnChange)
        .unwrap();
    rig.lines(2_000, "f");
    rig.s.settle(&rig.t);
    for _ in 0..16_000 {
        assert!(rig.s.rows_above_live(a).is_some());
    }
    assert_eq!(rig.s.above_builds(), 1);
    rig.line("one more");
    rig.s.settle(&rig.t);
    assert!(rig.s.rows_above_live(a).is_some());
    assert_eq!(rig.s.above_builds(), 2);
}
