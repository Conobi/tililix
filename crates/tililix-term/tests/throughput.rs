//! Live parse path: `cat` of a 64 MB payload through a real PTY into the pane's
//! parse thread, with no GTK. Reports each I/O thread's CPU time, faults and
//! reads, so the cost of the path around the engine is visible.
//!
//! Run: `cargo test --release -p tililix-term --test throughput -- --ignored --nocapture --test-threads=1`

mod perf_term;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use perf_term::{workloads, Usage};
use tililix_pty::eventfd::EventFd;
use tililix_pty::writer::{PtyWriter, WriteSignal};
use tililix_pty::Launch;
use tililix_term::events::AppliedEvent;
use tililix_term::parse::{FeedTap, ParseConfig, ParseIo, ParseThread};
use tililix_term::shared::TerminalShared;
use tililix_term::term::{Term, TermConfig};
use tililix_term::wake::WakeSink;

/// How often the test thread samples the I/O threads; a thread's last sample stands once it exits.
const SAMPLE_EVERY: Duration = Duration::from_millis(20);
/// Longest one payload may take before the test fails.
const DEADLINE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct FeedCounter {
    feeds: AtomicU64,
    bytes: AtomicU64,
}

impl FeedTap for FeedCounter {
    fn on_fed(&self, slice: &[u8]) {
        self.feeds.fetch_add(1, Ordering::Relaxed);
        self.bytes.fetch_add(slice.len() as u64, Ordering::Relaxed);
    }
}

struct ChannelWake(Sender<()>);

impl WakeSink for ChannelWake {
    fn wake(&self) {
        let _ = self.0.send(());
    }
}

/// Latest usage of every `tililix-*` thread, keyed by thread id, with its name.
fn sample(into: &mut HashMap<u64, (String, Usage)>) {
    let Ok(dir) = std::fs::read_dir("/proc/self/task") else {
        return;
    };
    for entry in dir.flatten() {
        let Some(tid) = entry
            .file_name()
            .to_str()
            .and_then(|t| t.parse::<u64>().ok())
        else {
            continue;
        };
        let Ok(name) = std::fs::read_to_string(entry.path().join("comm")) else {
            continue;
        };
        let name = name.trim();
        if !name.starts_with("tililix-") {
            continue;
        }
        if let Some(usage) = Usage::read(&format!("self/task/{tid}")) {
            into.insert(tid, (name.to_string(), usage));
        }
    }
}

/// One payload through a fresh pane: per-thread-role usage and the feed count.
fn one_run(path: &str) -> (Vec<(String, Usage)>, u64, u64) {
    let argv: Vec<std::ffi::OsString> = ["cat", path].iter().map(Into::into).collect();
    let launch = Launch::command(&argv, std::path::Path::new("/")).expect("cat resolves");
    let env: Vec<_> = std::env::vars_os().collect();
    let process = tililix_pty::spawn_pty(&launch, &env, 80, 24, 0, 0).expect("spawn");
    let shared = TerminalShared::new(
        Term::new(TermConfig {
            scrollback_lines: 1_000,
            ..TermConfig::test(24, 80)
        })
        .expect("term"),
    );
    let wakeup = Arc::new(EventFd::new().expect("eventfd"));
    let signal: Arc<dyn WriteSignal> = wakeup.clone();
    let writer = Arc::new(PtyWriter::new(process.master(), signal));
    let (tx, wakes) = mpsc::channel();
    let counter = Arc::new(FeedCounter::default());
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
            tap: Some(counter.clone()),
            on_started: None,
        },
    )
    .expect("I/O threads start");

    let mut samples = HashMap::new();
    let deadline = Instant::now() + DEADLINE;
    'run: loop {
        sample(&mut samples);
        match wakes.recv_timeout(SAMPLE_EVERY) {
            Ok(()) => {}
            Err(RecvTimeoutError::Timeout) => {
                assert!(
                    Instant::now() < deadline,
                    "the payload did not finish within {DEADLINE:?}"
                );
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => panic!("the parse thread ended without exiting"),
        }
        for event in shared.begin_wake_apply().into_ordered() {
            if event == AppliedEvent::Exited {
                break 'run;
            }
        }
    }
    sample(&mut samples);
    parse.shutdown();
    drop(process);

    // Fold threads by role: the name without its pane number.
    let mut roles: HashMap<String, Usage> = HashMap::new();
    for (name, usage) in samples.into_values() {
        let role = name
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .trim_end_matches('-');
        roles.entry(role.to_string()).or_default().add(usage);
    }
    let mut roles: Vec<_> = roles.into_iter().collect();
    roles.sort_by(|a, b| a.0.cmp(&b.0));
    (
        roles,
        counter.feeds.load(Ordering::Relaxed),
        counter.bytes.load(Ordering::Relaxed),
    )
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn live_parse_path_cost() {
    let dir = std::env::temp_dir();
    for (name, bytes) in workloads() {
        let path = dir.join(format!("tililix-throughput-{}-{name}", std::process::id()));
        std::fs::write(&path, &bytes).expect("payload written");
        println!("{name}:");
        for _ in 0..3 {
            let (roles, feeds, fed) = one_run(path.to_str().expect("UTF-8 temp path"));
            println!(
                "  {feeds} feeds of {:.0} B",
                fed as f64 / feeds.max(1) as f64
            );
            for (role, usage) in roles {
                println!("    {role}: {usage}");
            }
        }
        let _ = std::fs::remove_file(&path);
    }
}
