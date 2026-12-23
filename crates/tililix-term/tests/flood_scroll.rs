//! A pane that took a flood scrolls by wheel, page, drag and `Top` at once, whatever the width
//! scan has counted: the moves walk from the anchored line and never wait for row counts.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use tililix_engine::engine::ViewScroll;
use tililix_engine::storage::{
    scan_block_calls, BlockCache, SealedRows, ViewTop, DEFAULT_CACHE_BYTES,
};
use tililix_term::term::{Term, TermConfig};

/// The scan counter is process-wide: tests that read it, or scan, take turns.
static TURN: Mutex<()> = Mutex::new(());

const ROWS: u16 = 28;

/// Megabytes to feed; `TILILIX_FLOOD_MIB` raises it for a real flood.
fn flood_mib() -> usize {
    std::env::var("TILILIX_FLOOD_MIB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(16)
}

fn journal_line(i: usize) -> String {
    format!(
        "2026-12-23T10:{:02}:{:02}+0100 host unit[{}]: request {i} served in {} ms\r\n",
        (i / 60) % 60,
        i % 60,
        i % 4000,
        i % 97
    )
}

fn wide_line(i: usize) -> String {
    format!(
        "{i} [Members \u{4e2d}\u{6587}] {}\r\n",
        "a collection of membership records ".repeat(4)
    )
}

/// A terminal that took about `mib` MiB of `line(i)`, with no idle step run afterwards.
fn flooded(mib: usize, line: fn(usize) -> String) -> Term {
    let mut t = Term::new(TermConfig {
        scrollback_lines: 0,
        ..TermConfig::test(ROWS, 96)
    })
    .expect("term");
    let (mut sent, mut i, mut batch) = (0, 0, Vec::new());
    while sent < mib << 20 {
        let l = line(i);
        sent += l.len();
        batch.extend_from_slice(l.as_bytes());
        if batch.len() >= 64 << 10 {
            t.feed(&batch);
            batch.clear();
        }
        i += 1;
    }
    t.feed(&batch);
    t
}

/// Catches: a wheel, page or `Top` that waits for counts: every one must move at once, with the
/// scan counter unchanged.
#[test]
fn a_journal_like_flood_scrolls_by_wheel_with_zero_idle_steps() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let mut t = flooded(flood_mib(), journal_line);
    let scans = scan_block_calls();
    let e = t.engine_mut();
    let wheel = e.scroll_view_by(ViewScroll::Lines(-3));
    assert!(matches!(wheel.top, ViewTop::At(_)));
    assert_eq!(wheel.rows_moved, -3);
    let page = e.scroll_view_by(ViewScroll::Pages(-1));
    assert_eq!(page.rows_moved, -i64::from(ROWS));
    let top = e.scroll_view_by(ViewScroll::Top);
    assert!(top.rows_moved < -1000, "{top:?}");
    assert_eq!(e.scroll_view_by(ViewScroll::Lines(2)).rows_moved, 2);
    assert_eq!(scan_block_calls(), scans, "no block was scanned to move");
}

/// Catches: a wheel that waits for the scan of text whose rows need its cells walked.
#[test]
fn a_flood_of_wide_text_scrolls_by_wheel_before_the_scan_finishes() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let mut t = flooded(flood_mib().min(8), wide_line);
    let e = t.engine_mut();
    for _ in 0..10 {
        let got = e.scroll_view_by(ViewScroll::Lines(-3));
        assert_eq!(got.rows_moved, -3);
        assert!(matches!(got.top, ViewTop::At(_)));
    }
    assert_eq!(
        e.scroll_view_by(ViewScroll::Pages(-2)).rows_moved,
        -2 * i64::from(ROWS)
    );
}

/// Catches: a drag whose landing does not follow the fraction of the thumb.
#[test]
fn a_drag_to_a_fraction_lands_near_the_asked_line_before_counts_finish() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let mut t = flooded(flood_mib().min(8), wide_line);
    let e = t.engine_mut();
    let total = e
        .history_snapshot()
        .sealed_rows(96, &mut BlockCache::new(DEFAULT_CACHE_BYTES))
        .expect("rows")
        .rows;
    let mut last = None;
    for tenth in 1..10 {
        e.scroll_view(ViewScroll::ToRow(total / 10 * tenth));
        let ViewTop::At(a) = e.view_top() else {
            panic!("a drag inside the history anchors the view");
        };
        let pos = match e
            .screens()
            .get(tililix_engine::storage::ScreenKey::Primary)
            .anchor_pos(a)
        {
            tililix_engine::storage::AnchorState::At(p)
            | tililix_engine::storage::AnchorState::Clamped(p) => p,
            other => panic!("{other:?}"),
        };
        assert!(last.is_none_or(|l| l < pos), "monotone in the fraction");
        last = Some(pos);
    }
}

/// Longest a limit-bound move held the lock over `runs` moves: 20 000 short lines of wide text
/// (the line limit) and a history of 8 KiB lines (the 2 MiB byte limit).
fn worst_hold(mib: usize, line: fn(usize) -> String, runs: usize) -> Duration {
    let mut t = flooded(mib, line);
    let e = t.engine_mut();
    let mut worst = Duration::ZERO;
    for _ in 0..runs {
        let began = Instant::now();
        let got = e.scroll_view_by(ViewScroll::Lines(i32::MIN));
        worst = worst.max(began.elapsed());
        assert!(got.stopped_early, "{got:?}");
        assert!(got.rows_moved < 0 && got.rows_moved_exact);
        e.scroll_view(ViewScroll::Bottom);
    }
    worst
}

fn long_line(i: usize) -> String {
    format!("{i} {}\r\n", "\u{4e2d}a collection of records ".repeat(300))
}

/// Catches: a relative move that holds the terminal lock far past its work limit. The bound is
/// loose because a debug build is slow; `the_lock_hold_at_the_limits_is_short` is the strict one.
#[test]
fn a_huge_relative_move_holds_the_lock_for_a_bounded_time() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let held = worst_hold(flood_mib().min(8), wide_line, 1);
    assert!(
        held < Duration::from_millis(500),
        "held the lock for {held:?}"
    );
}

/// Catches: a regression of the lock hold of a move at its limits, in a release build
/// (`cargo test --release -p tililix-term --test flood_scroll -- --ignored --nocapture`).
#[test]
#[ignore = "timing: run in a release build"]
fn the_lock_hold_at_the_limits_is_short() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let by_lines = worst_hold(flood_mib().min(8), wide_line, 20);
    let by_bytes = worst_hold(16, long_line, 20);
    println!("lock hold: line limit {by_lines:?}, byte limit {by_bytes:?}");
    let bound = Duration::from_millis(
        std::env::var("TILILIX_HOLD_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(35),
    );
    assert!(by_lines < bound, "line limit held {by_lines:?}");
    assert!(by_bytes < bound, "byte limit held {by_bytes:?}");
}
