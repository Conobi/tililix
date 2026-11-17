//! Cost of the fork's line index over compressed `seq` history: the counters
//! (`line_state`, idle, catching up, under a flood), the row and line queries
//! (warm, cold, 10k lines in slices), `locate_bytes` (one row, a frame of five
//! lines, a 100-row line, a 100 MB line under a row budget), the memory of the
//! index and the bounded rebuild after a resize. Per-call times are wall
//! clock, as one call is too short for the CPU clock; phase totals are CPU.
//! Printed as evidence with the threshold each figure is read against; the
//! only assertions are that every answer exists.
//!
//! Run, one at a time, nothing else heavy running (the 30M case keeps about
//! 1 GiB resident):
//! `cargo test --release -p tililix-vt --test lines_cost -- --ignored --nocapture --test-threads=1 <name>`

#[path = "../../tililix-term/tests/perf_common/mod.rs"]
mod perf_common;

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use perf_common::Usage;
use tililix_vt::lines::ROW_PRUNED;
use tililix_vt::{LineCell, Terminal};

/// Calls a catch-up may take before the test gives up.
const CATCH_UP_LIMIT: u32 = 10_000_000;

/// Deterministic pseudo-random numbers (xorshift64*), so runs compare.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % n
    }
}

/// `VmRSS` in KiB.
fn rss_kib() -> u64 {
    perf_common::status_kib("VmRSS")
}

/// Locates byte 0 of `line`: the cheapest lookup that proves the line is indexed.
fn locate_one(term: &Terminal, line: u64) -> bool {
    let mut cell = [LineCell::Pruned; 1];
    term.locate_bytes(line, &[0], None, 4_096, &mut cell)
        .expect("locate")
        .is_some()
}

fn us(d: Duration) -> f64 {
    d.as_secs_f64() * 1e6
}

/// One line summarising `samples` (microseconds): count, median, p99, max.
fn summary(label: &str, samples: &mut [f64]) -> String {
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    format!(
        "{label}: n={n} median {:.2} us, p99 {:.2} us, max {:.2} us",
        samples[n / 2],
        samples[n * 99 / 100],
        samples[n - 1]
    )
}

/// `lines` lines of `seq` output at `cols` columns, history compressed.
fn seq_terminal(lines: usize, cols: usize) -> Terminal {
    let mut term = Terminal::new(24, cols, 0).expect("terminal");
    let (mut n, mut chunk) = (0usize, String::with_capacity(5 << 20));
    while n < lines {
        chunk.clear();
        while chunk.len() < (4 << 20) && n < lines {
            n += 1;
            let _ = write!(chunk, "{n}\r\n");
        }
        term.feed(chunk.as_bytes());
    }
    drain(&mut term);
    term
}

/// Runs compression steps until the pass completes.
fn drain(term: &mut Terminal) {
    perf_common::drain_compression(term, 40_000_000);
}

/// Calls `line_state` until the index is ready; the duration of every call.
fn catch_up(term: &Terminal) -> Vec<f64> {
    let mut calls = Vec::new();
    for _ in 0..CATCH_UP_LIMIT {
        let began = Instant::now();
        let state = term.line_state().expect("line state");
        calls.push(us(began.elapsed()));
        if state.index_ready {
            return calls;
        }
    }
    panic!("the index never caught up");
}

/// Every measure of one history of `lines` seq lines at `cols` columns; `reflow` narrows it at the
/// end so that the rows move (it more than doubles the resident size, so not at 30M).
fn run(lines: usize, cols: usize, reflow: bool) {
    println!("=== {lines} seq lines at {cols} columns ===");
    let cpu = Usage::this_thread();
    let mut term = seq_terminal(lines, cols);
    let usage = term.memory_usage();
    println!(
        "built: {} pages ({} compressed), stored {:.1} MiB, RSS {:.0} MiB, CPU {}",
        usage.pages,
        usage.compressed_pages,
        usage.stored_bytes as f64 / (1 << 20) as f64,
        rss_kib() as f64 / 1024.0,
        Usage::this_thread().since(cpu)
    );

    // Gate 1 and 4: the first catch-up builds the node index.
    let rss = rss_kib();
    let cpu = Usage::this_thread();
    let mut calls = catch_up(&term);
    let calls_n = calls.len();
    println!(
        "{} (gate: <= 100 us a call); CPU {}",
        summary("line_state catching up from a cold index", &mut calls),
        Usage::this_thread().since(cpu)
    );
    let state = term.line_state().expect("state");
    println!(
        "index: lines {}..{}, {} history rows, {calls_n} calls to catch up, RSS +{} KiB (gate 4: <= 12 MiB at 30M rows)",
        state.first_line,
        state.end_line,
        state.history_rows,
        rss_kib().saturating_sub(rss)
    );

    // Gate 1: idle, and under a flood.
    let mut idle: Vec<f64> = (0..200_000)
        .map(|_| {
            let began = Instant::now();
            term.line_state().expect("state");
            us(began.elapsed())
        })
        .collect();
    println!(
        "{} (gate: <= 100 us)",
        summary("line_state idle", &mut idle)
    );
    let (mut n, mut flood, mut chunk) = (lines, Vec::new(), String::new());
    let cpu = Usage::this_thread();
    for _ in 0..400 {
        chunk.clear();
        while chunk.len() < (64 << 10) {
            n += 1;
            let _ = write!(chunk, "{n}\r\n");
        }
        term.feed(chunk.as_bytes());
        let began = Instant::now();
        term.line_state().expect("state");
        flood.push(us(began.elapsed()));
    }
    println!(
        "{} (gate: <= 100 us); 400 slices of 64 KiB, feed + call CPU {}",
        summary("line_state after each flood slice", &mut flood),
        Usage::this_thread().since(cpu)
    );
    drain(&mut term);
    catch_up(&term);
    let state = term.line_state().expect("state");
    let (first, end) = (state.first_line, state.end_line);
    let span = end - first;

    // Gate 2: locate_bytes (the line lookup) and row_line.
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let target = first + span / 2;
    let began = Instant::now();
    for _ in 0..200_000 {
        locate_one(&term, target);
    }
    println!(
        "locate_bytes warm (same line): {:.3} us per call (gate: <= 30 us)",
        us(began.elapsed()) / 200_000.0
    );
    let mut cold_lines: Vec<f64> = (0..20_000)
        .map(|_| {
            let line = first + rng.below(span);
            let began = Instant::now();
            let found = locate_one(&term, line);
            let took = us(began.elapsed());
            assert!(found, "line {line} has rows");
            took
        })
        .collect();
    println!(
        "{} (gate: <= 100 us)",
        summary("locate_bytes at random lines", &mut cold_lines)
    );
    let mut cold_rows: Vec<f64> = (0..20_000)
        .map(|_| {
            let row = state.rows_pruned + rng.below(state.history_rows);
            let began = Instant::now();
            let line = term.row_line(row).expect("line");
            let took = us(began.elapsed());
            assert!(line.is_some(), "row {row} has a line");
            took
        })
        .collect();
    println!(
        "{} (gate: <= 100 us)",
        summary("row_line at random rows", &mut cold_rows)
    );

    // Gate 2: 10,000 sorted lines in slices of 100.
    let marks: Vec<u64> = (0..10_000u64)
        .map(|i| first + i * (span / 10_000))
        .collect();
    let (mut whole, mut slices) = (Vec::new(), Vec::new());
    for _ in 0..5 {
        let mut rows = vec![0u64; marks.len()];
        let began = Instant::now();
        let mut worst = 0.0f64;
        for (m, r) in marks.chunks(100).zip(rows.chunks_mut(100)) {
            let slice = Instant::now();
            term.lines_rows(m, r).expect("lines_rows");
            worst = worst.max(us(slice.elapsed()));
        }
        whole.push(us(began.elapsed()) / 1e3);
        slices.push(worst);
        assert!(rows.iter().all(|&r| r != ROW_PRUNED), "every mark found");
    }
    whole.sort_by(f64::total_cmp);
    slices.sort_by(f64::total_cmp);
    println!(
        "lines_rows 10k marks in slices of 100: total min {:.2} ms / max {:.2} ms (gate: <= 25 ms), worst slice {:.0} us (gate: <= 250 us)",
        whole[0],
        whole[4],
        slices[4]
    );

    // Gate 3: locate_bytes on one-row lines, and a frame of five. Compressed pages are decoded per
    // call; the lines a viewport shows sit on restored pages, as a visible match does.
    let mid_row = state.rows_pruned + state.history_rows / 2;
    term.scroll_viewport_to_row(mid_row);
    drop(term.snapshot());
    let visible_first = term.row_line(mid_row).expect("line").expect("a line");
    let visible_lines = 20u64;
    let mut cells = [LineCell::Pruned; 8];
    let mut one = |line: u64| -> f64 {
        let began = Instant::now();
        let got = term
            .locate_bytes(line, &[0], None, 4_096, &mut cells)
            .expect("locate")
            .expect("a line");
        let took = us(began.elapsed());
        assert!(got.complete && got.located == 1);
        took
    };
    let mut random: Vec<f64> = (0..5_000).map(|_| one(first + rng.below(span))).collect();
    println!(
        "{} per one-row line (gates: <= 6 us/row, a one-row line <= 20 us)",
        summary("locate_bytes, 1-row line, random (cold) place", &mut random)
    );
    let mut resident: Vec<f64> = (0..5_000)
        .map(|_| one(visible_first + 1 + rng.below(visible_lines)))
        .collect();
    println!(
        "{} per row",
        summary(
            "locate_bytes, 1-row line, in the viewport (resident)",
            &mut resident
        )
    );
    let mut frame = |window: (u64, u64)| -> Vec<f64> {
        (0..2_000)
            .map(|_| {
                let lines: Vec<u64> = (0..5).map(|_| window.0 + rng.below(window.1)).collect();
                let began = Instant::now();
                for &line in &lines {
                    term.locate_bytes(line, &[0], None, 4_096, &mut cells)
                        .expect("locate")
                        .expect("a line");
                }
                term.row_line(state.rows_pruned + rng.below(state.history_rows))
                    .expect("row_line");
                us(began.elapsed())
            })
            .collect()
    };
    println!(
        "{} (gate: <= 100 us per frame)",
        summary(
            "frame of 5 locate_bytes + 1 row_line, random lines",
            &mut frame((first, span))
        )
    );
    println!(
        "{} (gate: <= 100 us per frame)",
        summary(
            "frame of 5 locate_bytes + 1 row_line, lines in the viewport",
            &mut frame((visible_first + 1, visible_lines))
        )
    );

    // Gate 2: the index across a resize, then across every lazy reflow step. `reflow` narrows
    // the terminal so that the lines wrap and the rows really move.
    term.scroll_viewport_bottom();
    let to = if reflow { 5 } else { cols + 20 };
    let cpu = Usage::this_thread();
    let began = Instant::now();
    term.resize(24, to).expect("resize");
    let resize = began.elapsed();
    let (mut steps, mut after_step, mut not_ready) = (0u32, Vec::new(), 0u32);
    let mut first_calls = Vec::new();
    loop {
        let began = Instant::now();
        let ready = term.line_state().expect("state").index_ready;
        let took = us(began.elapsed());
        if steps == 0 {
            first_calls.push(took);
        }
        after_step.push(took);
        not_ready += u32::from(!ready);
        let step = term.reflow_step(4_096, 4).expect("reflow step");
        steps += 1;
        if !step.pending {
            break;
        }
    }
    let mut rebuild = catch_up(&term);
    let total: f64 = rebuild.iter().sum();
    println!(
        "resize {cols} -> {to} columns {:.1} ms; {steps} reflow steps, a line_state call after each: {} ({not_ready} not ready); final catch-up {} (sum {:.1} ms); gate: each call <= 250 us; CPU {}",
        resize.as_secs_f64() * 1e3,
        summary("calls", &mut after_step),
        summary("calls", &mut rebuild),
        total / 1e3,
        Usage::this_thread().since(cpu)
    );
    let state = term.line_state().expect("state");
    let (first, end) = (state.first_line, state.end_line);
    let span = end - first;
    let mut after: Vec<f64> = (0..5_000)
        .map(|_| {
            let line = first + rng.below(span);
            let began = Instant::now();
            locate_one(&term, line);
            us(began.elapsed())
        })
        .collect();
    println!(
        "{} (gate: <= 100 us)",
        summary("locate_bytes at random lines after the resize", &mut after)
    );
}

#[test]
#[ignore = "measurement; run alone in release"]
fn line_index_cost_at_5m_lines() {
    run(5_000_000, 80, true);
}

#[test]
#[ignore = "measurement; run alone in release, after the 5M case"]
fn line_index_cost_at_30m_lines() {
    run(30_000_000, 80, false);
}

#[test]
#[ignore = "measurement; run alone in release, after the 5M case"]
fn line_index_cost_at_30m_lines_215_columns() {
    run(30_000_000, 215, false);
}

/// Feeds `bytes` of `byte` without a line end, compressing as it goes.
fn feed_unbroken(term: &mut Terminal, byte: u8, bytes: usize) {
    let slice = vec![byte; 4 << 20];
    let mut left = bytes;
    while left > 0 {
        let n = left.min(slice.len());
        term.feed(&slice[..n]);
        left -= n;
        drain(term);
    }
}

/// A line of `bytes` ones followed by short lines, history ready.
fn long_line_terminal(bytes: usize) -> (Terminal, u64) {
    let mut term = Terminal::new(24, 80, 0).expect("terminal");
    feed_unbroken(&mut term, b'a', bytes);
    let tail: String = (0..100).map(|n| format!("\r\nafter {n}")).collect();
    term.feed(tail.as_bytes());
    drain(&mut term);
    catch_up(&term);
    let first = term.line_state().expect("state").first_line;
    (term, first)
}

/// Offsets deep in a long line, answered under a row budget and resumed.
fn locate_far(term: &Terminal, line: u64, offsets: &[u64], budget: usize, label: &str) {
    let mut cells = [LineCell::Pruned; 4];
    let (mut resume, mut done) = (None, 0usize);
    for call in 1..=3 {
        let began = Instant::now();
        let got = term
            .locate_bytes(line, &offsets[done..], resume.as_ref(), budget, &mut cells)
            .expect("locate")
            .expect("the line exists");
        let took = began.elapsed();
        // A call that stops short used its whole row budget.
        let rows = if got.complete { 0 } else { budget };
        println!(
            "{label} call {call}: {rows} rows formatted in {:.0} us = {:.2} us/row, located {}, complete {} (gate: <= 6 us/row; 0 rows: ended inside the budget)",
            us(took),
            us(took) / rows.max(1) as f64,
            got.located,
            got.complete
        );
        done += got.located;
        resume = Some(got.next);
        if got.complete {
            return;
        }
    }
}

#[test]
#[ignore = "measurement; run alone in release"]
fn locate_bytes_in_a_100_row_line() {
    let (term, line) = long_line_terminal(7_990);
    locate_far(&term, line, &[0, 4_000, 7_900], 4_096, "100-row line");
}

#[test]
#[ignore = "measurement; run alone in release, about 1.3M rows"]
fn locate_bytes_in_a_100_mb_line_under_a_budget() {
    let (term, line) = long_line_terminal(100 << 20);
    println!(
        "100 MB line built, RSS {:.0} MiB, index {:?}",
        rss_kib() as f64 / 1024.0,
        term.line_state().expect("state")
    );
    locate_far(&term, line, &[50 << 20], 4_096, "100 MB line, offset 50 MB");
}
