//! The terminal lock: nested acquisitions refused on either thread, the
//! demand counter, the inside flag, fair hand-over and a two-thread stress run.

use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use tililix_core::bench::LockSite;
use tililix_pty::lock_flag::inside_terminal_lock;
use tililix_term::events::TerminalEvent;
use tililix_term::hold::HoldEdge;
use tililix_term::shared::TerminalShared;
use tililix_term::term::{Term, TermConfig};

fn shared() -> Arc<TerminalShared> {
    TerminalShared::new(Term::new(TermConfig::test(24, 80)).expect("term"))
}

/// The panic message of a joined thread, or `None` if it did not panic.
fn panic_message<T>(result: thread::Result<T>) -> Option<String> {
    let payload = result.err()?;
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
}

#[test]
fn with_terminal_returns_what_the_closure_returns() {
    let s = shared();
    assert_eq!(
        s.with_terminal(LockSite::Other, |t| t.engine().size().cols),
        Some(80)
    );
}

#[test]
fn demand_counts_the_ui_thread_only_while_it_waits_or_holds() {
    let s = shared();
    assert_eq!(s.demand(), 0);
    assert_eq!(s.with_terminal(LockSite::Other, |_| s.demand()), Some(1));
    assert_eq!(s.demand(), 0);
}

#[test]
fn the_inside_flag_lives_exactly_as_long_as_a_guard() {
    let s = shared();
    assert!(!inside_terminal_lock());
    assert_eq!(
        s.with_terminal(LockSite::Other, |_| inside_terminal_lock()),
        Some(true)
    );
    assert!(!inside_terminal_lock());
    let guard = s.lock().expect("lock");
    assert!(inside_terminal_lock());
    drop(guard);
    assert!(!inside_terminal_lock());
}

/// Adversary: a nested `with_terminal` on the UI thread would self-deadlock.
#[test]
fn a_nested_lock_on_the_ui_thread_is_refused() {
    let s = shared();
    let ui = Arc::clone(&s);
    let result = thread::spawn(move || {
        ui.with_terminal(LockSite::Other, |_| {
            ui.with_terminal(LockSite::Other, |_| ()).is_none()
        })
    })
    .join();
    if cfg!(debug_assertions) {
        assert_eq!(
            panic_message(result).as_deref(),
            Some("nested terminal lock on this thread")
        );
    } else {
        assert_eq!(result.ok(), Some(Some(true)));
    }
    assert_eq!(s.demand(), 0, "a refused call left demand raised");
    assert!(s.lock().is_some(), "the lock is still usable");
}

/// Adversary: the same on a feeding thread that uses `lock()` directly.
#[test]
fn a_nested_lock_on_the_feeding_thread_is_refused() {
    let s = shared();
    let feeder = Arc::clone(&s);
    let result = thread::spawn(move || {
        let _held = feeder.lock().expect("first lock");
        feeder.lock().is_none()
    })
    .join();
    if cfg!(debug_assertions) {
        assert_eq!(
            panic_message(result).as_deref(),
            Some("nested terminal lock on this thread")
        );
    } else {
        assert_eq!(result.ok(), Some(true));
    }
    assert!(s.lock().is_some(), "the lock is still usable");
}

#[test]
fn a_panic_inside_the_closure_leaves_the_lock_usable() {
    let s = shared();
    let ui = Arc::clone(&s);
    let result = thread::spawn(move || {
        ui.with_terminal(LockSite::Other, |_| -> u8 { panic!("closure failed") })
    })
    .join();
    assert_eq!(panic_message(result).as_deref(), Some("closure failed"));
    assert_eq!(s.demand(), 0);
    assert_eq!(
        s.with_terminal(LockSite::Other, |_| inside_terminal_lock()),
        Some(true)
    );
}

/// Handshake, no timing: the feeder holds the lock, the UI thread announces
/// its demand and blocks; the feeder's `release` lets it in, and its demand
/// is withdrawn once it is done. Ordering under contention is the stress
/// test's job; the fair/plain choice is unit-tested in `shared.rs`.
#[test]
fn a_release_lets_the_waiting_ui_thread_in() {
    let s = shared();
    let held = s.lock().expect("feeder lock");
    let ui = Arc::clone(&s);
    let waiter = thread::spawn(move || ui.with_terminal(LockSite::Key, |t| t.engine().size().cols));
    // The waiter raises `demand` before it calls lock(), and the lock is held
    // here, so this condition is reached and stays true until the release.
    while s.demand() != 1 {
        thread::yield_now();
    }
    held.release();
    let cols = waiter.join().expect("waiter").expect("waiter got the lock");
    assert!(cols > 0);
    assert_eq!(s.demand(), 0, "demand withdrawn after the UI call");
}

/// Run with `--release`: a feeding thread relocks in a tight loop while the
/// UI thread takes the lock. Every UI wait stays short and no bell is lost.
#[test]
fn ui_waits_stay_bounded_while_another_thread_feeds() {
    const SLICES: usize = 2_000;
    const UI_CALLS: usize = 500;
    let s = shared();
    let feeder_side = Arc::clone(&s);
    let feeder = thread::spawn(move || {
        let slice = [vec![b'x'; 4095], vec![0x07]].concat();
        let mut bells = 0;
        let mut events = Vec::new();
        for _ in 0..SLICES {
            let mut guard = feeder_side.lock().expect("feeder lock");
            guard.feed(&slice);
            guard.drain_events_into(&mut events);
            guard.release();
            bells += events
                .drain(..)
                .filter(|e| *e == TerminalEvent::Bell)
                .count();
        }
        bells
    });
    let mut worst = Duration::ZERO;
    for _ in 0..UI_CALLS {
        let started = Instant::now();
        s.with_terminal(LockSite::Key, |t| t.engine().size().cols)
            .expect("ui lock");
        worst = worst.max(started.elapsed());
        thread::sleep(Duration::from_micros(200));
    }
    let bells = feeder.join().expect("feeder");
    assert_eq!(bells, SLICES, "a bell was lost");
    assert!(
        worst < Duration::from_millis(100),
        "worst UI wait {worst:?}"
    );
}

/// Bench builds time each UI-thread wait and hand it to the recorder.
#[cfg(feature = "bench")]
#[test]
fn ui_lock_waits_reach_the_bench_recorder() {
    static SEEN: std::sync::Mutex<Vec<LockSite>> = std::sync::Mutex::new(Vec::new());
    fn record(site: LockSite, _wait: std::time::Duration) {
        SEEN.lock().expect("seen").push(site);
    }
    tililix_term::shared::set_lock_wait_recorder(record);
    let s = shared();
    s.with_terminal(LockSite::Draw, |_| ());
    assert!(SEEN.lock().expect("seen").contains(&LockSite::Draw));
}

/// Runs `body` on its own thread and fails the test if it has not returned
/// within ten seconds, so a deadlock fails instead of hanging the run.
fn within_time_limit<T: Send + 'static>(body: impl FnOnce() -> T + Send + 'static) -> T {
    let (done_tx, done_rx) = mpsc::channel();
    let runner = thread::spawn(move || {
        let _ = done_tx.send(body());
    });
    match done_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(out) => out,
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("deadlock: the test did not finish in 10 s"),
        Err(mpsc::RecvTimeoutError::Disconnected) => match runner.join() {
            Err(panic) => std::panic::resume_unwind(panic),
            Ok(()) => unreachable!("the body returned without sending"),
        },
    }
}

/// Yields until `cond` holds; panics after five seconds.
fn yield_until(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        thread::yield_now();
    }
}

/// The parse thread's wait is visible while it lasts, and only then.
#[test]
fn lock_as_feeder_counts_itself_while_it_waits() {
    within_time_limit(|| {
        let s = shared();
        assert!(!s.feeder_waiting());
        let guard = s.lock().expect("lock");
        let feeder = Arc::clone(&s);
        let thread = thread::spawn(move || feeder.lock_as_feeder().is_some());
        // Raised before the feeder calls lock(), and the lock is held here.
        yield_until("the feeder waits", || s.feeder_waiting());
        drop(guard);
        assert!(thread.join().expect("feeder"), "the feeder got the lock");
        assert!(
            !s.feeder_waiting(),
            "the count drops once the feeder holds the lock"
        );
    });
}

/// A draw that starts waiting while the worker holds the lock makes the
/// worker's guard report contention.
#[test]
fn a_worker_guard_is_contended_while_the_draw_waits() {
    within_time_limit(|| {
        let s = shared();
        let guard = s.lock_as_worker().expect("lock");
        assert!(!guard.contended());
        assert_eq!(s.demand(), 0, "the worker raises no demand");
        let draw = Arc::clone(&s);
        let waiter = thread::spawn(move || draw.with_terminal(LockSite::Draw, |_| ()).is_some());
        yield_until("the draw waits", || guard.contended());
        guard.release();
        assert!(waiter.join().expect("draw"));
    });
}

#[test]
fn a_worker_guard_is_contended_while_the_parse_thread_waits() {
    within_time_limit(|| {
        let s = shared();
        let guard = s.lock_as_worker().expect("lock");
        let feeder = Arc::clone(&s);
        let waiter = thread::spawn(move || feeder.lock_as_feeder().map(|g| g.release()).is_some());
        yield_until("the feeder waits", || guard.contended());
        assert!(s.feeder_waiting());
        guard.release();
        assert!(waiter.join().expect("feeder"));
    });
}

#[test]
fn a_nested_worker_lock_is_refused() {
    let s = shared();
    let worker = Arc::clone(&s);
    let result = thread::spawn(move || {
        let _held = worker.lock_as_worker().expect("lock");
        worker.lock_as_worker().is_none()
    })
    .join();
    if cfg!(debug_assertions) {
        assert_eq!(
            panic_message(result).as_deref(),
            Some("nested terminal lock on this thread")
        );
    } else {
        assert_eq!(result.ok(), Some(true));
    }
    assert!(s.lock().is_some(), "the lock is still usable");
}

/// Feeds `bytes` whole; the lock tests never reach a suspending request.
fn feed(term: &mut Term, bytes: &[u8]) {
    assert_eq!(term.feed(bytes).consumed, bytes.len());
}

#[test]
fn the_mirror_follows_the_engine_after_each_noted_feed() {
    let shared = shared();
    let mut g = shared.lock().expect("lock");
    feed(&mut g, b"\x1b[?2026h");
    assert_eq!(g.note_fed(8), HoldEdge::Began);
    assert!(shared.hold().held());
    feed(&mut g, b"\x1b[?2026l");
    assert_eq!(g.note_fed(8), HoldEdge::Ended);
    assert!(!shared.hold().held());
}

#[test]
fn a_set_reset_set_inside_one_batch_is_still_held_and_keeps_its_start() {
    let shared = shared();
    let mut g = shared.lock().expect("lock");
    feed(&mut g, b"\x1b[?2026h");
    g.note_fed(8);
    let since = shared.hold().held_since();
    feed(&mut g, b"\x1b[?2026l\x1b[?2026h");
    assert_eq!(g.note_fed(16), HoldEdge::Unchanged);
    assert_eq!(shared.hold().held_since(), since);
}

#[test]
fn a_ui_lock_hold_that_ends_the_mode_publishes_it() {
    let shared = shared();
    shared
        .with_terminal(LockSite::Other, |t| feed(t, b"\x1b[?2026h"))
        .expect("lock");
    assert!(
        shared.hold().held(),
        "with_terminal publishes after its closure"
    );
    shared
        .with_terminal(LockSite::Other, |t| t.end_sync_hold())
        .expect("lock");
    assert!(
        !shared.hold().held(),
        "sync_timeout through the closure API publishes the end"
    );
}

#[test]
fn a_resize_during_a_hold_ends_it_in_the_mirror() {
    let shared = shared();
    shared
        .with_terminal(LockSite::Other, |t| feed(t, b"\x1b[?2026h"))
        .expect("lock");
    shared
        .with_terminal(LockSite::Other, |t| {
            t.resize(20, 60).expect("resize");
        })
        .expect("lock");
    assert!(!shared.hold().held());
}

/// A pane with `lines` numbered lines, most of them sealed into history.
fn shared_with_history(lines: usize) -> Arc<TerminalShared> {
    let s = shared();
    s.with_terminal(LockSite::Other, |t| {
        for i in 0..lines {
            feed(t, format!("row {i}\r\n").as_bytes());
        }
    })
    .expect("lock");
    s
}

#[test]
fn a_history_snapshot_is_read_without_the_pane_lock() {
    use tililix_engine::storage::{BlockCache, DEFAULT_CACHE_BYTES};
    let shared = shared_with_history(1_000);
    let snap = shared.history_snapshot().expect("snapshot");
    let _held = shared.lock_as_worker().expect("lock");
    let t = thread::spawn(move || {
        let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
        snap.total_rows(80, &mut cache).map(|r| r.rows)
    });
    assert!(
        t.join().expect("reader").is_ok(),
        "reading sealed history never waits for the lock"
    );
}

#[test]
fn the_guard_pairs_a_snapshot_with_the_clear_count_it_was_taken_at() {
    let shared = shared_with_history(10);
    let g = shared.history_guard().expect("guard");
    assert_eq!(g.epoch.current(), g.seen);
    shared
        .with_terminal(LockSite::Other, |t| feed(t, b"\x1b[3J"))
        .expect("lock");
    assert_ne!(
        g.epoch.current(),
        g.seen,
        "ED3 moved the count with no event drained"
    );
}

#[test]
fn the_clear_handle_is_readable_without_the_lock() {
    let shared = shared_with_history(10);
    let epoch = shared.clear_epoch().expect("epoch");
    let _held = shared.lock_as_worker().expect("lock");
    let before = epoch.current();
    let t = thread::spawn(move || epoch.current());
    assert_eq!(t.join().expect("reader"), before);
}
