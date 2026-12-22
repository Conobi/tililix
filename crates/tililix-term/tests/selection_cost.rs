//! Selection costs, measured once in CPU time: one changed drag step on a full 200×60 screen
//! (the step moves the selection, so the capture copies every row it covers), and copying a full
//! 100 000-row × 200-column scrollback for the clipboard or PRIMARY (the pane lock is taken only
//! for the short cuts; the text is read without it).
//!
//! Run: `cargo test --release -p tililix-term --test selection_cost -- --ignored --nocapture --test-threads=1`

mod perf_term;

use perf_term::Usage;
use tililix_core::bench::LockSite;
use tililix_engine::engine::ViewScroll;
use tililix_engine::readers::copy::copy;
use tililix_engine::readers::frame::Frame;
use tililix_engine::readers::selection::{Granularity, Selection};
use tililix_engine::storage::batch::{MaintainBudget, WorkRemaining};
use tililix_engine::storage::{BlockCache, ScreenKey, DEFAULT_CACHE_BYTES};
use tililix_term::shared::{LockMode, TerminalShared, TryLock};
use tililix_term::term::{Term, TermConfig};

/// Drag steps measured together: CPU time is read in 10 ms ticks.
const STEPS: usize = 2_000;

/// A `rows` x `cols` pane keeping `scrollback` lines, fed `text`.
fn pane(rows: u16, cols: u16, scrollback: usize, text: &[u8]) -> std::sync::Arc<TerminalShared> {
    let mut term = Term::new(TermConfig {
        scrollback_lines: scrollback,
        ..TermConfig::test(rows, cols)
    })
    .expect("term");
    for piece in text.chunks(1 << 20) {
        assert_eq!(term.feed(piece).consumed, piece.len());
    }
    TerminalShared::new(term)
}

/// Captures what the pane shows into `frame`, as a draw does.
fn capture(shared: &TerminalShared, frame: &mut Frame, rows: u16) {
    let TryLock::Done(Ok(_)) = shared.capture_frame(
        LockSite::Draw,
        LockMode::Block,
        frame,
        rows,
        None,
        0,
        |_| false,
    ) else {
        panic!("a blocking capture runs");
    };
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn a_changed_drag_step_on_a_full_screen() {
    let row = format!("{}\r\n", "x".repeat(200));
    let shared = pane(60, 200, 1_000, row.repeat(60).as_bytes());
    let mut frame = Frame::with_cell_cap(4 << 20);
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    capture(&shared, &mut frame, 60);
    let press = frame.hit_at(0, 0).expect("a hit");
    let mut selection = shared
        .with_terminal(LockSite::Selection, |t| {
            Selection::start(
                t.engine_mut().screens_mut(),
                ScreenKey::Primary,
                press,
                Granularity::Char,
                &mut cache,
            )
        })
        .expect("lock")
        .expect("a press");
    let before = Usage::this_thread();
    for step in 0..STEPS {
        let col = 1 + step % 198;
        let hit = frame.hit_at(59, col).expect("a hit");
        shared
            .with_terminal(LockSite::Selection, |t| {
                selection
                    .extend(
                        t.engine_mut().screens_mut(),
                        hit,
                        Granularity::Char,
                        &mut cache,
                    )
                    .expect("extend")
            })
            .expect("lock");
        capture(&shared, &mut frame, 60);
        assert!(frame.visible_span(&selection).is_some());
    }
    let usage = Usage::this_thread().since(before);
    let per_step_us = (usage.user + usage.sys) * 1e6 / STEPS as f64;
    println!("changed drag step, 200x60: {usage} for {STEPS} steps, {per_step_us:.1} µs CPU each");
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn formatting_a_full_100k_row_scrollback() {
    let block = format!("{}\r\n", "y".repeat(200)).repeat(1_000);
    let shared = pane(60, 200, 100_000, block.repeat(101).as_bytes());
    let mut frame = Frame::with_cell_cap(4 << 20);
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    // The view only moves once the history is sealed and its widths are counted.
    loop {
        let left = shared
            .with_terminal(LockSite::Other, |t| t.maintain(MaintainBudget::IDLE))
            .expect("lock");
        if left == WorkRemaining::NONE {
            break;
        }
    }
    shared
        .with_terminal(LockSite::Other, |t| {
            t.engine_mut().scroll_view(ViewScroll::Top);
        })
        .expect("lock");
    capture(&shared, &mut frame, 60);
    let first = frame.hit_at(0, 0).expect("the top row");
    shared
        .with_terminal(LockSite::Other, |t| {
            t.engine_mut().scroll_view(ViewScroll::Bottom);
        })
        .expect("lock");
    capture(&shared, &mut frame, 60);
    let last = frame.hit_at(59, 199).expect("the bottom row");
    let mut selection = shared
        .with_terminal(LockSite::Selection, |t| {
            let set = t.engine_mut().screens_mut();
            let mut s = Selection::start(
                set,
                ScreenKey::Primary,
                first,
                Granularity::Char,
                &mut cache,
            )
            .expect("a press");
            s.extend(set, last, Granularity::Char, &mut cache)
                .expect("extend");
            s
        })
        .expect("lock");
    let rows = shared
        .with_terminal(LockSite::Other, |t| {
            t.engine()
                .screens()
                .get(ScreenKey::Primary)
                .history_state()
                .lines
        })
        .expect("lock");
    let before = Usage::this_thread();
    let text = copy(
        |f| {
            shared
                .with_terminal(LockSite::Selection, |t| {
                    f(t.engine_mut().screens_mut(), &mut selection);
                })
                .expect("lock");
        },
        &mut cache,
    )
    .expect("copy")
    .expect("text");
    let usage = Usage::this_thread().since(before);
    assert!(text.len() > 15_000_000, "the whole scrollback was copied");
    println!(
        "formatting {rows} rows x 200 cols ({} bytes): {usage}",
        text.len()
    );
}
