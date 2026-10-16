//! The parse loop against a real PTY. A channel-backed `WakeSink` stands in for
//! the GTK main loop, and the test thread applies each batch the way the
//! widget's wake callback does.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tililix_pty::eventfd::EventFd;
use tililix_pty::writer::{PtyWriter, WriteSignal};
use tililix_pty::{Launch, PtyProcess};
use tililix_term::events::AppliedEvent;
use tililix_term::parse::{FeedTap, ParseConfig, ParseIo, ParseThread, FEED_SLICE};
use tililix_term::shared::TerminalShared;
use tililix_term::wake::WakeSink;
use tililix_vt::Terminal;

/// Longest any test waits for the next wake.
const DEADLINE: Duration = Duration::from_secs(30);

/// Counts wakes and forwards each to the test thread. Dropped when the parse
/// thread exits, which disconnects the test's receiver.
struct ChannelWake {
    tx: Sender<()>,
    count: Arc<AtomicUsize>,
}

impl WakeSink for ChannelWake {
    fn wake(&self) {
        self.count.fetch_add(1, Ordering::Relaxed);
        let _ = self.tx.send(());
    }
}

/// Spawns `argv` in `/` on a fresh 80x24 PTY.
fn spawn_child(argv: &[&str]) -> PtyProcess {
    let argv: Vec<std::ffi::OsString> = argv.iter().map(Into::into).collect();
    let launch = Launch::command(&argv, std::path::Path::new("/")).expect("program resolves");
    let env: Vec<_> = std::env::vars_os().collect();
    tililix_pty::spawn_pty(&launch, &env, 80, 24, 0, 0).expect("spawn")
}

/// A file holding `bytes`, removed on drop; `cat <path>` prints it into a pane.
struct Payload(std::path::PathBuf);

impl Payload {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let path =
            std::env::temp_dir().join(format!("tililix-parse-loop-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).expect("payload written");
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().expect("UTF-8 temp path")
    }
}

impl Drop for Payload {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// One pane: the shared terminal, its writer, its parse thread and its child.
struct Pane {
    shared: Arc<TerminalShared>,
    writer: Arc<PtyWriter>,
    parse: Option<ParseThread>,
    wakes: Receiver<()>,
    wake_count: Arc<AtomicUsize>,
    process: Option<PtyProcess>,
}

impl Pane {
    fn start(pane: u32, argv: &[&str], tap: Option<Arc<dyn FeedTap>>) -> Self {
        Self::start_with(
            pane,
            Terminal::new(24, 80, 1_000).expect("terminal"),
            argv,
            tap,
            None,
        )
    }

    fn start_with(
        pane: u32,
        term: Terminal,
        argv: &[&str],
        tap: Option<Arc<dyn FeedTap>>,
        on_started: Option<Box<dyn FnOnce(u64) + Send>>,
    ) -> Self {
        let process = spawn_child(argv);
        let shared = TerminalShared::new(term);
        let wakeup = Arc::new(EventFd::new().expect("eventfd"));
        let signal: Arc<dyn WriteSignal> = wakeup.clone();
        let writer = Arc::new(PtyWriter::new(process.master(), signal));
        let (tx, wakes) = mpsc::channel();
        let wake_count = Arc::new(AtomicUsize::new(0));
        let wake = Arc::new(ChannelWake {
            tx,
            count: wake_count.clone(),
        });
        let parse = ParseThread::spawn(
            shared.clone(),
            ParseIo {
                master: process.master(),
                writer: writer.clone(),
                wakeup,
            },
            ParseConfig {
                pane,
                hostname: "testhost".into(),
                wake,
                tap,
                on_started,
            },
        )
        .expect("parse thread starts");
        Self {
            shared,
            writer,
            parse: Some(parse),
            wakes,
            wake_count,
            process: Some(process),
        }
    }

    /// Applies batches as wakes arrive, until `stop` accepts an event or the
    /// parse thread ends (its wake sink drops). Panics after `DEADLINE` of silence.
    fn pump_until(&self, mut stop: impl FnMut(&AppliedEvent) -> bool) -> Vec<AppliedEvent> {
        let mut seen = Vec::new();
        loop {
            match self.wakes.recv_timeout(DEADLINE) {
                Ok(()) => {}
                Err(RecvTimeoutError::Timeout) => {
                    panic!("no wake within {DEADLINE:?}; saw {seen:?}")
                }
                Err(RecvTimeoutError::Disconnected) => return seen,
            }
            for event in self.shared.begin_wake_apply().into_ordered() {
                let done = stop(&event);
                seen.push(event);
                if done {
                    return seen;
                }
            }
        }
    }

    fn pump_to_exit(&self) -> Vec<AppliedEvent> {
        self.pump_until(|event| *event == AppliedEvent::Exited)
    }
}

impl Drop for Pane {
    /// Same order as the widget: parse thread, then writer (by field drop), then child.
    fn drop(&mut self) {
        if let Some(parse) = self.parse.take() {
            parse.shutdown();
        }
        self.process.take();
    }
}

/// Records each fed slice's length.
#[derive(Default)]
struct SliceTap {
    lens: Mutex<Vec<usize>>,
}

impl FeedTap for SliceTap {
    fn on_fed(&self, slice: &[u8]) {
        self.lens.lock().expect("tap").push(slice.len());
    }
}

/// The nice of this process's thread named `name`, from its /proc stat.
fn task_nice(name: &str) -> Option<i32> {
    let stat = std::fs::read_dir("/proc/self/task")
        .ok()?
        .filter_map(Result::ok)
        .find_map(|task| {
            let comm = std::fs::read_to_string(task.path().join("comm")).ok()?;
            if comm.trim_end() == name {
                std::fs::read_to_string(task.path().join("stat")).ok()
            } else {
                None
            }
        })?;
    stat.rsplit_once(") ")?
        .1
        .split_whitespace()
        .nth(16)?
        .parse()
        .ok()
}

/// The calling thread's nice.
fn own_nice() -> i32 {
    let stat = std::fs::read_to_string("/proc/thread-self/stat").expect("stat");
    stat.rsplit_once(") ")
        .and_then(|(_, rest)| rest.split_whitespace().nth(16))
        .and_then(|nice| nice.parse().ok())
        .expect("nice field")
}

#[test]
fn final_events_precede_exited() {
    let pane = Pane::start(41, &["sh", "-c", "printf '\\033]2;last\\007\\007'"], None);
    let seen = pane.pump_to_exit();
    let at = |wanted: &AppliedEvent| seen.iter().position(|e| e == wanted);
    let exited = at(&AppliedEvent::Exited).expect("exited is applied");
    assert_eq!(exited, seen.len() - 1, "{seen:?}");
    assert!(
        at(&AppliedEvent::Title("last".into())).is_some_and(|t| t < exited),
        "{seen:?}"
    );
    assert!(
        at(&AppliedEvent::Bell).is_some_and(|b| b < exited),
        "{seen:?}"
    );
    assert_eq!(
        seen.iter().filter(|e| **e == AppliedEvent::Exited).count(),
        1
    );
}

#[test]
fn fed_slices_partition_the_output() {
    let payload = Payload::new("slices", &b"y\n".repeat(512 * 1024));
    let tap = Arc::new(SliceTap::default());
    let pane = Pane::start(42, &["cat", payload.path()], Some(tap.clone()));
    pane.pump_to_exit();
    let lens = tap.lens.lock().expect("tap").clone();
    assert!(
        lens.iter().all(|&len| (1..=FEED_SLICE).contains(&len)),
        "{lens:?}"
    );
    // ONLCR turns each \n into \r\n, so the PTY delivers at least the file's size.
    assert!(lens.iter().sum::<usize>() >= 1024 * 1024);
}

/// The wake callback skips its draw when the painted snapshot already holds
/// every feed, so the count must cover each fed slice by the time its wake lands.
#[test]
fn every_fed_slice_is_counted_before_its_wake() {
    let payload = Payload::new("fed-count", &b"y\n".repeat(256 * 1024));
    let tap = Arc::new(SliceTap::default());
    let pane = Pane::start(43, &["cat", payload.path()], Some(tap.clone()));
    pane.pump_to_exit();
    let slices = tap.lens.lock().expect("tap").len();
    assert!(slices > 0);
    assert_eq!(pane.shared.fed_count(), slices as u64);
}

#[test]
fn the_thread_is_named_after_its_pane_and_starts_at_nice_0() {
    let pane = Pane::start(3, &["cat"], None);
    // `cat` waits on stdin, so the parse thread is alive and blocked in poll.
    // A reset from a positive nice is refused without privilege; from 0 or
    // below it lands on 0. The thread names itself and resets its nice as it
    // starts, just after `spawn` returns: yield until both show, up to a
    // generous deadline.
    let expected = own_nice().max(0);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut nice = task_nice("tililix-parse-3");
    while nice != Some(expected) && Instant::now() < deadline {
        std::thread::yield_now();
        nice = task_nice("tililix-parse-3");
    }
    assert_eq!(nice, Some(expected));
    drop(pane);
}

#[test]
fn shutdown_mid_flood_returns_at_once_and_posts_no_exit() {
    let mut pane = Pane::start(43, &["yes"], None);
    for _ in 0..3 {
        pane.wakes
            .recv_timeout(DEADLINE)
            .expect("the flood wakes the owner");
        let _ = pane.shared.begin_wake_apply();
    }
    let start = Instant::now();
    pane.parse.take().expect("running").shutdown();
    assert!(
        start.elapsed() < Duration::from_millis(50),
        "shutdown waited for the thread"
    );
    let late = pane.pump_until(|_| false); // returns once the thread drops its wake sink
    assert!(
        !late.contains(&AppliedEvent::Exited),
        "a stop is not a shell exit: {late:?}"
    );
}

#[test]
fn shutdown_wakes_an_idle_thread() {
    let mut pane = Pane::start(44, &["cat"], None);
    pane.parse.take().expect("running").shutdown();
    let late = pane.pump_until(|_| false);
    assert!(!late.contains(&AppliedEvent::Exited), "{late:?}");
}

use tililix_pty::writer::{Enqueued, REPLY_QUEUE_CAP};

/// A named pipe, removed on drop; a child blocks reading it until the test writes.
struct Gate(std::path::PathBuf);

impl Gate {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("tililix-parse-loop-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let status = std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .expect("mkfifo runs");
        assert!(status.success(), "mkfifo {path:?}");
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().expect("UTF-8 temp path")
    }

    /// Unblocks the child waiting in `read _ < gate`.
    fn open(&self) {
        use std::io::Write;
        let mut fifo = std::fs::OpenOptions::new()
            .write(true)
            .open(&self.0)
            .expect("the child is reading the gate");
        fifo.write_all(b"\n").expect("gate written");
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The child reads nothing until the gate opens, so the kernel buffer fills
/// and the rest of the input waits in the writer's queue.
#[test]
fn queued_input_drains_once_the_child_reads() {
    let gate = Gate::new("input-gate");
    let script = format!(
        "stty raw -echo; printf '\\033]2;ready\\007'; read _ < {}; \
         head -c 262144 >/dev/null; printf '\\033]2;drained\\007'",
        gate.path()
    );
    let pane = Pane::start(45, &["sh", "-c", &script], None);
    pane.pump_until(|e| *e == AppliedEvent::Title("ready".into()));
    let outcome = pane
        .writer
        .write_input(&vec![b'x'; 256 * 1024])
        .expect("write");
    assert_eq!(
        outcome,
        Enqueued::Queued,
        "the child is not reading yet, so the kernel buffer fills"
    );
    assert!(pane.writer.has_pending());
    gate.open();
    let seen = pane.pump_until(|e| *e == AppliedEvent::Title("drained".into()));
    assert!(
        seen.contains(&AppliedEvent::Title("drained".into())),
        "{seen:?}"
    );
    assert!(!pane.writer.has_pending());
}

/// Raw mode, so the line discipline stops accepting input once its buffers are
/// full (canonical mode silently discards an over-long line instead).
#[test]
fn a_reply_flood_with_no_reader_stays_under_the_cap() {
    let payload = Payload::new("da-flood", &b"\x1b[c".repeat(200_000));
    let script = format!("stty raw -echo && cat {}", payload.path());
    let pane = Pane::start(46, &["sh", "-c", &script], None);
    pane.pump_to_exit();
    let stats = pane.writer.stats();
    assert!(stats.reply_high_water <= REPLY_QUEUE_CAP, "{stats:?}");
    assert!(
        stats.replies_dropped > 0,
        "nothing read the replies, so some were dropped: {stats:?}"
    );
}

use tililix_term::events::{
    Notification, MAX_NOTIFICATIONS, NOTIFICATION_BODY_CAP, NOTIFICATION_TITLE_CAP, TITLE_CAP,
};
use tililix_vt::TerminalEvent;

/// Every capped string at up to twice its cap, plus overhead (as in events.rs).
const EVENT_BOUND: usize = 2
    * (TITLE_CAP + MAX_NOTIFICATIONS * (NOTIFICATION_TITLE_CAP + NOTIFICATION_BODY_CAP))
    + 16 * 1024;

/// The events a lone terminal raises for `bytes`.
fn events_of(bytes: &[u8]) -> Vec<TerminalEvent> {
    let mut term = Terminal::new(24, 80, 1_000).expect("terminal");
    let mut events = Vec::new();
    for chunk in bytes.chunks(FEED_SLICE) {
        term.feed(chunk);
        term.drain_events_into(&mut events);
    }
    events
}

/// libghostty at the pinned commit parses OSC 9 into a fixed 2 KiB buffer and
/// drops longer sequences whole, so the multi-MiB bodies raise no event; the
/// near-limit ones arrive whole. The accounting holds whichever it accepts.
#[test]
fn multi_mib_osc_9_bodies_are_capped_and_the_newest_kept() {
    let mut bytes = Vec::new();
    for _ in 0..3 {
        bytes.extend_from_slice(b"\x1b]9;");
        bytes.extend(std::iter::repeat_n(b'a', 3 << 20));
        bytes.push(0x07);
    }
    for _ in 0..3 {
        bytes.extend_from_slice(b"\x1b]9;");
        bytes.extend(std::iter::repeat_n(b'b', 2000));
        bytes.push(0x07);
    }
    for i in 0..20 {
        bytes.extend_from_slice(format!("\x1b]9;n{i}\x07").as_bytes());
    }
    let expected = events_of(&bytes)
        .iter()
        .filter(|e| matches!(e, TerminalEvent::DesktopNotification { .. }))
        .count() as u64;
    assert!(
        expected >= 23,
        "the near-limit bodies are notifications: {expected}"
    );
    let payload = Payload::new("osc9", &bytes);
    let pane = Pane::start(47, &["cat", payload.path()], None);
    let seen = pane.pump_to_exit();
    let notes: Vec<&Notification> = seen
        .iter()
        .filter_map(|e| match e {
            AppliedEvent::Notification(n) => Some(n),
            _ => None,
        })
        .collect();
    assert!(notes
        .iter()
        .all(|n| n.body.len() <= NOTIFICATION_BODY_CAP && n.title.len() <= NOTIFICATION_TITLE_CAP));
    assert_eq!(
        notes.last().map(|n| n.body.as_str()),
        Some("n19"),
        "the newest survives"
    );
    let stats = pane.shared.event_stats();
    assert_eq!(
        notes.len() as u64 + stats.notifications_dropped,
        expected,
        "{stats:?}"
    );
    assert!(stats.high_water_bytes <= EVENT_BOUND, "{stats:?}");
}

#[test]
fn a_bel_flood_rings_at_most_once_per_wake_and_loses_no_count() {
    let bytes = vec![0x07; 1 << 20];
    let expected = events_of(&bytes)
        .iter()
        .filter(|e| **e == TerminalEvent::Bell)
        .count() as u64;
    let payload = Payload::new("bel", &bytes);
    let pane = Pane::start(48, &["cat", payload.path()], None);
    let seen = pane.pump_to_exit();
    let rung = seen.iter().filter(|e| **e == AppliedEvent::Bell).count();
    let wakes = pane.wake_count.load(Ordering::Relaxed);
    assert!(rung <= wakes, "{rung} bells for {wakes} wakes");
    assert_eq!(
        rung as u64 + pane.shared.event_stats().bells_coalesced,
        expected
    );
}

#[test]
fn a_title_flood_applies_only_the_latest_capped_titles() {
    let mut bytes = Vec::new();
    for i in 0..20_000 {
        bytes.extend_from_slice(format!("\x1b]2;title-{i}\x07").as_bytes());
    }
    bytes.extend_from_slice(b"\x1b]2;");
    bytes.extend(std::iter::repeat_n(b'T', 1 << 20));
    bytes.push(0x07);
    bytes.extend_from_slice(b"\x1b]2;title-final\x07");
    let payload = Payload::new("titles", &bytes);
    let pane = Pane::start(49, &["cat", payload.path()], None);
    let seen = pane.pump_to_exit();
    let titles: Vec<&String> = seen
        .iter()
        .filter_map(|e| match e {
            AppliedEvent::Title(t) => Some(t),
            _ => None,
        })
        .collect();
    assert!(
        titles.len() <= pane.wake_count.load(Ordering::Relaxed),
        "one title per wake at most"
    );
    assert!(titles.iter().all(|t| t.len() <= TITLE_CAP));
    assert_eq!(titles.last().map(|t| t.as_str()), Some("title-final"));
    assert!(pane.shared.event_stats().high_water_bytes <= EVENT_BOUND);
}

/// A `side` x `side` RGBA PNG with varied pixels, so decoding does real work.
fn pattern_png(side: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, side, side);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("PNG header");
    let pixels: Vec<u8> = (0..side * side)
        .flat_map(|i| {
            let (x, y) = (i % side, i / side);
            [(x ^ y) as u8, x as u8, y as u8, 255]
        })
        .collect();
    writer.write_image_data(&pixels).expect("PNG data");
    drop(writer);
    out
}

/// Standard base64 with padding.
fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Kitty transmit-and-display of `png`, in 4096-byte chunks as the protocol asks.
fn kitty_png_sequence(png: &[u8]) -> Vec<u8> {
    let encoded = base64(png);
    let chunks: Vec<&[u8]> = encoded.as_bytes().chunks(4096).collect();
    let mut seq = Vec::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        let keys = if i == 0 {
            format!("a=T,f=100,t=d,m={more}")
        } else {
            format!("m={more}")
        };
        seq.extend_from_slice(format!("\x1b_G{keys};").as_bytes());
        seq.extend_from_slice(chunk);
        seq.extend_from_slice(b"\x1b\\");
    }
    seq
}

/// A stack overflow here kills the whole test process, so a crash is a failure.
#[test]
fn a_kitty_png_decodes_on_the_parse_thread_stack() {
    static DECODER: std::sync::Once = std::sync::Once::new();
    DECODER.call_once(tililix_vt::install_png_decoder);
    let mut term = Terminal::new(24, 80, 1_000).expect("terminal");
    tililix_vt::enable_kitty_graphics(&mut term, 64 << 20).expect("kitty graphics");
    let payload = Payload::new("kitty", &kitty_png_sequence(&pattern_png(512)));
    let pane = Pane::start_with(50, term, &["cat", payload.path()], None, None);
    pane.pump_to_exit();
    let images = pane
        .shared
        .with_terminal(tililix_core::bench::LockSite::Other, |t| {
            t.snapshot().kitty().images.len()
        })
        .expect("not nested");
    assert_eq!(images, 1, "the image was decoded and placed");
}

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::OnceLock;
use tililix_core::bench::LockSite;

/// Probes the guards from inside `on_fed` (parse thread, terminal locked), once.
#[derive(Default)]
struct ProbeTap {
    target: OnceLock<(Arc<TerminalShared>, Arc<PtyWriter>)>,
    report: Mutex<Option<Sender<(bool, bool)>>>,
}

impl FeedTap for ProbeTap {
    fn on_fed(&self, _slice: &[u8]) {
        let Some((shared, writer)) = self.target.get() else {
            return;
        };
        let Some(report) = self.report.lock().expect("report").take() else {
            return;
        };
        let nested = catch_unwind(AssertUnwindSafe(|| shared.lock().is_none()));
        let write = catch_unwind(AssertUnwindSafe(|| writer.write_reply(b"x")));
        // Debug: both panic. Release: the nested lock is refused, the write is not checked.
        let nested_ok = match nested {
            Err(_) => cfg!(debug_assertions),
            Ok(refused) => refused && !cfg!(debug_assertions),
        };
        let write_ok = write.is_err() == cfg!(debug_assertions);
        let _ = report.send((nested_ok, write_ok));
    }
}

#[test]
fn the_parse_thread_refuses_a_nested_lock_and_a_write_under_the_lock() {
    let tap = Arc::new(ProbeTap::default());
    let (tx, rx) = mpsc::channel();
    *tap.report.lock().expect("report") = Some(tx);
    let pane = Pane::start(
        51,
        &["sh", "-c", "read line; printf probe"],
        Some(tap.clone()),
    );
    let _ = tap.target.set((pane.shared.clone(), pane.writer.clone()));
    pane.writer.write_input(b"go\n").expect("write");
    let (nested_ok, write_ok) = rx
        .recv_timeout(DEADLINE)
        .expect("the probe ran (no deadlock)");
    assert!(nested_ok, "nested lock on the parse thread was not refused");
    assert!(
        write_ok,
        "write under the lock on the parse thread was not caught"
    );
}

#[test]
fn the_main_side_is_guarded_during_a_flood() {
    let pane = Pane::start(52, &["yes"], None);
    pane.wakes.recv_timeout(DEADLINE).expect("flooding");
    let nested = pane
        .shared
        .with_terminal(LockSite::Other, |_| {
            catch_unwind(AssertUnwindSafe(|| pane.shared.lock().is_none()))
        })
        .expect("outer lock");
    // Debug: the nested lock panics. Release: it is refused with `None`.
    let nested_ok = match nested {
        Err(_) => cfg!(debug_assertions),
        Ok(refused) => refused && !cfg!(debug_assertions),
    };
    assert!(nested_ok, "a nested lock on the main side was not caught");
    let write = pane
        .shared
        .with_terminal(LockSite::Key, |_| {
            catch_unwind(AssertUnwindSafe(|| pane.writer.write_input(b"")))
        })
        .expect("outer lock");
    assert_eq!(
        write.is_err(),
        cfg!(debug_assertions),
        "debug asserts a write under the lock"
    );
}

use tililix_vt::snapshot::Snapshot;

/// A "main" thread alternates a bare key-site access with the refresh shape
/// (terminal, then render inside it; render kept after the terminal is
/// released) while the parse thread feeds a 32 MiB flood of titles, bells and
/// text. No deadlock, no lost event, and under `--release` bounded waits.
#[test]
fn main_side_waits_stay_short_and_lock_order_holds_under_a_flood() {
    let mut bytes = Vec::new();
    for i in 0..4_000 {
        bytes.extend_from_slice(format!("\x1b]2;t{i}\x07\x07").as_bytes());
        bytes.extend(std::iter::repeat_n(b'y', 8 * 1024));
        bytes.extend_from_slice(b"\r\n");
    }
    bytes.extend_from_slice(b"\x1b]2;final\x07");
    let expected_bells = events_of(&bytes)
        .iter()
        .filter(|e| **e == TerminalEvent::Bell)
        .count() as u64;
    let payload = Payload::new("stress", &bytes);
    let pane = Pane::start(53, &["cat", payload.path()], None);

    let shared = pane.shared.clone();
    let (done_tx, done_rx) = mpsc::channel();
    let main_side = std::thread::spawn(move || {
        let render = shared
            .with_terminal(LockSite::Other, |t| t.render_handle())
            .expect("lock");
        let mut snap = Snapshot::new();
        let mut waits = Vec::with_capacity(2_000);
        for i in 0..2_000u32 {
            let before = Instant::now();
            if i % 2 == 0 {
                waits.push(
                    shared
                        .with_terminal(LockSite::Key, |_| before.elapsed())
                        .expect("not nested"),
                );
            } else {
                let (waited, mut guard) = shared
                    .with_terminal(LockSite::Draw, |t| {
                        let waited = before.elapsed();
                        let mut guard = render.lock(); // terminal held, then render
                        t.begin_snapshot(&mut guard, &mut snap);
                        (waited, guard)
                    })
                    .expect("not nested");
                guard.finish_snapshot(&mut snap); // render held, terminal free
                waits.push(waited);
            }
            std::thread::sleep(Duration::from_micros(200)); // key-repeat-like pacing
        }
        let _ = done_tx.send(waits);
    });

    let seen = pane.pump_to_exit();
    let waits = done_rx
        .recv_timeout(Duration::from_secs(60))
        .expect("the main side finished: no deadlock");
    main_side.join().expect("main side");

    assert_eq!(
        seen.last(),
        Some(&AppliedEvent::Exited),
        "exited comes last"
    );
    let last_title = seen.iter().rev().find_map(|e| match e {
        AppliedEvent::Title(t) => Some(t.as_str()),
        _ => None,
    });
    assert_eq!(last_title, Some("final"));
    let rung = seen.iter().filter(|e| **e == AppliedEvent::Bell).count() as u64;
    assert_eq!(
        rung + pane.shared.event_stats().bells_coalesced,
        expected_bells,
        "no bell lost"
    );

    if !cfg!(debug_assertions) {
        let mut sorted = waits.clone();
        sorted.sort();
        let p99 = sorted[sorted.len() * 99 / 100];
        let max = *sorted.last().expect("samples");
        eprintln!(
            "main-side lock wait: p99 {p99:?}, max {max:?}, n {}",
            sorted.len()
        );
        assert!(p99 < Duration::from_millis(4), "p99 {p99:?}");
        assert!(max < Duration::from_millis(25), "max {max:?}");
    }
}

/// The hook runs once, on the parse thread, with that thread's kernel id, at the nice the
/// thread has after its reset (a boost asked for from the hook is never undone by it).
#[test]
fn on_started_runs_after_the_nice_reset_with_the_thread_tid() {
    let (tx, rx) = mpsc::channel();
    let hook: Box<dyn FnOnce(u64) + Send> = Box::new(move |tid| {
        let comm = std::fs::read_to_string("/proc/thread-self/comm").unwrap_or_default();
        let _ = tx.send((
            tid,
            tililix_pty::sched::current_tid(),
            comm.trim_end().to_owned(),
            own_nice(),
        ));
    });
    let expected_nice = own_nice().max(0);
    let pane = Pane::start_with(
        8,
        Terminal::new(24, 80, 1_000).expect("terminal"),
        &["cat"],
        None,
        Some(hook),
    );
    let (tid, own_tid, comm, nice) = rx.recv_timeout(DEADLINE).expect("the hook ran");
    assert_eq!(tid, own_tid, "called with its own thread's id");
    assert_eq!(comm, "tililix-parse-8", "called on the parse thread");
    assert_eq!(nice, expected_nice, "called after the reset");
    assert!(
        matches!(
            rx.recv_timeout(Duration::from_millis(200)),
            Err(RecvTimeoutError::Disconnected)
        ),
        "called more than once"
    );
    drop(pane);
}

#[test]
fn bytes_fed_matches_the_fed_slices() {
    let payload = Payload::new("bytes-fed", &b"y\n".repeat(64 * 1024));
    let tap = Arc::new(SliceTap::default());
    let pane = Pane::start(60, &["cat", payload.path()], Some(tap.clone()));
    pane.pump_to_exit();
    let fed: usize = tap.lens.lock().expect("tap").iter().sum();
    assert!(fed > 0);
    assert_eq!(pane.shared.bytes_fed(), fed as u64);
}

/// A report from another host still names a directory for shaders; the path is ready by the
/// time the wake applies `PwdChanged`.
#[test]
fn directory_path_follows_a_remote_osc_7_report() {
    let pane = Pane::start(
        61,
        &[
            "sh",
            "-c",
            "printf '\\033]7;file://elsewhere/home/user\\007'",
        ],
        None,
    );
    let seen = pane.pump_until(|event| *event == AppliedEvent::PwdChanged);
    assert!(seen.contains(&AppliedEvent::PwdChanged), "{seen:?}");
    assert_eq!(pane.shared.directory_path(), b"/home/user");
}
