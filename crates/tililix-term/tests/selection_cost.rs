//! Selection costs, measured once in CPU time: one changed drag step on a full 200×60 screen
//! (the write makes libghostty redraw everything, so the snapshot copies every row), and
//! formatting a full 100 000-row × 200-column scrollback for copy or PRIMARY (the terminal lock
//! is held throughout).
//!
//! Run: `cargo test --release -p tililix-term --test selection_cost -- --ignored --nocapture --test-threads=1`

mod perf_common;

use perf_common::Usage;
use tililix_vt::snapshot::Snapshot;
use tililix_vt::Terminal;

/// Drag steps measured together: CPU time is read in 10 ms ticks.
const STEPS: usize = 2_000;

#[test]
#[ignore = "measurement; run explicitly in release"]
fn a_changed_drag_step_on_a_full_screen() {
    let mut term = Terminal::new(60, 200, 1_000).expect("terminal");
    let row = format!("{}\r\n", "x".repeat(200));
    term.feed(row.repeat(60).as_bytes());
    let render = term.render_handle();
    let mut snap = Snapshot::new();
    let refresh = |term: &mut Terminal, snap: &mut Snapshot| {
        let mut guard = render.lock();
        term.begin_snapshot(&mut guard, snap);
        guard.finish_snapshot(snap);
    };
    refresh(&mut term, &mut snap);
    let before = Usage::this_thread();
    for step in 0..STEPS {
        let col = 1 + step % 198;
        term.set_selection(term.grid_ref(0, 0).zip(term.grid_ref(59, col)));
        refresh(&mut term, &mut snap);
    }
    let usage = Usage::this_thread().since(before);
    let per_step_us = (usage.user + usage.sys) * 1e6 / STEPS as f64;
    println!("changed drag step, 200x60: {usage} for {STEPS} steps, {per_step_us:.1} µs CPU each");
    assert!(snap.visible_selection().is_some());
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn formatting_a_full_100k_row_scrollback() {
    let mut term = Terminal::new(60, 200, 100_000).expect("terminal");
    let block = format!("{}\r\n", "y".repeat(200)).repeat(1_000);
    for _ in 0..101 {
        term.feed(block.as_bytes());
    }
    term.scroll_viewport_delta(-1_000_000);
    term.set_anchor(term.grid_ref(0, 0).map(|r| (r, r)));
    term.scroll_viewport_bottom();
    let (start, _) = term.anchor().expect("the top row");
    term.set_selection(Some((start, term.grid_ref(59, 199).expect("bottom"))));
    let rows = term.scrollbar_state().0;
    let before = Usage::this_thread();
    let text = term.selection_text().expect("text");
    let usage = Usage::this_thread().since(before);
    println!(
        "formatting {rows} rows x 200 cols ({} bytes): {usage}",
        text.len()
    );
}
