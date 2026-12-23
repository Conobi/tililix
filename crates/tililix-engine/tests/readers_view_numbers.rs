//! Scrollbar numbers: totals, offsets, estimates and the tail counter.

mod view_support;
use tililix_engine::readers::view::{TailCount, TAIL_LINES_MAX, TAIL_STEP_LINES};
use tililix_engine::storage::WidthStep;
use view_support::*;

fn long(v: &mut VRig, n: usize, chars: usize) {
    for i in 0..n {
        v.h.line(&format!("{i:04}{}", "x".repeat(chars)));
    }
}

/// Like `long`, with one wide cell on each line: its rows need the width scan, which ASCII lines skip.
fn long_wide(v: &mut VRig, n: usize, chars: usize) {
    for i in 0..n {
        v.h.line(&format!("{i:04}\u{4e2d}{}", "x".repeat(chars)));
    }
}

#[test]
fn follow_numbers_are_the_history_rows_plus_the_screen() {
    let mut v = VRig::new(4, 20);
    v.lines(100, "row ");
    v.settle();
    let report = v.capture();
    let vp = v.frame.viewport();
    let stored = v.h.s.history_state().lines;
    assert_eq!(vp.total, stored + 4);
    assert_eq!((vp.offset, vp.len), (stored, 4));
    assert!(vp.exact && !report.needs_retry && report.viewport_changed);
    assert_eq!((vp.base, vp.width), (v.first_line(), 20));
}

/// Catches: a row count of one per line for wrapped lines (tail and sealed parts both).
#[test]
fn wrapped_lines_count_their_rows_in_both_the_sealed_and_the_unsealed_part() {
    let mut v = VRig::new(4, 20);
    long(&mut v, 60, 45); // 49 cells: three rows at width 20
    v.settle();
    let stored = v.h.s.history_state(); // read after the settle froze the pending rows
    let snap = v.h.s.history();
    let sealed = reference_total(&snap, 20);
    v.capture();
    let vp = v.frame.viewport();
    let tail = (stored.frozen_end.get() - snap.sealed_end().get()) * 3;
    assert_eq!(vp.total, sealed + tail + 4 + open_and_pending(&v));
    assert!(vp.exact);
}

/// Catches: the kept offset being lost, or reported exact, while the width scan is unfinished.
#[test]
fn viewport_keeps_its_offset_while_not_ready_then_converges() {
    let mut v = VRig::new(4, 20);
    long_wide(&mut v, 3000, 45);
    v.settle();
    let a = v.anchor_on_line(2000);
    v.capture_at(a, 6);
    let before = v.frame.viewport();
    assert!(before.exact);
    resize(&mut v, 4, 33);
    let report = v.capture_at(a, 6);
    let during = v.frame.viewport();
    assert!(!during.exact && report.needs_retry);
    assert_eq!(during.width, 33);
    let mut calls = 0;
    loop {
        let p = v.h.s.advance_widths(
            33,
            WidthStep {
                max_scan_bytes: 16 * 1024,
            },
        );
        calls += 1;
        if p.blocks_done == p.blocks_total {
            break;
        }
        assert!(calls < 100_000);
    }
    let after_report = v.capture_at(a, 6);
    let after = v.frame.viewport();
    assert!(after.exact && !after_report.needs_retry);
    assert_eq!(after.offset, rows_above(&v, 2000, 33));
}

/// Catches: a bare row number kept across a prune (the offset must follow the text).
#[test]
fn the_offset_follows_the_text_through_a_prune() {
    let mut v = VRig::new(4, 20);
    v.lines(400, "row ");
    v.settle();
    let a = v.anchor_on_line(300);
    v.capture_at(a, 6);
    let first = v.frame.viewport();
    v.h.s.set_history_budget(history_budget_lines(200));
    v.capture_at(a, 6);
    let second = v.frame.viewport();
    assert!(second.base > first.base);
    let pruned_rows = second.base.get() - first.base.get();
    assert_eq!(second.offset, first.offset - pruned_rows);
    assert_eq!(v.text(0), "row 300");
}

#[test]
fn an_unsealed_top_counts_from_the_live_rows_up() {
    let mut v = VRig::new(4, 20);
    v.lines(40, "row "); // no width scan and no seal beyond the block size
    v.h.s.settle(&v.h.t); // every closed line is stored; the newest are not sealed
    let n = v.h.s.history_state().lines;
    let a = v.anchor_on_line(n - 3);
    v.capture_at(a, 6);
    let vp = v.frame.viewport();
    assert_eq!(
        vp.total - vp.offset,
        3 + 4,
        "three closed rows and the four screen rows below the top"
    );
}

#[test]
fn without_history_the_numbers_are_the_screen_and_nothing_is_read() {
    let mut v = VRig::new(5, 20);
    v.h.s.set_history(false);
    v.lines(20, "row ");
    let report = v.capture();
    let vp = v.frame.viewport();
    assert_eq!((vp.total, vp.offset, vp.len, vp.exact), (5, 0, 5, true));
    assert_eq!(v.frame.numbers_reads(), 0);
    assert!(!report.needs_retry);
}

#[test]
fn an_idle_capture_does_not_recompute_the_numbers() {
    let mut v = VRig::new(4, 20);
    v.lines(100, "row ");
    v.settle();
    v.capture();
    let reads = v.frame.numbers_reads();
    let report = v.capture();
    assert_eq!(v.frame.numbers_reads(), reads);
    assert!(!report.viewport_changed);
}

/// Catches: rows_above_live asked on every capture (O(line) each) instead of once per state.
#[test]
fn rows_above_live_is_asked_once_per_history_state() {
    let mut v = VRig::new(4, 20);
    v.lines(40, "row ");
    let n = v.h.s.history_state().lines;
    let a = v.anchor_on_line(n - 3);
    v.capture_at(a, 6);
    let builds = v.h.s.above_builds();
    for _ in 0..50 {
        v.h.s
            .grid_mut()
            .put_ascii(0, 0, b"x", D, tililix_engine::storage::CellAttrs::NONE);
        v.capture_at(a, 6);
        let _ = v.h.s.rows_above_live(a);
    }
    assert_eq!(v.h.s.above_builds(), builds);
}

#[test]
fn the_tail_counter_extends_by_a_budget_and_reports_when_it_is_complete() {
    let mut v = VRig::new(4, 20);
    v.lines(TAIL_STEP_LINES * 2 + 10, "row ");
    let f = v.h.s.frozen();
    let mut t = TailCount::default();
    let s1 = t.advance(f, 20, TAIL_STEP_LINES);
    assert_eq!(s1.lines_counted, TAIL_STEP_LINES);
    assert!(!t.is_complete());
    t.advance(f, 20, TAIL_STEP_LINES);
    t.advance(f, 20, TAIL_STEP_LINES);
    assert!(t.is_complete());
    assert_eq!(t.rows(), f.frozen_end().get() - f.sealed_end().get());
}

/// Catches: a stale prefix after a seal (the counter must drop the lines that left the tail).
#[test]
fn a_seal_pops_the_front_and_a_width_change_resets() {
    let mut v = VRig::new(4, 20);
    v.lines(100, "row ");
    let mut t = TailCount::default();
    t.advance(v.h.s.frozen(), 20, TAIL_STEP_LINES);
    let before = t.rows();
    v.settle();
    t.advance(v.h.s.frozen(), 20, TAIL_STEP_LINES);
    assert!(t.rows() < before, "sealed lines left the tail");
    t.advance(v.h.s.frozen(), 10, TAIL_STEP_LINES);
    assert!(t.is_complete());
    assert_eq!(t.width(), 10);
}

#[test]
fn the_tail_counter_never_holds_more_than_its_cap() {
    assert_eq!(TAIL_LINES_MAX, 262_144);
    let t = TailCount::default();
    assert!(t.capacity_bytes() <= 4);
}
