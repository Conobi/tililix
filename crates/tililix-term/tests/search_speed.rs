//! Search worker cost (ignored; `cargo test --release -p tililix-term --test search_speed -- --ignored --nocapture --test-threads=1`).
//! First post and full count at 100k and 500k lines, quiet (a needle
//! that never caps, so the count is the whole history); turn times
//! from the worker's CPU histogram; worker CPU per 16 KiB of output.

use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tililix_core::bench::LockSite;
use tililix_term::search::{Command, SearchUpdate, Worker};
use tililix_term::shared::TerminalShared;
use tililix_vt::Terminal;

fn filled(lines: usize) -> Arc<TerminalShared> {
    let shared = TerminalShared::new(Terminal::new(40, 120, lines + 1000).expect("terminal"));
    let mut chunk = String::new();
    for i in 0..lines {
        chunk.push_str(&format!(
            "{i} compiling crate {i} with error code E{}\r\n",
            i % 977
        ));
        if chunk.len() > 60 * 1024 {
            shared.with_terminal(LockSite::Other, |t| t.feed(chunk.as_bytes()));
            chunk.clear();
        }
    }
    shared.with_terminal(LockSite::Other, |t| t.feed(chunk.as_bytes()));
    shared
}

fn p99(histogram: &[u32; 16]) -> u32 {
    let total: u32 = histogram.iter().sum();
    let mut seen = 0;
    for (i, n) in histogram.iter().enumerate() {
        seen += n;
        if seen * 100 >= total * 99 {
            return (i as u32 + 1) * 100;
        }
    }
    1600
}

#[test]
#[ignore = "measurement"]
fn first_post_and_full_count_quiet() {
    for lines in [100_000, 500_000] {
        let shared = filled(lines);
        let (tx, rx) = mpsc::channel::<SearchUpdate>();
        let w = Worker::spawn(
            shared.clone(),
            Box::new(move |u| {
                let _ = tx.send(u);
            }),
        )
        .expect("worker");
        let at = Instant::now();
        // A needle found once: the count completes only when the fill
        // reaches the oldest row (a capped needle completes early).
        let g = w.set_needle(b"crate 4242 ".to_vec());
        let first = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("first post");
        let first_at = at.elapsed();
        let mut done = first;
        while !(done.generation == g && done.matches.complete()) {
            done = rx.recv_timeout(Duration::from_secs(30)).expect("complete");
        }
        let full_at = at.elapsed();
        let at = Instant::now();
        let g2 = w.set_needle(b"crate 4".to_vec());
        let mut again = rx.recv_timeout(Duration::from_secs(10)).expect("new query");
        while !(again.generation == g2 && again.matches.complete()) {
            again = rx.recv_timeout(Duration::from_secs(10)).expect("new query");
        }
        println!(
            "{lines} lines: first post {first_at:?}, full count {full_at:?} ({} matches), new query {:?} ({} matches{}); turns {} max {:?} p99 ≤ {} µs CPU",
            done.matches.len(), at.elapsed(), again.matches.len(), if again.matches.capped() { ", capped" } else { "" }, done.stats.turns, done.stats.longest_turn, p99(&done.stats.turn_histogram)
        );
        w.stop().expect("clean stop");
    }
}

#[test]
#[ignore = "measurement"]
fn worker_cpu_per_16k_of_output() {
    let shared = filled(100_000);
    let (tx, rx) = mpsc::channel::<SearchUpdate>();
    let w = Worker::spawn(
        shared.clone(),
        Box::new(move |u| {
            let _ = tx.send(u);
        }),
    )
    .expect("worker");
    // Fill the copy first with a needle that never caps, then search a
    // capped one while the output arrives.
    let g = w.set_needle(b"crate 4242 ".to_vec());
    let mut u = rx.recv_timeout(Duration::from_secs(10)).expect("post");
    while !(u.generation == g && u.matches.complete()) {
        u = rx.recv_timeout(Duration::from_secs(30)).expect("complete");
    }
    let g = w.set_needle(b"error".to_vec());
    while !(u.generation == g && u.matches.complete()) {
        u = rx.recv_timeout(Duration::from_secs(30)).expect("complete");
    }
    let before = u.stats;
    let feeds = 200;
    for i in 0..feeds {
        let text: String = (0..280)
            .map(|j| format!("output {i} {j} error here\r\n"))
            .collect();
        shared.with_terminal(LockSite::Other, |t| {
            t.feed(&text.as_bytes()[..text.len().min(16 * 1024)])
        });
        w.send(Command::Output);
        std::thread::sleep(Duration::from_millis(30));
    }
    let mut last = before;
    while let Ok(u) = rx.recv_timeout(Duration::from_millis(300)) {
        last = u.stats;
    }
    let turns = last.turns - before.turns;
    let cpu = last.turn_cpu - before.turn_cpu;
    println!(
        "{feeds} feeds of 16 KiB: {turns} turns, {:?} CPU per feed (lock turns only)",
        cpu / feeds
    );
    w.stop().expect("clean stop");
}
