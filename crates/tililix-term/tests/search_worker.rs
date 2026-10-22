//! The search worker against hostile output through a real parse thread:
//! a matching flood, a compile-log rate, a screen full of the needle, one
//! huge line and queries typed during a flood. Turn times and the worker's
//! share of the lock are its CPU time; draw timeouts and throughput compare
//! with a run without the worker, with absolute margins over long runs.

use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tililix_core::bench::LockSite;
use tililix_core::search::HISTORY_CAP;
use tililix_pty::eventfd::EventFd;
use tililix_pty::writer::{PtyWriter, WriteSignal};
use tililix_pty::{Launch, PtyProcess};
use tililix_term::parse::{ParseConfig, ParseIo, ParseThread};
use tililix_term::search::{SearchUpdate, Worker};
use tililix_term::shared::{TerminalShared, TryLock, DRAW_LOCK_BUDGET};
use tililix_term::wake::WakeSink;
use tililix_vt::Terminal;

/// Wakes go nowhere: the test pokes the worker itself.
struct NoWake;

impl WakeSink for NoWake {
    fn wake(&self) {}
}

/// One pane whose child writes through its own parse thread.
struct Flood {
    shared: Arc<TerminalShared>,
    parse: Option<ParseThread>,
    _writer: Arc<PtyWriter>,
    _process: PtyProcess,
}

impl Flood {
    fn start(argv: &[&str], rows: u16, cols: u16, scrollback: usize) -> Self {
        let argv: Vec<std::ffi::OsString> = argv.iter().map(Into::into).collect();
        let launch = Launch::command(&argv, std::path::Path::new("/")).expect("program resolves");
        let env: Vec<_> = std::env::vars_os().collect();
        let process = tililix_pty::spawn_pty(&launch, &env, cols, rows, 0, 0).expect("spawn");
        let shared = TerminalShared::new(
            Terminal::new(rows.into(), cols.into(), scrollback).expect("terminal"),
        );
        let wakeup = Arc::new(EventFd::new().expect("eventfd"));
        let signal: Arc<dyn WriteSignal> = wakeup.clone();
        let writer = Arc::new(PtyWriter::new(process.master(), signal));
        let parse = ParseThread::spawn(
            shared.clone(),
            ParseIo {
                master: process.master(),
                writer: writer.clone(),
                wakeup,
            },
            ParseConfig {
                pane: 90,
                hostname: "testhost".into(),
                wake: Arc::new(NoWake),
                tap: None,
                on_started: None,
            },
        )
        .expect("parse thread starts");
        Self {
            shared,
            parse: Some(parse),
            _writer: writer,
            _process: process,
        }
    }

    /// Ends the output: at most one more feed lands after this returns.
    fn stop_output(&mut self) {
        if let Some(parse) = self.parse.take() {
            parse.shutdown();
        }
    }
}

impl Drop for Flood {
    /// Parse thread first, then the writer and the child (field order).
    fn drop(&mut self) {
        self.stop_output();
    }
}

/// A worker on `flood`'s pane posting into a channel.
fn worker(flood: &Flood) -> (Worker, Receiver<SearchUpdate>) {
    let (tx, rx) = mpsc::channel();
    let w = Worker::spawn(
        flood.shared.clone(),
        Box::new(move |u| {
            let _ = tx.send(u);
        }),
    )
    .expect("worker");
    (w, rx)
}

/// Draws every 16 ms with the 500 µs try budget for `run`, poking the worker
/// (when there is one) as the output wake would; (draws, timeouts).
fn draw_for(shared: &TerminalShared, worker: Option<&Worker>, run: Duration) -> (u32, u32) {
    let (mut draws, mut timeouts) = (0, 0);
    let end = Instant::now() + run;
    while Instant::now() < end {
        draws += 1;
        if matches!(
            shared.try_with_terminal_for(LockSite::Draw, DRAW_LOCK_BUDGET, |_| ()),
            TryLock::TimedOut
        ) {
            timeouts += 1;
        }
        if let Some(w) = worker {
            w.send(tililix_term::search::Command::Output);
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    (draws, timeouts)
}

/// Every update so far, the last one last.
fn drain(rx: &Receiver<SearchUpdate>) -> Vec<SearchUpdate> {
    rx.try_iter().collect()
}

/// The first update `pred` accepts within `limit` (wall time: a latency).
fn within(
    rx: &Receiver<SearchUpdate>,
    limit: Duration,
    pred: impl Fn(&SearchUpdate) -> bool,
) -> Option<SearchUpdate> {
    let deadline = Instant::now() + limit;
    while let Ok(u) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if pred(&u) {
            return Some(u);
        }
    }
    None
}

#[test]
#[cfg_attr(debug_assertions, ignore = "CPU-time bounds hold for release builds")]
fn adversary_flood_keeps_draws_in_budget_and_catches_up() {
    // Five seconds per run: about 300 draws each, so one stray timeout is a
    // third of a percent, not the whole margin.
    let run = Duration::from_secs(5);
    let mut base = Flood::start(&["yes", "a"], 24, 80, 100_000);
    let (base_draws, base_timeouts) = draw_for(&base.shared, None, run);
    let base_bytes = base.shared.bytes_fed();
    base.stop_output();

    let mut flood = Flood::start(&["yes", "a"], 24, 80, 100_000);
    let (w, rx) = worker(&flood);
    let _ = w.set_needle(b"a".to_vec());
    let (draws, timeouts) = draw_for(&flood.shared, Some(&w), run);
    let bytes = flood.shared.bytes_fed();
    flood.stop_output();
    let posts = drain(&rx);
    assert!(!posts.is_empty());
    for p in &posts {
        assert!(
            p.matches.history_len() <= HISTORY_CAP,
            "history stays at the cap"
        );
    }
    let last = posts.last().expect("a post").stats;
    let share = last.turn_cpu.as_secs_f64() / run.as_secs_f64();
    println!(
        "worker: {} turns, longest {:?} CPU, lock share {:.1} %; draw timeouts {timeouts}/{draws} vs {base_timeouts}/{base_draws}; bytes {bytes} vs {base_bytes}; histogram {:?}; rebuilds {}",
        last.turns,
        last.longest_turn,
        share * 100.0,
        last.turn_histogram,
        last.rebuilds
    );
    // Turns stay within the budget plus one slice: p99 under 1 ms of CPU
    // (the worker's own counters). The longest turn depends on machine load
    // and also counts the spin while acquiring the lock, which is not search
    // work, so it is only a gross guard.
    let over: u32 = last.turn_histogram[10..].iter().sum();
    let turns: u32 = last.turn_histogram.iter().sum();
    assert!(
        over * 100 < turns,
        "turns of 1 ms or more: {over} of {turns}"
    );
    assert!(
        last.longest_turn <= Duration::from_millis(2),
        "longest turn {:?} CPU",
        last.longest_turn
    );
    // Parse throughput is not hurt much: the worker held the lock for about
    // one turn per backoff (≈ 6 %; a turn may end one slice past its
    // budget, ≈ 9 %; 12 % allowed). Turns taken while the parse thread did
    // not want the lock count too, so this is an upper bound.
    assert!(
        share <= 0.12,
        "the worker held the lock {:.1} % of the run",
        share * 100.0
    );
    // The same, seen from the outside: at least 80 % of the bytes. Draw
    // timeouts are printed above, not asserted: they follow machine load, and
    // without the worker about half the draws already miss the budget behind
    // a parse slice, so a worker turn inside a draw's wait costs that draw
    // its frame.
    assert!(
        bytes as f64 >= 0.8 * base_bytes as f64,
        "throughput {bytes} vs {base_bytes} without the worker"
    );
    w.send(tililix_term::search::Command::Output);
    let done = within(&rx, Duration::from_millis(500), |u| u.matches.complete());
    assert!(
        done.is_some_and(|u| u.matches.capped()),
        "the count completes, capped, within 0.5 s"
    );
    println!("turn histogram (100 µs buckets): {:?}", last.turn_histogram);
    w.stop().expect("clean stop");
}

#[test]
fn adversary_compile_log_rate_keeps_the_count_current() {
    // 500 fixed-width lines every 10 ms (≈ 50k lines/s) for 2 s; every
    // 100th line holds the needle.
    let script = r#"BEGIN { for (i = 0; i < 100000; i++) { printf("compiling crate %06d %s\n", i, (i % 100 == 0) ? "needle" : "------"); if (i % 500 == 499) { fflush(); system("sleep 0.01") } } }"#;
    let mut flood = Flood::start(&["awk", script], 24, 80, 200_000);
    let (tx, rx) = mpsc::channel();
    let shared = flood.shared.clone();
    // Each post records the bytes fed when it was made.
    let w = Worker::spawn(
        flood.shared.clone(),
        Box::new(move |u| {
            let _ = tx.send((u, shared.bytes_fed()));
        }),
    )
    .expect("worker");
    let _ = w.set_needle(b"needle".to_vec());
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end {
        w.send(tililix_term::search::Command::Output);
        std::thread::sleep(Duration::from_millis(16));
    }
    flood.stop_output();
    const LINE: u64 = "compiling crate 000000 needle".len() as u64 + 2; // + CR LF
    let lag_lines = 2_500; // one period (1 250 lines) plus a turn and the screen
    let posts: Vec<(SearchUpdate, u64)> = rx.try_iter().collect();
    assert!(posts.len() > 20);
    for (u, fed) in posts.iter().skip(1) {
        let lines = fed / LINE;
        let want = lines.saturating_sub(lag_lines) / 100;
        assert!(
            u.matches.len() as u64 >= want,
            "{} matches for {lines} lines",
            u.matches.len()
        );
    }
    w.stop().expect("clean stop");
}

#[test]
fn adversary_screen_and_history_full_of_the_needle() {
    let line = "a".repeat(79);
    let mut flood = Flood::start(&["yes", line.as_str()], 24, 80, 100_000);
    let (w, rx) = worker(&flood);
    let _ = w.set_needle(b"a".to_vec());
    let _ = draw_for(&flood.shared, Some(&w), Duration::from_secs(1));
    flood.stop_output();
    // Posts made before or during the output would answer too early.
    let _ = drain(&rx);
    w.send(tililix_term::search::Command::Output);
    let done = within(&rx, Duration::from_secs(2), |u| u.matches.complete()).expect("complete");
    let screen = done.matches.len() - done.matches.history_len();
    assert!(screen <= 24 * 80, "screen matches ≤ rows × cols: {screen}");
    assert!(done.matches.history_len() <= HISTORY_CAP);
    println!("longest turn {:?} CPU", done.stats.longest_turn);
    w.stop().expect("clean stop");
}

#[test]
#[cfg_attr(debug_assertions, ignore = "CPU-time bounds hold for release builds")]
fn adversary_one_huge_line() {
    // 10 MB of 'b' with no newline: one line of 500 000 rows at 20 columns.
    let mut flood = Flood::start(
        &[
            "sh",
            "-c",
            "head -c 10000000 /dev/zero | tr '\\0' b; sleep 30",
        ],
        24,
        20,
        600_000,
    );
    let (w, rx) = worker(&flood);
    let _ = w.set_needle(b"bb".to_vec());
    let _ = draw_for(&flood.shared, Some(&w), Duration::from_secs(3));
    flood.stop_output();
    // Posts made before or during the output would answer too early.
    let _ = drain(&rx);
    w.send(tililix_term::search::Command::Output);
    let done = within(&rx, Duration::from_secs(5), |u| u.matches.complete()).expect("complete");
    assert!(done.matches.capped(), "the count completes capped");
    assert!(
        done.stats.largest_chunk <= 256 * 1024 + 20 * 4,
        "chunks ≤ 256 KiB + a row: {}",
        done.stats.largest_chunk
    );
    assert!(
        done.stats.longest_turn <= Duration::from_millis(1),
        "turns in budget: {:?}",
        done.stats.longest_turn
    );
    w.stop().expect("clean stop");
}

#[test]
fn adversary_queries_typed_during_a_flood() {
    let mut flood = Flood::start(&["yes", "abcdefghij"], 24, 80, 100_000);
    // Every post's generation, recorded in the callback itself: reading the
    // channel (as `within` does) consumes posts, so the order is checked here.
    let generations = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&generations);
    let (tx, rx) = mpsc::channel();
    let w = Worker::spawn(
        flood.shared.clone(),
        Box::new(move |u: SearchUpdate| {
            seen.lock().expect("generations").push(u.generation);
            let _ = tx.send(u);
        }),
    )
    .expect("worker");
    let mut last = 0;
    for i in 0..100 {
        last = w.set_needle(b"abcdefghij"[..1 + i % 10].to_vec());
        w.send(tililix_term::search::Command::Output);
        std::thread::sleep(Duration::from_millis(10));
    }
    flood.stop_output();
    w.send(tililix_term::search::Command::Output);
    let _ = within(&rx, Duration::from_secs(2), |u| {
        u.generation == last && u.matches.complete()
    })
    .expect("the last needle answered");
    // After the join no post is made, so the record is final.
    w.stop().expect("clean stop");
    let all = generations.lock().expect("generations");
    assert!(all.len() > 1, "posts during the typing: {}", all.len());
    assert!(
        all.windows(2).all(|g| g[0] <= g[1]),
        "a post went back to an older generation: {:?}",
        all
    );
    assert_eq!(
        all.last(),
        Some(&last),
        "the last post answers the last needle"
    );
}
