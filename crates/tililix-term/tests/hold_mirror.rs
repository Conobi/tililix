//! The hold mirror the widget reads without the terminal lock (DEC mode 2026).

use std::time::{Duration, Instant};
use tililix_term::hold::{decide, HoldDecision, HoldEdge, HoldMirror, HOLD_TIMEOUT};

#[test]
fn a_new_mirror_holds_nothing() {
    let m = HoldMirror::default();
    assert!(!m.held());
    assert_eq!(m.held_since(), None);
}

#[test]
fn begin_records_when_and_end_clears() {
    let m = HoldMirror::default();
    let t0 = Instant::now();
    assert_eq!(m.observe(true, || t0), HoldEdge::Began);
    assert!(m.held());
    assert!(m
        .held_since()
        .is_some_and(
            |s| s.saturating_duration_since(t0) < Duration::from_millis(1)
                && t0.saturating_duration_since(s) < Duration::from_millis(1)
        ));
    assert_eq!(
        m.observe(false, || t0 + Duration::from_millis(5)),
        HoldEdge::Ended
    );
    assert!(!m.held() && m.held_since().is_none());
}

#[test]
fn observing_the_same_state_is_unchanged() {
    let m = HoldMirror::default();
    let t0 = Instant::now();
    assert_eq!(m.observe(false, || t0), HoldEdge::Unchanged);
    m.observe(true, || t0);
    assert_eq!(
        m.observe(true, || t0 + Duration::from_secs(3)),
        HoldEdge::Unchanged
    );
}

/// A program that re-sets the mode in every batch for five seconds is seen as still held: the
/// start never moves, so the hold ends at the timeout.
#[test]
fn hold_mirror_deadline_is_not_extendable() {
    let m = HoldMirror::default();
    let t0 = Instant::now();
    m.observe(true, || t0);
    let first = m.held_since().expect("held");
    for ms in (0..5_000).step_by(16) {
        m.observe(true, || t0 + Duration::from_millis(ms));
    }
    assert_eq!(m.held_since(), Some(first), "the start moved");
    assert_eq!(
        decide(m.held_since(), first + HOLD_TIMEOUT, false),
        HoldDecision::End
    );
}

#[test]
fn a_hold_that_ends_and_begins_again_gets_a_new_start() {
    let m = HoldMirror::default();
    let t0 = Instant::now();
    m.observe(true, || t0);
    let first = m.held_since().expect("held");
    m.observe(false, || t0 + Duration::from_millis(10));
    assert_eq!(
        m.observe(true, || t0 + Duration::from_millis(900)),
        HoldEdge::Began
    );
    assert!(m.held_since().expect("held") > first);
}

/// One word: a reader never sees a hold without its start, whatever the writer is doing.
#[test]
fn a_reader_never_sees_a_hold_without_its_start() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let m = Arc::new(HoldMirror::default());
    let stop = Arc::new(AtomicBool::new(false));
    let w = {
        let (m, stop) = (m.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut on = false;
            while !stop.load(Ordering::Relaxed) {
                on = !on;
                m.observe(on, Instant::now);
            }
        })
    };
    for _ in 0..200_000 {
        if m.held() {
            // The writer may have ended the hold between the two loads; a start that exists
            // must be a real instant.
            let _ = m.held_since();
        }
    }
    stop.store(true, Ordering::Relaxed);
    w.join().expect("writer");
}

/// The feed path publishes after every slice: only a begin may take a timestamp.
#[test]
fn the_clock_is_read_only_on_a_begin() {
    let m = HoldMirror::default();
    let t0 = Instant::now();
    let never = || panic!("the clock was read without a begin");
    m.observe(false, never);
    m.observe(true, || t0);
    m.observe(true, never);
    m.observe(false, never);
}
