//! Cost of the search maintainer: the parse thread with the maintainer always
//! on, the chunk store with the real zstd codec, the catch-up and the full
//! query over `seq` and log-like history, and a hundred panes. CPU time from
//! `/proc` wherever a thread's work is measured; the wall figures are the
//! ones a gate states in seconds. Printed as evidence with the threshold each
//! figure is read against.
//!
//! Run, one at a time, nothing else heavy running (the 30M cases keep about
//! 1 GiB resident):
//! `cargo test --release -p tililix-term --test search_maintainer_cost -- --ignored --nocapture --test-threads=1 <name>`

mod perf_common;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use perf_common::{workloads, Usage};
use tililix_core::bench::LockSite;
use tililix_core::search::store::{Store, CHUNK_TARGET};
use tililix_engine::storage::batch::{MaintainBudget, WorkRemaining};
use tililix_engine::storage::{BlockCache, ScreenKey, WidthStep, DEFAULT_CACHE_BYTES};
use tililix_pty::eventfd::EventFd;
use tililix_pty::writer::{PtyWriter, WriteSignal};
use tililix_pty::Launch;
use tililix_term::codec::ZstdCodec;
use tililix_term::events::AppliedEvent;
use tililix_term::maintainer::{Command, Config, Event, Hook, Maintainer};
use tililix_term::parse::{ParseConfig, ParseIo, ParseThread};
use tililix_term::shared::TerminalShared;
use tililix_term::term::{Term, TermConfig};
use tililix_term::wake::WakeSink;

/// A 24x80 pane keeping every line it is fed (the history budget's own byte cap aside).
fn unlimited_term() -> Term {
    Term::new(TermConfig {
        scrollback_lines: usize::MAX,
        ..TermConfig::test(24, 80)
    })
    .expect("term")
}

/// Runs the idle maintenance (compression, width scans) until it has nothing left.
fn maintain_to_the_end(term: &mut Term) {
    for _ in 0..80_000_000u32 {
        if term.maintain(MaintainBudget::IDLE) == WorkRemaining::NONE {
            return;
        }
    }
    panic!("a pass that never ends");
}

/// Longest a measured wait may take.
const DEADLINE: Duration = Duration::from_secs(1_800);

/// Sleeps until `cond` holds; panics at `DEADLINE`.
fn wait_until(what: &str, cond: impl FnMut() -> bool) {
    tililix_term::maintainer::wait_until(what, DEADLINE, cond);
}

fn rss_kib() -> u64 {
    perf_common::status_kib("VmRSS")
}

fn peak_kib() -> u64 {
    perf_common::status_kib("VmHWM")
}

/// Threads of this process, from `/proc/self/status`.
fn thread_count() -> usize {
    std::fs::read_to_string("/proc/self/status")
        .expect("status")
        .lines()
        .find_map(|l| l.strip_prefix("Threads:")?.trim().parse().ok())
        .expect("Threads line")
}

fn secs(d: Duration) -> f64 {
    d.as_secs_f64()
}

fn cpu_secs(u: Usage) -> f64 {
    u.user + u.sys
}

/// Summed usage of this process's threads whose `comm` (cut to 15 bytes) satisfies `pick`.
fn threads_usage(pick: impl Fn(&str) -> bool) -> Usage {
    let mut sum = Usage::default();
    for entry in std::fs::read_dir("/proc/self/task")
        .expect("task dir")
        .flatten()
    {
        let Ok(name) = std::fs::read_to_string(entry.path().join("comm")) else {
            continue;
        };
        if !pick(name.trim()) {
            continue;
        }
        if let Some(tid) = entry.file_name().to_str() {
            if let Some(u) = Usage::read(&format!("self/task/{tid}")) {
                sum.add(u);
            }
        }
    }
    sum
}

/// CPU of the maintainer threads so far.
fn maintainer_usage() -> Usage {
    threads_usage(|n| n.starts_with("search-maintain"))
}

// ---------------------------------------------------------------------------
// Gate 5: the parse path with the maintainer on, against the same path without.

struct ChannelWake(Sender<()>);

impl WakeSink for ChannelWake {
    fn wake(&self) {
        let _ = self.0.send(());
    }
}

/// One run's figures.
#[derive(Clone, Copy)]
struct Run {
    wall: f64,
    parse_cpu: f64,
    maintainer_cpu: f64,
    turns: u64,
    longest_turn_us: u64,
}

/// `cat` of `path` through a real PTY into a pane with unlimited history,
/// with a maintainer poked on every wake when `with_maintainer`.
fn one_run(path: &str, with_maintainer: bool) -> Run {
    let argv: Vec<std::ffi::OsString> = ["cat", path].iter().map(Into::into).collect();
    let launch = Launch::command(&argv, std::path::Path::new("/")).expect("cat resolves");
    let env: Vec<_> = std::env::vars_os().collect();
    let process = tililix_pty::spawn_pty(&launch, &env, 80, 24, 0, 0).expect("spawn");
    let shared = TerminalShared::new(unlimited_term());
    let maintainer = with_maintainer
        .then(|| Maintainer::spawn(shared.clone(), Box::new(|_: Event| {})).expect("maintainer"));
    let wakeup = Arc::new(EventFd::new().expect("eventfd"));
    let signal: Arc<dyn WriteSignal> = wakeup.clone();
    let writer = Arc::new(PtyWriter::new(process.master(), signal));
    let (tx, wakes) = mpsc::channel();
    let started = Instant::now();
    let parse = ParseThread::spawn(
        shared.clone(),
        ParseIo {
            master: process.master(),
            writer,
            wakeup,
        },
        ParseConfig {
            pane: 1,
            hostname: "benchhost".into(),
            wake: Arc::new(ChannelWake(tx)),
            tap: None,
            on_started: None,
        },
    )
    .expect("I/O threads start");

    // The last sample of each thread stands once it exits.
    let mut parse_cpu: HashMap<u64, Usage> = HashMap::new();
    let sample = |into: &mut HashMap<u64, Usage>| {
        for entry in std::fs::read_dir("/proc/self/task")
            .expect("task dir")
            .flatten()
        {
            let Ok(name) = std::fs::read_to_string(entry.path().join("comm")) else {
                continue;
            };
            if name.trim() != "tililix-parse" && !name.trim().starts_with("tililix-parse") {
                continue;
            }
            if let Some(tid) = entry
                .file_name()
                .to_str()
                .and_then(|t| t.parse::<u64>().ok())
            {
                if let Some(u) = Usage::read(&format!("self/task/{tid}")) {
                    into.insert(tid, u);
                }
            }
        }
    };
    let deadline = Instant::now() + Duration::from_secs(120);
    'run: loop {
        sample(&mut parse_cpu);
        match wakes.recv_timeout(Duration::from_millis(20)) {
            Ok(()) => {
                if let Some(m) = &maintainer {
                    m.poke();
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                assert!(Instant::now() < deadline, "the payload did not finish");
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => panic!("the parse thread ended early"),
        }
        for event in shared.begin_wake_apply().into_ordered() {
            if event == AppliedEvent::Exited {
                break 'run;
            }
        }
    }
    let wall = secs(started.elapsed());
    sample(&mut parse_cpu);
    let maintainer_cpu = cpu_secs(maintainer_usage());
    let (turns, longest_turn_us) = maintainer
        .as_ref()
        .map_or((0, 0), |m| (m.stats().turns, m.stats().longest_turn_us));
    parse.shutdown();
    drop(maintainer);
    drop(process);
    Run {
        wall,
        parse_cpu: parse_cpu.values().map(|u| cpu_secs(*u)).sum(),
        maintainer_cpu,
        turns,
        longest_turn_us,
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn parse_path_with_the_maintainer_on() {
    let dir = std::env::temp_dir();
    for (name, bytes) in workloads() {
        let path = dir.join(format!("tililix-maintcost-{}-{name}", std::process::id()));
        std::fs::write(&path, &bytes).expect("payload written");
        let path_str = path.to_str().expect("UTF-8 temp path");
        // Interleaved, so a drifting machine hits both alike.
        let (mut off, mut on) = (Vec::new(), Vec::new());
        for _ in 0..9 {
            off.push(one_run(path_str, false));
            on.push(one_run(path_str, true));
        }
        let col = |runs: &[Run], f: fn(&Run) -> f64| median(runs.iter().map(f).collect());
        let (cpu_off, cpu_on) = (col(&off, |r| r.parse_cpu), col(&on, |r| r.parse_cpu));
        let (wall_off, wall_on) = (col(&off, |r| r.wall), col(&on, |r| r.wall));
        println!("{name} (64 MiB, unlimited history, median of 9 interleaved runs):");
        println!(
            "  parse thread CPU: {cpu_off:.3} s without, {cpu_on:.3} s with the maintainer = {:+.1} % (gate: <= +3 %)",
            (cpu_on / cpu_off - 1.0) * 100.0
        );
        println!(
            "  wall to the last byte: {wall_off:.3} s without, {wall_on:.3} s with = output keeps {:.1} % of its speed (gate: >= 94 %)",
            wall_off / wall_on * 100.0
        );
        println!(
            "  maintainer: CPU {:.3} s, {} turns, longest lock hold {} us (last run)",
            col(&on, |r| r.maintainer_cpu),
            on.last().expect("a run").turns,
            on.last().expect("a run").longest_turn_us
        );
        let _ = std::fs::remove_file(&path);
    }
}

// ---------------------------------------------------------------------------
// Gates 6 and 7: chunk size, ratio, decode and seal latency with the real codec.

/// Log-like text: timestamp, level, worker, path, hex id, status, latency, user.
fn log_line(n: u64, rng: &mut u64) -> String {
    let mut next = |m: u64| {
        *rng ^= *rng << 13;
        *rng ^= *rng >> 7;
        *rng ^= *rng << 17;
        *rng % m
    };
    const LEVELS: [&str; 4] = ["info ", "info ", "warn ", "debug"];
    const PATHS: [&str; 6] = [
        "/static/app.js",
        "/api/v2/items",
        "/api/v2/users/self",
        "/healthz",
        "/static/logo.svg",
        "/login",
    ];
    format!(
        "2026-11-16t08:{:02}:{:02}.{:03}z {} worker-pool[{}] {} id={:08x} status={} latency={}ms user=u{}\n",
        (n / 60_000) % 60,
        (n / 1_000) % 60,
        n % 1_000,
        LEVELS[next(4) as usize],
        1_000 + next(8),
        PATHS[next(6) as usize],
        next(1 << 32),
        [200, 200, 200, 304, 404, 500][next(6) as usize],
        next(400),
        next(4_000)
    )
}

#[derive(Clone, Copy)]
enum Kind {
    Seq,
    Logs,
}

impl Kind {
    /// The text of line `n` as the copy stores it: lowercase, a `\n` after.
    fn line(self, n: u64, rng: &mut u64) -> String {
        match self {
            Kind::Seq => format!("{n}\n"),
            Kind::Logs => log_line(n, rng),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Seq => "seq",
            Kind::Logs => "logs",
        }
    }
}

/// 64 MiB of `kind` text.
fn sample_text(kind: Kind) -> Vec<u8> {
    let (mut text, mut rng, mut n) = (Vec::with_capacity(67 << 20), 0x2545_F491_4F6C_DD1Du64, 0);
    while text.len() < 64 << 20 {
        n += 1;
        text.extend_from_slice(kind.line(n, &mut rng).as_bytes());
    }
    let cut = text.iter().rposition(|&b| b == b'\n').expect("a newline") + 1;
    text.truncate(cut);
    text
}

fn percentile(v: &mut [f64], p: usize) -> f64 {
    v.sort_by(f64::total_cmp);
    v[(v.len() * p / 100).min(v.len() - 1)]
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn chunk_ratio_decode_and_seal_latency() {
    println!(
        "chunk target {} KiB, zstd level 1 through the pooled codec",
        CHUNK_TARGET >> 10
    );
    for kind in [Kind::Seq, Kind::Logs] {
        let text = sample_text(kind);
        let mut store = Store::new(1 << 40);
        let mut codec = ZstdCodec;
        let (mut seals, mut at, mut line) = (Vec::new(), 0usize, 0u64);
        let cpu = Usage::this_thread();
        while at < text.len() {
            let mut end = (at + 48 * 1024).min(text.len());
            end = at
                + text[at..end]
                    .iter()
                    .rposition(|&b| b == b'\n')
                    .map_or(0, |i| i + 1);
            if end == at {
                end = text.len();
            }
            let piece = &text[at..end];
            let lines = piece.iter().filter(|&&b| b == b'\n').count() as u64;
            let before = store.chunk_count();
            let began = Instant::now();
            store.append_lines(line, piece, &mut codec).expect("append");
            if store.chunk_count() > before {
                seals.push(began.elapsed().as_secs_f64() * 1e6);
            }
            (at, line) = (end, line + lines);
        }
        let fill = Usage::this_thread().since(cpu);
        let chunks = store.chunk_count();
        let (rows, ratio) = (line, text.len() as f64 / store.bytes() as f64);
        let mut decode = Vec::new();
        let mut out = Vec::new();
        for i in 0..chunks {
            out.clear();
            let began = Instant::now();
            store.decode_chunk(i, &mut codec, &mut out).expect("decode");
            decode.push(began.elapsed().as_secs_f64() * 1e6);
        }
        let mb_s = text.len() as f64 / 1e6 / (decode.iter().sum::<f64>() / 1e6);
        println!(
            "{}: {rows} lines, {chunks} chunks, ratio {ratio:.2}x (prototype at 64 KiB: seq 12.60x, logs 5.72x; gate: seq >= 4x, logs >= 8x, the logs figure accepted at 5.7x)",
            kind.name()
        );
        println!(
            "  compress+append CPU {:.3} us/line (prototype: 0.022 us/row seq, 0.26 us/row logs); seal call p50 {:.0} us, p99 {:.0} us, max {:.0} us ({} seals)",
            cpu_secs(fill) * 1e6 / rows as f64,
            percentile(&mut seals.clone(), 50),
            percentile(&mut seals.clone(), 99),
            percentile(&mut seals, 100),
            decode.len()
        );
        println!(
            "  decode per chunk p50 {:.1} us, p99 {:.1} us; {mb_s:.0} MB/s (prototype: seq 78-85 us, logs 62-69 us per 64 KiB chunk; gate: within 10 %)",
            percentile(&mut decode.clone(), 50),
            percentile(&mut decode, 99)
        );
    }

    // Seal latency with eight panes sealing at once (the pool holds two contexts).
    let text = Arc::new(sample_text(Kind::Logs));
    let latencies: Vec<Vec<f64>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let text = text.clone();
                s.spawn(move || {
                    let (mut store, mut codec) = (Store::new(1 << 40), ZstdCodec);
                    let (mut at, mut line, mut seals) = (0usize, 0u64, Vec::new());
                    while at < text.len() / 4 {
                        let mut end = (at + 48 * 1024).min(text.len());
                        end = at
                            + text[at..end]
                                .iter()
                                .rposition(|&b| b == b'\n')
                                .map_or(0, |i| i + 1);
                        let piece = &text[at..end];
                        let lines = piece.iter().filter(|&&b| b == b'\n').count() as u64;
                        let before = store.chunk_count();
                        let began = Instant::now();
                        store.append_lines(line, piece, &mut codec).expect("append");
                        if store.chunk_count() > before {
                            seals.push(began.elapsed().as_secs_f64() * 1e6);
                        }
                        (at, line) = (end, line + lines);
                    }
                    seals
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("sealer"))
            .collect()
    });
    let mut all: Vec<f64> = latencies.into_iter().flatten().collect();
    println!(
        "8 sealers on the pool of 2: {} seals, wall latency p50 {:.0} us, p99 {:.0} us, max {:.0} us (prototype: p50 291 us, p99 21159 us; gate: p99 <= 20 ms)",
        all.len(),
        percentile(&mut all.clone(), 50),
        percentile(&mut all.clone(), 99),
        percentile(&mut all, 100)
    );
}

// ---------------------------------------------------------------------------
// Gates 8 and 9: the catch-up and the full query over a built history.

/// A terminal of `lines` lines of `kind` (history compressed), and the bytes
/// the copy will hold for them (lowercase text, one `\n` per line).
fn build(kind: Kind, lines: u64) -> (Term, u64) {
    let mut term = unlimited_term();
    let (mut rng, mut plain) = (0x2545_F491_4F6C_DD1Du64, 0u64);
    let mut chunk = String::with_capacity(5 << 20);
    let mut n = 0;
    while n < lines {
        chunk.clear();
        while chunk.len() < (4 << 20) && n < lines {
            n += 1;
            let text = kind.line(n, &mut rng);
            plain += text.len() as u64;
            chunk.push_str(&text[..text.len() - 1]);
            chunk.push_str("\r\n");
        }
        term.feed(chunk.as_bytes());
    }
    maintain_to_the_end(&mut term);
    (term, plain)
}

/// Fills the copy of a history of `lines` lines, then runs a full query that matches nothing.
fn fill_and_query(kind: Kind, lines: u64) {
    println!("=== {} {lines} lines ===", kind.name());
    let built = Instant::now();
    let (term, plain) = build(kind, lines);
    println!(
        "built in {:.1} s, RSS {:.0} MiB, peak {:.0} MiB",
        secs(built.elapsed()),
        rss_kib() as f64 / 1024.0,
        peak_kib() as f64 / 1024.0
    );
    let shared = TerminalShared::new(term);
    let (history_rows, kept_lines) = shared
        .with_terminal(LockSite::Other, |t| {
            let e = t.engine_mut();
            let snap = e.history_snapshot();
            let st = e.screens().get(ScreenKey::Primary).history_state();
            let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
            loop {
                if let Ok(rc) = snap.total_rows(80, &mut cache) {
                    if rc.exact {
                        return (rc.rows, st.frozen_end.get() - st.first_line.get());
                    }
                }
                snap.advance_widths(
                    80,
                    WidthStep {
                        max_scan_bytes: 1 << 24,
                    },
                );
            }
        })
        .expect("lock");
    let (tx, rx) = mpsc::channel();
    // A ceiling that keeps every line of the largest log history: the default is a quarter of the
    // terminal's cap, which the query gate is not about.
    let cfg = Config {
        ceiling_bytes: Some(2 << 30),
        ..Config::default()
    };
    let before = maintainer_usage();
    let began = Instant::now();
    let m = Maintainer::spawn_with(
        shared.clone(),
        Box::new(move |e| {
            let _ = tx.send(e);
        }),
        cfg,
    )
    .expect("maintainer");
    m.poke();
    std::thread::yield_now();
    wait_until("the copy catches up", || m.settled());
    let fill_wall = secs(began.elapsed());
    let fill_cpu = cpu_secs(maintainer_usage().since(before));
    let stats = m.stats();
    // The terminal may have dropped the oldest lines: the copy holds the newest `kept_lines`.
    let held = (plain as f64 * kept_lines as f64 / lines as f64) as u64;
    println!(
        "catch-up: {kept_lines} lines ({history_rows} rows) kept by the terminal, copy read {} lines, {} chunks, {:.1} MiB for {:.1} MiB of text = ratio {:.1}x",
        stats.lines_read,
        stats.chunks,
        stats.copy_bytes as f64 / (1 << 20) as f64,
        held as f64 / (1 << 20) as f64,
        held as f64 / stats.copy_bytes.max(1) as f64
    );
    println!(
        "  maintainer CPU {fill_cpu:.2} s = {:.2} us/line, {:.2} us/row (gate: <= 4 us/row; 5M lines <= 20 s CPU), wall {fill_wall:.1} s, {} turns, longest lock hold {} us wall / {} us CPU, overlong {}",
        fill_cpu * 1e6 / kept_lines as f64,
        fill_cpu * 1e6 / history_rows as f64,
        stats.turns,
        stats.longest_turn_us,
        stats.longest_turn_cpu_us,
        stats.overlong_turns
    );
    assert_eq!(
        stats.overlong_turns, 0,
        "no turn used more than 3x the budget of CPU under the lock"
    );
    println!(
        "  RSS {:.0} MiB, peak {:.0} MiB",
        rss_kib() as f64 / 1024.0,
        peak_kib() as f64 / 1024.0
    );

    // The full query: a needle nobody wrote, so every chunk is decoded and scanned.
    let before = maintainer_usage();
    let began = Instant::now();
    let generation = m.set_needle(b"zzzz-never-written".to_vec());
    wait_until("the query settles", || m.settled());
    let wall = secs(began.elapsed());
    let cpu = cpu_secs(maintainer_usage().since(before));
    let matches = rx
        .try_iter()
        .filter_map(|e| match e {
            Event::Matches(u) if u.generation == generation => Some(u.matches.len()),
            _ => None,
        })
        .last();
    println!(
        "full query (no match): wall {wall:.3} s, maintainer CPU {cpu:.3} s, {} scan steps, matches posted {matches:?} (gate: <= 0.3 s)",
        m.stats().scan_steps
    );
    // A second pass over the same copy, as a changed needle is.
    let began = Instant::now();
    m.set_needle(b"zzzz-never-written-2".to_vec());
    wait_until("the second query settles", || m.settled());
    println!("  second query: wall {:.3} s", secs(began.elapsed()));
    println!(
        "peak RSS of the whole run: {:.0} MiB",
        peak_kib() as f64 / 1024.0
    );
    drop(m);
}

#[test]
#[ignore = "5M lines; run alone in release"]
fn fill_and_query_5m_seq_lines() {
    fill_and_query(Kind::Seq, 5_000_000);
}

#[test]
#[ignore = "10M lines; run alone in release"]
fn fill_and_query_10m_seq_lines() {
    fill_and_query(Kind::Seq, 10_000_000);
}

#[test]
#[ignore = "3M log lines; run alone in release"]
fn fill_and_query_3m_log_lines() {
    fill_and_query(Kind::Logs, 3_000_000);
}

#[test]
#[ignore = "10M log lines; run alone in release"]
fn fill_and_query_10m_log_lines() {
    fill_and_query(Kind::Logs, 10_000_000);
}

#[test]
#[ignore = "30M lines; run alone in release, after the smaller ones"]
fn fill_and_query_30m_seq_lines() {
    fill_and_query(Kind::Seq, 30_000_000);
}

// ---------------------------------------------------------------------------
// Gate 9b: the edit path at scale.

/// A settled copy of two million `seq` lines, then a chunk rewritten (a corrupted frame re-read
/// by an edit) at the oldest, middle and newest end, then width and height resizes with the lazy
/// reflow run to its end. Prints the time to settle, the maintainer CPU and the lines re-read per
/// step: the cost of an edit must follow its size, not the history's.
#[test]
#[ignore = "2M lines; run alone in release"]
fn edits_and_resizes_at_scale() {
    let (term, _) = build(Kind::Seq, 2_000_000);
    let shared = TerminalShared::new(term);
    let m = Maintainer::spawn_with(
        shared.clone(),
        Box::new(|_: Event| {}),
        Config {
            ceiling_bytes: Some(2 << 30),
            ..Config::default()
        },
    )
    .expect("maintainer");
    m.poke();
    std::thread::yield_now();
    wait_until("the copy catches up", || m.settled());
    let chunks = m.stats().chunks as usize;
    let step = |label: &str, act: &dyn Fn()| {
        let (before, stats) = (maintainer_usage(), m.stats());
        let began = Instant::now();
        act();
        m.poke();
        std::thread::yield_now();
        wait_until(label, || m.settled());
        let now = m.stats();
        println!(
            "{label}: wall {:.3} s, maintainer CPU {:.3} s, {} lines re-read, {} turns, {} clears, longest turn {} us, overlong {}",
            secs(began.elapsed()),
            cpu_secs(maintainer_usage().since(before)),
            now.lines_read - stats.lines_read,
            now.turns - stats.turns,
            now.clears - stats.clears,
            now.longest_turn_us,
            now.overlong_turns
        );
    };
    for (label, at) in [
        ("rewrite, oldest chunk", 1),
        ("rewrite, middle chunk", chunks / 2),
        ("rewrite, newest chunk", chunks.saturating_sub(2)),
    ] {
        step(label, &|| {
            let (tx, rx) = mpsc::channel();
            m.send(Command::Hook(Hook::CorruptChunk(at, tx)));
            assert!(rx.recv().expect("reply"), "chunk {at} is packed");
            // A scan reaches the corrupt chunk and asks for its lines again.
            m.set_needle(b"zzzz-never-written".to_vec());
        });
    }
    for (rows, cols) in [(24_u16, 50_u16), (10, 50), (30, 120), (24, 80)] {
        step(&format!("resize to {rows}x{cols}"), &|| {
            shared
                .with_terminal(LockSite::Other, |t| t.resize(rows, cols).expect("resize"))
                .expect("lock");
        });
    }
    step("idle maintenance to its end", &|| {
        shared
            .with_terminal(LockSite::Other, maintain_to_the_end)
            .expect("lock");
    });
    drop(m);
}

// ---------------------------------------------------------------------------
// Gate 10: a hundred panes.

#[test]
#[ignore = "100 panes; run alone in release"]
fn a_hundred_panes_idle_rss_and_simultaneous_flood() {
    let (rss0, threads0) = (rss_kib(), thread_count());
    let terms: Vec<Arc<TerminalShared>> = (0..100)
        .map(|_| TerminalShared::new(unlimited_term()))
        .collect();
    println!(
        "  of which the 100 terminals alone: RSS +{} KiB",
        rss_kib().saturating_sub(rss0)
    );
    let panes: Vec<(Arc<TerminalShared>, Maintainer)> = terms
        .into_iter()
        .map(|shared| {
            let m = Maintainer::spawn(shared.clone(), Box::new(|_: Event| {})).expect("maintainer");
            (shared, m)
        })
        .collect();
    for (_, m) in &panes {
        m.poke();
    }
    wait_until("every idle maintainer settles", || {
        panes.iter().all(|(_, m)| m.settled())
    });
    println!(
        "100 idle panes (empty terminals): +{} threads, RSS +{} KiB (gate: <= 8 MiB idle)",
        thread_count() - threads0,
        rss_kib().saturating_sub(rss0)
    );

    // Every pane floods at once; the test thread plays 100 parse threads in turn.
    let flood_began = Instant::now();
    let mut last_turns = vec![0u64; 100];
    let mut last_at = vec![flood_began; 100];
    let mut worst_gap = vec![Duration::ZERO; 100];
    let mut line = String::new();
    for round in 0..40u32 {
        for (i, (shared, m)) in panes.iter().enumerate() {
            line.clear();
            for k in 0..500u32 {
                let _ = write!(
                    line,
                    "pane {i} round {round} line {k} the quick brown fox\r\n"
                );
            }
            {
                let mut guard = shared.lock().expect("lock");
                guard.feed(line.as_bytes());
                guard.note_fed(line.len());
                guard.release();
            }
            m.poke();
            let turns = m.stats().turns;
            let now = Instant::now();
            if turns > last_turns[i] {
                worst_gap[i] = worst_gap[i].max(now - last_at[i]);
                (last_turns[i], last_at[i]) = (turns, now);
            }
        }
    }
    wait_until("every flooded pane settles", || {
        panes.iter().all(|(_, m)| m.settled())
    });
    let total = flood_began.elapsed();
    for (i, (_, m)) in panes.iter().enumerate() {
        let turns = m.stats().turns;
        if turns > last_turns[i] {
            worst_gap[i] = worst_gap[i].max(Instant::now() - last_at[i]);
        }
    }
    let mut gaps: Vec<f64> = worst_gap.iter().map(|d| secs(*d)).collect();
    let turns: Vec<u64> = panes.iter().map(|(_, m)| m.stats().turns).collect();
    let overlong: u64 = panes.iter().map(|(_, m)| m.stats().overlong_turns).sum();
    println!(
        "flood of 100 panes x 20000 lines, all settled after {:.1} s: longest wait between two turns of one pane {:.2} s (gate: <= 5 s), median pane {:.2} s; turns per pane min {} max {}; overlong turns {overlong}; permit peak {}",
        secs(total),
        percentile(&mut gaps.clone(), 100),
        percentile(&mut gaps, 50),
        turns.iter().min().expect("panes"),
        turns.iter().max().expect("panes"),
        tililix_term::maintainer::Permits::shared().peak()
    );
    println!(
        "RSS {:.0} MiB, peak {:.0} MiB, {} threads",
        rss_kib() as f64 / 1024.0,
        peak_kib() as f64 / 1024.0,
        thread_count()
    );
    assert!(thread_count() <= threads0 + 100 + 2, "one thread per pane");
    assert!(
        tililix_term::maintainer::Permits::shared().peak() <= 2,
        "the process-wide permits admit two catch-ups at once"
    );
}
