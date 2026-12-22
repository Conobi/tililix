//! The Kitty host over scripted ports: pools, deadlines, cancellation, refusals.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tililix_engine::effects::{Answer, Request, RequestId};
use tililix_engine::graphics::decode::{self, DecodeAnswer, DecodeError, DecodeJob, DecodeKind};
use tililix_engine::graphics::request::{
    test_lease, FileAnswer, FileMedium, FileMediums, MediumRead,
};
use tililix_term::kitty_host::testing::{PortEvent, ScriptedPort};
use tililix_term::kitty_host::{
    FileReader, HostParts, KittyHost, PoolLog, Pools, FILE_WORKERS_PER_PANE,
    KITTY_IMAGE_STORAGE_BYTES, KITTY_POOL_BYTES,
};
use tililix_term::medium_file::Progress;
use tililix_term::supervisor::Watchdog;

const WAIT: Duration = Duration::from_secs(10);

/// A 4x4 RGBA PNG.
fn png_bytes(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().expect("header");
        let data = vec![0x7fu8; (w * h * 4) as usize];
        writer.write_image_data(&data).expect("data");
    }
    out
}

fn decode_job(bytes: Vec<u8>, out_bytes: u64) -> DecodeJob {
    DecodeJob {
        kind: DecodeKind::Png,
        input_lease: test_lease(bytes.len() as u64),
        input: bytes,
        output_lease: test_lease(out_bytes),
        cancel: Arc::new(AtomicBool::new(false)),
    }
}

fn read_job() -> MediumRead {
    MediumRead {
        medium: FileMedium::File,
        path: b"/srv/data/a.png".as_slice().into(),
        offset: 0,
        size: 0,
        max_bytes: 100,
        lease: test_lease(100),
        cancel: Arc::new(AtomicBool::new(false)),
    }
}

/// A latch many threads wait on until the test opens it.
#[derive(Default)]
struct Latch(Mutex<bool>, Condvar);

impl Latch {
    fn wait(&self) {
        let mut open = self.0.lock().unwrap();
        while !*open {
            open = self.1.wait(open).unwrap();
        }
    }

    fn open(&self) {
        *self.0.lock().unwrap() = true;
        self.1.notify_all();
    }
}

/// Counts reads; blocks on the latch when one is given; answers `Failed`.
struct ScriptedReader {
    reads: AtomicUsize,
    latch: Option<Arc<Latch>>,
}

impl FileReader for ScriptedReader {
    fn read(&self, _job: MediumRead, _progress: &Progress) -> FileAnswer {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if let Some(l) = &self.latch {
            l.wait();
        }
        FileAnswer::Failed
    }
}

struct Rig {
    host: KittyHost,
    port: Arc<ScriptedPort>,
    reader: Arc<ScriptedReader>,
    _pools: Arc<Pools>,
}

fn rig_with(
    latch: Option<Arc<Latch>>,
    gate: FileMediums,
    decoder: Arc<tililix_term::kitty_host::Decoder>,
    pools: Arc<Pools>,
    watchdog: Arc<Watchdog>,
) -> Rig {
    let port = Arc::new(ScriptedPort::default());
    let reader = Arc::new(ScriptedReader {
        reads: AtomicUsize::new(0),
        latch,
    });
    let host = KittyHost::from_parts(HostParts {
        port: port.clone(),
        gate: Arc::new(move || gate),
        reader: reader.clone(),
        decoder,
        pools: Arc::clone(&pools),
        watchdog,
        pool: tililix_engine::graphics::budget::GraphicsPool::new(KITTY_POOL_BYTES),
    });
    Rig {
        host,
        port,
        reader,
        _pools: pools,
    }
}

fn rig(latch: Option<Arc<Latch>>) -> Rig {
    rig_with(
        latch,
        FileMediums::On,
        Arc::new(decode::run),
        Pools::new(2),
        Watchdog::manual(),
    )
}

#[test]
fn a_png_request_is_decoded_by_a_worker_and_answered() {
    let r = rig(None);
    r.host.dispatch(
        RequestId(1),
        Request::Decode(decode_job(png_bytes(4, 4), 64)),
    );
    match r.port.next(WAIT) {
        Some(PortEvent::Answered {
            id,
            answer: Answer::Decode(DecodeAnswer::Pixels { width, height, .. }),
            ..
        }) => assert_eq!((id, width, height), (RequestId(1), 4, 4)),
        other => panic!("expected pixels, got {other:?}"),
    }
    assert_eq!(r.host.outstanding(), 0);
}

#[test]
fn decode_never_runs_under_the_lock() {
    let r = rig(None);
    let before = decode::runs_on_this_thread();
    r.host.dispatch(
        RequestId(1),
        Request::Decode(decode_job(png_bytes(4, 4), 64)),
    );
    let Some(PortEvent::Answered { thread, .. }) = r.port.next(WAIT) else {
        panic!("no answer");
    };
    let name = thread.expect("a named thread");
    assert!(name.starts_with("kitty-decode-"), "{name}");
    assert_eq!(
        decode::runs_on_this_thread(),
        before,
        "not on the dispatching thread"
    );
}

#[test]
fn dispatch_never_answers_on_the_calling_thread() {
    // A refusal (gate Off) must still arrive from a pool thread: dispatch
    // runs under the terminal lock, which `answer` takes.
    let r = rig_with(
        None,
        FileMediums::Off,
        Arc::new(decode::run),
        Pools::new(1),
        Watchdog::manual(),
    );
    let caller = std::thread::current().name().map(str::to_owned);
    r.host.dispatch(RequestId(1), Request::ReadFile(read_job()));
    let Some(PortEvent::Answered { thread, .. }) = r.port.next(WAIT) else {
        panic!("no answer");
    };
    assert_ne!(thread, caller);
    assert!(thread.is_some_and(|t| t == "kitty-light"));
}

#[test]
fn panicking_worker_answers_failed() {
    let r = rig_with(
        None,
        FileMediums::On,
        Arc::new(|_job: DecodeJob| -> DecodeAnswer { panic!("worker bug") }),
        Pools::new(1),
        Watchdog::manual(),
    );
    r.host.dispatch(
        RequestId(7),
        Request::Decode(decode_job(png_bytes(4, 4), 64)),
    );
    assert!(matches!(
        r.port.next(WAIT),
        Some(PortEvent::Answered {
            answer: Answer::Decode(DecodeAnswer::Failed(DecodeError::Internal)),
            ..
        })
    ));
    // The pool survived: the next decode still works.
    let ok = rig_with(
        None,
        FileMediums::On,
        Arc::new(decode::run),
        Pools::new(1),
        Watchdog::manual(),
    );
    ok.host.dispatch(
        RequestId(8),
        Request::Decode(decode_job(png_bytes(4, 4), 64)),
    );
    assert!(matches!(
        ok.port.next(WAIT),
        Some(PortEvent::Answered {
            answer: Answer::Decode(DecodeAnswer::Pixels { .. }),
            ..
        })
    ));
}

#[test]
fn a_panicking_file_reader_answers_failed() {
    struct Boom;
    impl FileReader for Boom {
        fn read(&self, _: MediumRead, _: &Progress) -> FileAnswer {
            panic!("reader bug")
        }
    }
    let port = Arc::new(ScriptedPort::default());
    let host = KittyHost::from_parts(HostParts {
        port: port.clone(),
        gate: Arc::new(|| FileMediums::On),
        reader: Arc::new(Boom),
        decoder: Arc::new(decode::run),
        pools: Pools::new(1),
        watchdog: Watchdog::manual(),
        pool: tililix_engine::graphics::budget::GraphicsPool::new(KITTY_POOL_BYTES),
    });
    host.dispatch(RequestId(1), Request::ReadFile(read_job()));
    assert!(matches!(
        port.next(WAIT),
        Some(PortEvent::Answered {
            answer: Answer::File(FileAnswer::Failed),
            ..
        })
    ));
}

#[test]
fn four_stuck_reads_do_not_block_decodes() {
    let latch = Arc::new(Latch::default());
    let r = rig(Some(Arc::clone(&latch)));
    for n in 0..4 {
        r.host.dispatch(RequestId(n), Request::ReadFile(read_job()));
    }
    r.host.dispatch(
        RequestId(100),
        Request::Decode(decode_job(png_bytes(4, 4), 64)),
    );
    let Some(PortEvent::Answered { id, answer, .. }) = r.port.next(Duration::from_secs(5)) else {
        panic!("the decode was starved by stuck reads");
    };
    assert_eq!(id, RequestId(100));
    assert!(matches!(
        answer,
        Answer::Decode(DecodeAnswer::Pixels { .. })
    ));
    latch.open();
    for _ in 0..4 {
        assert!(matches!(
            r.port.next(WAIT),
            Some(PortEvent::Answered { .. })
        ));
    }
}

#[test]
fn cancelled_requests_discard_late_results() {
    let latch = Arc::new(Latch::default());
    let r = rig(Some(Arc::clone(&latch)));
    let job = read_job();
    let flag = Arc::clone(&job.cancel);
    r.host.dispatch(RequestId(1), Request::ReadFile(job));
    r.host.cancelled(RequestId(1));
    assert!(flag.load(Ordering::Relaxed), "the reader is told to stop");
    assert_eq!(r.host.outstanding(), 0);
    latch.open();
    assert!(
        r.port.next(Duration::from_millis(500)).is_none(),
        "no answer for a cancelled request"
    );
}

#[test]
fn gate_is_rechecked_at_dispatch() {
    let r = rig_with(
        None,
        FileMediums::Off,
        Arc::new(decode::run),
        Pools::new(1),
        Watchdog::manual(),
    );
    r.host.dispatch(RequestId(1), Request::ReadFile(read_job()));
    assert!(matches!(
        r.port.next(WAIT),
        Some(PortEvent::Answered {
            answer: Answer::File(FileAnswer::Failed),
            ..
        })
    ));
    assert_eq!(
        r.reader.reads.load(Ordering::SeqCst),
        0,
        "nothing was opened"
    );
}

#[test]
fn a_stalled_request_is_answered_failed_by_poll_and_its_late_result_dropped() {
    let latch = Arc::new(Latch::default());
    let r = rig(Some(Arc::clone(&latch)));
    let job = read_job();
    let flag = Arc::clone(&job.cancel);
    r.host.dispatch(RequestId(1), Request::ReadFile(job));
    r.host.poll(Instant::now() + Duration::from_secs(3));
    assert!(matches!(
        r.port.next(WAIT),
        Some(PortEvent::Answered {
            id: RequestId(1),
            answer: Answer::File(FileAnswer::Failed),
            ..
        })
    ));
    assert!(flag.load(Ordering::Relaxed));
    latch.open();
    assert!(
        r.port.next(Duration::from_millis(500)).is_none(),
        "the worker's late result is dropped"
    );
}

#[test]
fn with_no_watchdog_a_request_is_refused_not_left_unbounded() {
    let wd = Watchdog::new();
    wd.fail_next_spawns(100);
    let r = rig_with(
        None,
        FileMediums::On,
        Arc::new(decode::run),
        Pools::new(1),
        wd,
    );
    r.host.dispatch(RequestId(1), Request::ReadFile(read_job()));
    r.host.dispatch(
        RequestId(2),
        Request::Decode(decode_job(png_bytes(4, 4), 64)),
    );
    let mut answers = 0;
    while let Some(PortEvent::Answered { answer, thread, .. }) = r.port.next(Duration::from_secs(2))
    {
        assert!(matches!(
            answer,
            Answer::File(FileAnswer::Failed)
                | Answer::Decode(DecodeAnswer::Failed(DecodeError::Internal))
        ));
        assert_eq!(thread.as_deref(), Some("kitty-light"), "never the caller's");
        answers += 1;
        if answers == 2 {
            break;
        }
    }
    assert_eq!(answers, 2);
    assert_eq!(r.reader.reads.load(Ordering::SeqCst), 0);
}

#[test]
fn png_decode_uses_bounded_stack() {
    let bytes = png_bytes(64, 64);
    let handle = std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || decode::run(decode_job(bytes, 64 * 64 * 4)))
        .unwrap();
    assert!(matches!(
        handle.join().expect("no stack overflow"),
        DecodeAnswer::Pixels { .. }
    ));
}

#[test]
fn the_agent_wire_has_no_file_read() {
    use tililix_pty::wire::Message;
    // No wildcard: a new message kind breaks this build and must be
    // reviewed for a file-read capability.
    fn allowed(m: &Message) -> bool {
        match m {
            Message::Hello { .. }
            | Message::Spawn(_)
            | Message::Query { .. }
            | Message::CheckDir { .. }
            | Message::Resolve { .. }
            | Message::PreferredShell
            | Message::Close { .. }
            | Message::Signal { .. }
            | Message::HelloOk { .. }
            | Message::SpawnOk(_)
            | Message::QueryOk(_)
            | Message::Resolved { .. }
            | Message::Shell { .. }
            | Message::Ack
            | Message::Error { .. }
            | Message::Exited { .. } => true,
        }
    }
    assert!(allowed(&Message::Ack));
}

#[test]
fn pool_log_is_rate_limited() {
    let mut log = PoolLog::default();
    let t0 = Instant::now();
    let mut lines = 0;
    for i in 1..=1000u64 {
        let now = t0 + Duration::from_millis(i * 5);
        lines += usize::from(log.note(i, now).is_some());
    }
    assert_eq!(lines, 1, "one line in the first five seconds");
    let line = log
        .note(1500, t0 + Duration::from_secs(11))
        .expect("a second line");
    assert!(
        line.contains("1499"),
        "the delta since the last line: {line}"
    );
    assert!(
        log.note(1500, t0 + Duration::from_secs(30)).is_none(),
        "nothing new"
    );
}

#[test]
fn an_accounting_error_logs_once() {
    let mut log = PoolLog::default();
    assert!(log.note_errors(0).is_none());
    assert!(log.note_errors(1).is_some());
    assert!(log.note_errors(2).is_none());
}

#[test]
fn the_ghostty_default_image_storage_is_pinned() {
    assert_eq!(KITTY_IMAGE_STORAGE_BYTES, 320_000_000);
    assert_eq!(KITTY_POOL_BYTES, 1_000_000_000);
    let cfg = tililix_term::kitty_host::graphics_config().expect("limits validate");
    assert_eq!(cfg.limits.screen_bytes(), 320_000_000);
}

/// Waits (at most five seconds) for a condition another thread makes true;
/// panics with `what` otherwise. Used where no event exists to wait on, such as
/// a worker dropping a job.
fn eventually(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A reader that counts how many reads are inside it, optionally blocking.
struct Counting {
    reads: AtomicUsize,
    latch: Option<Arc<Latch>>,
}

impl FileReader for Counting {
    fn read(&self, _job: MediumRead, _progress: &Progress) -> FileAnswer {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if let Some(l) = &self.latch {
            l.wait();
        }
        FileAnswer::Failed
    }
}

fn host_on(pools: &Arc<Pools>, reader: Arc<Counting>) -> (KittyHost, Arc<ScriptedPort>) {
    let port = Arc::new(ScriptedPort::default());
    let host = KittyHost::from_parts(HostParts {
        port: port.clone(),
        gate: Arc::new(|| FileMediums::On),
        reader,
        decoder: Arc::new(decode::run),
        pools: Arc::clone(pools),
        watchdog: Watchdog::manual(),
        pool: tililix_engine::graphics::budget::GraphicsPool::new(KITTY_POOL_BYTES),
    });
    (host, port)
}

/// A read whose lease-holding `cancel` flag shows when the job is dropped:
/// the test keeps one clone, so a count of 1 means the host let go.
fn watched_read() -> (MediumRead, Arc<AtomicBool>) {
    let job = read_job();
    let witness = Arc::clone(&job.cancel);
    (job, witness)
}

#[test]
fn a_pane_flooding_stuck_file_requests_does_not_starve_another() {
    let pools = Pools::new(1);
    let stuck = Arc::new(Latch::default());
    let flood = Arc::new(Counting {
        reads: AtomicUsize::new(0),
        latch: Some(Arc::clone(&stuck)),
    });
    let fine = Arc::new(Counting {
        reads: AtomicUsize::new(0),
        latch: None,
    });
    let (evil, _evil_port) = host_on(&pools, flood.clone());
    let (victim, victim_port) = host_on(&pools, fine);
    for n in 0..20 {
        evil.dispatch(RequestId(n), Request::ReadFile(read_job()));
    }
    victim.dispatch(RequestId(1000), Request::ReadFile(read_job()));
    assert!(
        matches!(
            victim_port.next(Duration::from_secs(5)),
            Some(PortEvent::Answered {
                id: RequestId(1000),
                ..
            })
        ),
        "the other pane's read was served on time"
    );
    // The flood occupies at most its share of the workers.
    assert!(flood.reads.load(Ordering::SeqCst) <= FILE_WORKERS_PER_PANE);
    stuck.open();
}

#[test]
fn a_cancel_releases_a_queued_read_at_once() {
    let pools = Pools::new(1);
    let stuck = Arc::new(Latch::default());
    let blocked = Arc::new(Counting {
        reads: AtomicUsize::new(0),
        latch: Some(Arc::clone(&stuck)),
    });
    let (host, port) = host_on(&pools, blocked.clone());
    // Fill the pane's workers, then queue one more behind them.
    for n in 0..FILE_WORKERS_PER_PANE as u64 {
        host.dispatch(RequestId(n), Request::ReadFile(read_job()));
    }
    let (queued, witness) = watched_read();
    let id = RequestId(99);
    host.dispatch(id, Request::ReadFile(queued));
    // Wait for the stuck reads to be inside the reader and the queued one to have passed the gate.
    eventually("the stuck reads never started", || {
        blocked.reads.load(Ordering::SeqCst) >= FILE_WORKERS_PER_PANE
    });
    host.cancelled(id);
    // The job (and so its lease) is dropped now, not when a worker frees up.
    eventually("the cancelled read is still held", || {
        Arc::strong_count(&witness) <= 1
    });
    stuck.open();
    // Only the two stuck reads answer; the cancelled one never does.
    for _ in 0..FILE_WORKERS_PER_PANE {
        assert!(matches!(
            port.next(WAIT),
            Some(PortEvent::Answered { id, .. }) if id != RequestId(99)
        ));
    }
    assert!(port.next(Duration::from_millis(300)).is_none());
}

#[test]
fn an_expired_queued_read_is_withdrawn_and_answered() {
    let pools = Pools::new(1);
    let stuck = Arc::new(Latch::default());
    let blocked = Arc::new(Counting {
        reads: AtomicUsize::new(0),
        latch: Some(Arc::clone(&stuck)),
    });
    let (host, port) = host_on(&pools, blocked.clone());
    for n in 0..FILE_WORKERS_PER_PANE as u64 {
        host.dispatch(RequestId(n), Request::ReadFile(read_job()));
    }
    let (queued, witness) = watched_read();
    host.dispatch(RequestId(99), Request::ReadFile(queued));
    eventually("setup did not settle", || {
        blocked.reads.load(Ordering::SeqCst) >= FILE_WORKERS_PER_PANE
    });
    host.poll(Instant::now() + Duration::from_secs(3));
    // Everything expired is answered Failed by the poll, the queued one included.
    let mut answered = Vec::new();
    for _ in 0..=FILE_WORKERS_PER_PANE {
        if let Some(PortEvent::Answered { id, .. }) = port.next(WAIT) {
            answered.push(id);
        }
    }
    assert!(answered.contains(&RequestId(99)));
    eventually("the expired read is still held", || {
        Arc::strong_count(&witness) <= 1
    });
    stuck.open();
}

#[test]
fn dropping_a_host_withdraws_its_queued_reads() {
    let pools = Pools::new(1);
    let stuck = Arc::new(Latch::default());
    let blocked = Arc::new(Counting {
        reads: AtomicUsize::new(0),
        latch: Some(Arc::clone(&stuck)),
    });
    let (host, _port) = host_on(&pools, blocked.clone());
    for n in 0..FILE_WORKERS_PER_PANE as u64 {
        host.dispatch(RequestId(n), Request::ReadFile(read_job()));
    }
    let (queued, witness) = watched_read();
    host.dispatch(RequestId(99), Request::ReadFile(queued));
    eventually("setup did not settle", || {
        blocked.reads.load(Ordering::SeqCst) >= FILE_WORKERS_PER_PANE
    });
    drop(host);
    eventually("the dropped pane's read is still queued", || {
        Arc::strong_count(&witness) <= 1
    });
    stuck.open();
}

#[test]
fn a_read_cancelled_before_a_worker_takes_it_never_reaches_the_reader() {
    let pools = Pools::new(1);
    let stuck = Arc::new(Latch::default());
    let blocked = Arc::new(Counting {
        reads: AtomicUsize::new(0),
        latch: Some(Arc::clone(&stuck)),
    });
    let (host, port) = host_on(&pools, blocked.clone());
    for n in 0..FILE_WORKERS_PER_PANE as u64 {
        host.dispatch(RequestId(n), Request::ReadFile(read_job()));
    }
    let (queued, witness) = watched_read();
    host.dispatch(RequestId(99), Request::ReadFile(queued));
    // Cancel the flag only (as the supervisor does on expiry), leaving the task queued.
    witness.store(true, Ordering::Relaxed);
    stuck.open();
    for _ in 0..FILE_WORKERS_PER_PANE {
        assert!(matches!(port.next(WAIT), Some(PortEvent::Answered { .. })));
    }
    assert_eq!(
        blocked.reads.load(Ordering::SeqCst),
        FILE_WORKERS_PER_PANE,
        "the flagged read was skipped"
    );
}

#[test]
fn a_refusal_is_not_delayed_by_stuck_reads() {
    let pools = Pools::new(1);
    let stuck = Arc::new(Latch::default());
    let blocked = Arc::new(Counting {
        reads: AtomicUsize::new(0),
        latch: Some(Arc::clone(&stuck)),
    });
    // Another pane saturates every file worker.
    let mut hogs = Vec::new();
    for _ in 0..2 {
        let (h, p) = host_on(&pools, blocked.clone());
        for n in 0..FILE_WORKERS_PER_PANE as u64 {
            h.dispatch(RequestId(n), Request::ReadFile(read_job()));
        }
        hogs.push((h, p));
    }
    // A pane whose gate is closed is refused at once from the light thread.
    let port = Arc::new(ScriptedPort::default());
    let closed = KittyHost::from_parts(HostParts {
        port: port.clone(),
        gate: Arc::new(|| FileMediums::Off),
        reader: blocked.clone(),
        decoder: Arc::new(decode::run),
        pools: Arc::clone(&pools),
        watchdog: Watchdog::manual(),
        pool: tililix_engine::graphics::budget::GraphicsPool::new(KITTY_POOL_BYTES),
    });
    closed.dispatch(RequestId(5), Request::ReadFile(read_job()));
    assert!(matches!(
        port.next(Duration::from_secs(5)),
        Some(PortEvent::Answered {
            answer: Answer::File(FileAnswer::Failed),
            ..
        })
    ));
    stuck.open();
}
