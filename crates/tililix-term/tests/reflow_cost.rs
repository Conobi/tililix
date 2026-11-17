//! Cost of lazy reflow under the terminal lock: a column resize over 1, 10 and 30 million lines
//! (the pane's UI-thread hold) beside the eager reflow, the same after a half-finished reflow,
//! the hold of one reflow step over compressed history (`seq`-shaped and dense styled text,
//! `max_rows` swept), a whole 30 million-line reflow with the scheduler's back-off applied to
//! the measured holds, the pages a full lazy reflow leaves beside an eager one, and a 100 MB
//! line with no newline. Hold times are wall time of one call; nothing here sleeps. Printed
//! as evidence; only the 10 ms resize gate is asserted.
//!
//! Run: `cargo test --release -p tililix-term --test reflow_cost -- --ignored --nocapture --test-threads=1`

mod perf_common;

use std::time::{Duration, Instant};

use perf_common::{feed_chunked, mib, status_kib};

use tililix_term::compression::{
    next_reflow_rows, reflow_delay_ms, REFLOW_MAX_PAGES, REFLOW_START_ROWS, STEP_MS,
};
use tililix_vt::{CompressionStep, Terminal};

/// The spec's gate for one resize.
const RESIZE_GATE: Duration = Duration::from_millis(10);

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

/// Resets the process's peak RSS (`VmHWM`) to its current value.
fn reset_peak() {
    std::fs::write("/proc/self/clear_refs", "5").expect("clear_refs is writable");
}

/// `lines` lines of `line(n)` fed in 1 MiB chunks, then compressed.
fn terminal(lines: usize, lazy: bool, line: impl Fn(usize) -> String) -> Terminal {
    let mut term = Terminal::new(24, 80, 0).expect("terminal");
    term.set_lazy_reflow(lazy);
    feed_chunked(&mut term, (0..lines).map(line));
    perf_common::drain_compression(&mut term, 50_000_000);
    term
}

/// What `seq` prints.
fn seq(n: usize) -> String {
    format!("{n}\r\n")
}

/// Colours, wide characters and hyperlinks in every line.
fn dense(n: usize) -> String {
    format!(
        "\x1b[38;5;{}mrow {n:08}\x1b[0m \x1b[1;4;48;2;{};20;30m日本語のテキスト\x1b[0m \
         \x1b]8;;https://example.org/{n}\x1b\\link {n}\x1b]8;;\x1b\\ the quick brown fox\r\n",
        n % 256,
        n % 200
    )
}

/// Mean, 99th percentile and maximum of `holds`, in ms.
fn stats(holds: &mut [Duration]) -> (f64, f64, f64) {
    holds.sort();
    let mean = holds.iter().sum::<Duration>() / holds.len().max(1) as u32;
    let p99 = holds[(holds.len() * 99 / 100).min(holds.len().saturating_sub(1))];
    (ms(mean), ms(p99), ms(*holds.last().expect("a step")))
}

fn resize(term: &mut Terminal, cols: usize) -> Duration {
    let began = Instant::now();
    term.resize(24, cols).expect("resize");
    began.elapsed()
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn resize_cost_does_not_grow_with_the_history() {
    let mut worst = Duration::ZERO;
    let mut lazy_ms = Vec::new();
    for lines in [1_000_000, 10_000_000, 30_000_000] {
        let mut lazy = terminal(lines, true, seq);
        let first = resize(&mut lazy, 60);
        let stale = lazy.reflow_state().stale_rows;
        // Drive the reflow about halfway, then resize again.
        let half = stale / 2;
        let mut steps = 0u32;
        while lazy.reflow_state().stale_rows > half {
            lazy.reflow_step(REFLOW_START_ROWS, REFLOW_MAX_PAGES)
                .expect("step");
            steps += 1;
        }
        let second = resize(&mut lazy, 50);
        println!(
            "{lines} lines lazy: resize {:.2} ms ({stale} stale rows), after {steps} steps (half) {:.2} ms",
            ms(first),
            ms(second)
        );
        worst = worst.max(first).max(second);
        lazy_ms.push(ms(first));
        drop(lazy);
        if lines <= 10_000_000 {
            let mut eager = terminal(lines, false, seq);
            println!(
                "{lines} lines eager: resize {:.0} ms",
                ms(resize(&mut eager, 60))
            );
        }
    }
    let (min, max) = lazy_ms
        .iter()
        .fold((f64::MAX, 0f64), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    println!(
        "lazy resize across 1M, 10M, 30M: max/min {:.2}, worst {:.2} ms",
        max / min,
        ms(worst)
    );
    assert!(worst < RESIZE_GATE, "a resize held the lock for {worst:?}");
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn reflow_step_cost_over_compressed_history() {
    for (label, lines, make) in [
        ("seq", 3_000_000usize, seq as fn(usize) -> String),
        ("dense styled", 1_500_000, dense as fn(usize) -> String),
    ] {
        let mut term = terminal(lines, true, make);
        resize(&mut term, 60);
        let total = term.reflow_state().stale_rows;
        println!(
            "{label}: {lines} lines, {total} stale rows, {:?}",
            term.memory_usage()
        );
        for max_rows in [500usize, 1_000, 2_000, 4_000] {
            let (mut holds, mut rows) = (Vec::new(), 0u64);
            while holds.len() < 150 && term.reflow_state().stale_rows > 0 {
                let began = Instant::now();
                let step = term.reflow_step(max_rows, REFLOW_MAX_PAGES).expect("step");
                holds.push(began.elapsed());
                rows += step.rows_reflowed;
            }
            let steps = holds.len();
            let (mean, p99, max) = stats(&mut holds);
            println!(
                "{label} max_rows {max_rows}: {steps} steps of {:.0} rows, mean {mean:.2} ms, p99 {p99:.2} ms, max {max:.2} ms",
                rows as f64 / steps as f64
            );
        }
        // The scheduler's own sizing: each step sized by the last one's measured hold.
        let (mut holds, mut rows, mut ask) = (Vec::new(), 0u64, REFLOW_START_ROWS);
        let mut asked = Vec::new();
        while holds.len() < 300 && term.reflow_state().stale_rows > 0 {
            let began = Instant::now();
            let step = term.reflow_step(ask, REFLOW_MAX_PAGES).expect("step");
            let hold = began.elapsed();
            holds.push(hold);
            asked.push(ask);
            rows += step.rows_reflowed;
            ask = next_reflow_rows(ask, step.rows_reflowed, hold);
        }
        let steps = holds.len();
        let (mean, p99, max) = stats(&mut holds);
        println!(
            "{label} adaptive: {steps} steps of {:.0} rows (asked {}..{}, last {ask}), mean {mean:.2} ms, p99 {p99:.2} ms, max {max:.2} ms",
            rows as f64 / steps as f64,
            asked.iter().min().unwrap_or(&0),
            asked.iter().max().unwrap_or(&0),
        );
    }
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn a_whole_reflow_of_thirty_million_lines() {
    let mut term = terminal(30_000_000, true, seq);
    resize(&mut term, 60);
    let stale = term.reflow_state().stale_rows;
    reset_peak();
    let rss = status_kib("VmRSS");
    let (mut holds, mut rows) = (Vec::new(), 0u64);
    let began = Instant::now();
    let mut ask = REFLOW_START_ROWS;
    while term.reflow_state().stale_rows > 0 {
        let at = Instant::now();
        let step = term.reflow_step(ask, REFLOW_MAX_PAGES).expect("step");
        let hold = at.elapsed();
        holds.push(hold);
        rows += step.rows_reflowed;
        ask = next_reflow_rows(ask, step.rows_reflowed, hold);
    }
    let cpu = began.elapsed();
    let hold: Duration = holds.iter().sum();
    // The scheduler's back-off over the measured holds: the wall time of the whole reflow
    // and the share of it the terminal is held, for the background and the boosted rate.
    let wall = |boost: bool| -> Duration {
        holds
            .iter()
            .map(|&h| h + Duration::from_millis(reflow_delay_ms(STEP_MS, h, boost)))
            .sum()
    };
    let (background, boosted) = (wall(false), wall(true));
    let steps = holds.len();
    let (mean, p99, max) = stats(&mut holds);
    println!(
        "30M lines: {stale} stale rows reflowed in {steps} steps ({rows} rows): {:.1} s of steps back to back, {:.1} s held",
        cpu.as_secs_f64(),
        hold.as_secs_f64()
    );
    println!(
        "steps: mean {mean:.2} ms, p99 {p99:.2} ms, max {max:.2} ms; wakeups {steps}; wall at the background rate {:.0} s (terminal free {:.0}%), boosted {:.0} s (free {:.0}%)",
        background.as_secs_f64(),
        100.0 * (1.0 - hold.as_secs_f64() / background.as_secs_f64()),
        boosted.as_secs_f64(),
        100.0 * (1.0 - hold.as_secs_f64() / boosted.as_secs_f64())
    );
    println!(
        "peak RSS {:.0} MiB above the {:.0} MiB before; {:?}",
        mib(status_kib("VmHWM").saturating_sub(rss)),
        mib(rss),
        term.memory_usage()
    );
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn the_pages_a_full_lazy_reflow_leaves_beside_an_eager_one() {
    let mut lazy = terminal(10_000_000, true, seq);
    let mut eager = terminal(10_000_000, false, seq);
    resize(&mut lazy, 60);
    resize(&mut eager, 60);
    while lazy.reflow_state().stale_rows > 0 {
        lazy.reflow_step(REFLOW_START_ROWS, REFLOW_MAX_PAGES)
            .expect("step");
    }
    for (label, term) in [("lazy", &mut lazy), ("eager", &mut eager)] {
        for _ in 0..50_000_000u32 {
            if term.compress_step() != CompressionStep::Pending {
                break;
            }
        }
        let u = term.memory_usage();
        println!(
            "{label}: {} rows, {} pages ({} compressed), stored {:.0} MiB, resident {:.0} MiB, virtual {:.0} MiB",
            term.total_rows(),
            u.pages,
            u.compressed_pages,
            u.stored_bytes as f64 / 1_048_576.0,
            u.resident_bytes as f64 / 1_048_576.0,
            u.virtual_bytes as f64 / 1_048_576.0
        );
    }
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn a_hundred_megabyte_line_is_bounded_by_the_cap() {
    let mut term = Terminal::new(24, 80, 0).expect("terminal");
    let chunk = "x".repeat(1 << 20);
    for _ in 0..100 {
        term.feed(chunk.as_bytes());
    }
    let rows = term.total_rows();
    let resized = resize(&mut term, 60);
    let state = term.reflow_state();
    println!(
        "100 MB without a newline: {rows} rows; resize {:.2} ms, {} stale rows",
        ms(resized),
        state.stale_rows
    );
    let mut holds = Vec::new();
    while holds.len() < 300 && term.reflow_state().stale_rows > 0 {
        let began = Instant::now();
        term.reflow_step(REFLOW_START_ROWS, REFLOW_MAX_PAGES)
            .expect("step");
        holds.push(began.elapsed());
    }
    let steps = holds.len();
    let (mean, p99, max) = stats(&mut holds);
    println!("{steps} steps: mean {mean:.2} ms, p99 {p99:.2} ms, max {max:.2} ms");
    assert!(
        resized < RESIZE_GATE,
        "the resize held the lock for {resized:?}"
    );
}
