//! One capture: `Frame::begin` under the lock, `complete` after it.

use std::time::Duration;

use tililix_core::bench::LockSite;
use tililix_engine::readers::frame::{CaptureError, Frame};
use tililix_pty::lock_flag::inside_terminal_lock;
use tililix_term::shared::{LockMode, TerminalShared, TryLock};
use tililix_term::term::{Term, TermConfig};

const CELL_CAP: usize = 2 << 20;

fn shared(rows: u16, cols: u16) -> std::sync::Arc<TerminalShared> {
    TerminalShared::new(Term::new(TermConfig::test(rows, cols)).expect("term"))
}

fn feed(term: &mut Term, bytes: &[u8]) {
    assert_eq!(term.feed(bytes).consumed, bytes.len());
}

#[test]
fn a_capture_returns_the_rows_and_the_fed_count_of_one_lock_hold() {
    let shared = shared(6, 20);
    shared
        .with_terminal(LockSite::Other, |t| feed(t, b"hello"))
        .expect("lock");
    shared.lock().expect("lock").note_fed(5);
    let mut frame = Frame::with_cell_cap(CELL_CAP);
    let TryLock::Done(Ok(got)) = shared.capture_frame(
        LockSite::Draw,
        LockMode::Block,
        &mut frame,
        6,
        None,
        0,
        |_| false,
    ) else {
        panic!("a blocking capture on an idle terminal must run");
    };
    assert_eq!(got.fed, 1);
    assert_eq!(frame.row(0).cells()[0].scalar(), Some('h'));
    assert!(got.report.full);
}

/// The part of a capture that reads history runs with the lock released, so a second thread can
/// lock while `complete` is still ahead.
#[test]
fn capture_frame_completes_after_the_lock() {
    let shared = shared(6, 20);
    let mut frame = Frame::with_cell_cap(CELL_CAP);
    let pending = shared.begin_for_test(&mut frame, 6);
    assert!(
        !inside_terminal_lock(),
        "the lock is out when `begin` returns"
    );
    let other = std::thread::scope(|s| {
        s.spawn(|| shared.try_with_terminal_idle(|_| ()))
            .join()
            .expect("thread")
    });
    assert!(
        matches!(other, TryLock::Done(())),
        "another thread can lock before `complete`"
    );
    pending.complete();
}

#[test]
fn a_busy_terminal_times_out_without_touching_the_frame() {
    let shared = shared(6, 20);
    let mut frame = Frame::with_cell_cap(CELL_CAP);
    let hold = shared.lock().expect("lock");
    let outcome = std::thread::scope(|s| {
        s.spawn(|| {
            shared.capture_frame(
                LockSite::Draw,
                LockMode::Try(Duration::from_millis(5)),
                &mut frame,
                6,
                None,
                0,
                |_| false,
            )
        })
        .join()
        .expect("thread")
    });
    assert!(matches!(outcome, TryLock::TimedOut));
    assert_eq!(frame.size(), (0, 0));
    drop(hold);
}

/// The widget asks for 40 rows while the engine is still 6x20.
#[test]
fn frame_size_follows_the_engine_during_a_pending_resize() {
    let shared = shared(6, 20);
    let mut frame = Frame::with_cell_cap(CELL_CAP);
    let TryLock::Done(Ok(_)) = shared.capture_frame(
        LockSite::Draw,
        LockMode::Block,
        &mut frame,
        40,
        None,
        0,
        |_| false,
    ) else {
        panic!("capture refused");
    };
    assert_eq!(frame.size(), (6, 20));
}

#[test]
fn a_zero_window_is_an_error_not_a_panic() {
    let shared = shared(6, 20);
    let mut frame = Frame::with_cell_cap(CELL_CAP);
    let out = shared.capture_frame(
        LockSite::Draw,
        LockMode::Block,
        &mut frame,
        0,
        None,
        0,
        |_| false,
    );
    assert!(matches!(out, TryLock::Done(Err(CaptureError::ZeroWindow))));
}

#[test]
fn ending_the_hold_and_capturing_is_one_lock_hold() {
    let shared = shared(6, 20);
    shared
        .with_terminal(LockSite::Other, |t| feed(t, b"\x1b[?2026hlive"))
        .expect("lock");
    let seen = shared.hold().held_since().expect("held");
    let mut frame = Frame::with_cell_cap(CELL_CAP);
    let TryLock::Done(Ok(_)) = shared.capture_frame(
        LockSite::Draw,
        LockMode::Block,
        &mut frame,
        6,
        Some(seen),
        0,
        |_| false,
    ) else {
        panic!("capture refused");
    };
    assert!(
        !shared.hold().held(),
        "the capture ended the hold it was asked to end"
    );
    assert_eq!(frame.row(0).cells()[0].scalar(), Some('l'));
}

#[test]
fn the_pre_closure_runs_before_begin_in_the_same_hold() {
    let shared = shared(6, 20);
    let mut frame = Frame::with_cell_cap(CELL_CAP);
    let TryLock::Done(Ok(got)) = shared.capture_frame(
        LockSite::Draw,
        LockMode::Block,
        &mut frame,
        6,
        None,
        0,
        |t| {
            feed(t, b"Z");
            true
        },
    ) else {
        panic!("capture refused");
    };
    assert!(got.synced);
    assert_eq!(frame.row(0).cells()[0].scalar(), Some('Z'));
}

/// The plan saw hold A; the parse thread ended it and began hold B before the capture got the
/// lock. B is not A's to end: it survives and nothing is captured.
#[test]
fn a_fresh_hold_survives_a_capture_planned_for_the_one_before() {
    let shared = shared(6, 20);
    let feed_noted = |bytes: &[u8]| {
        let mut g = shared.lock().expect("lock");
        feed(&mut g, bytes);
        g.note_fed(bytes.len());
    };
    feed_noted(b"\x1b[?2026hA");
    let seen = shared.hold().held_since().expect("hold A");
    feed_noted(b"\x1b[?2026l");
    std::thread::sleep(Duration::from_millis(2));
    feed_noted(b"\x1b[?2026hB");
    assert_ne!(
        shared.hold().held_since(),
        Some(seen),
        "B has its own start"
    );

    let mut frame = Frame::with_cell_cap(CELL_CAP);
    let TryLock::Done(Ok(got)) = shared.capture_frame(
        LockSite::Draw,
        LockMode::Block,
        &mut frame,
        6,
        Some(seen),
        0,
        |_| panic!("`pre` must not run for a kept hold"),
    ) else {
        panic!("capture refused");
    };
    assert!(got.kept);
    assert!(shared.hold().held(), "hold B was ended early");
    assert_eq!(frame.size(), (0, 0), "a kept hold captures nothing");
    assert!(shared
        .with_terminal(LockSite::Other, |t| t.sync_output())
        .expect("lock"));
}

/// A hold that already ended between the plan and the capture is not an error: the capture runs.
#[test]
fn a_hold_that_already_ended_is_captured_normally() {
    let shared = shared(6, 20);
    shared
        .with_terminal(LockSite::Other, |t| feed(t, b"\x1b[?2026hA"))
        .expect("lock");
    let seen = shared.hold().held_since().expect("held");
    shared
        .with_terminal(LockSite::Other, |t| feed(t, b"\x1b[?2026l"))
        .expect("lock");
    let mut frame = Frame::with_cell_cap(CELL_CAP);
    let TryLock::Done(Ok(got)) = shared.capture_frame(
        LockSite::Draw,
        LockMode::Block,
        &mut frame,
        6,
        Some(seen),
        0,
        |_| false,
    ) else {
        panic!("capture refused");
    };
    assert!(!got.kept);
    assert_eq!(frame.row(0).cells()[0].scalar(), Some('A'));
}
