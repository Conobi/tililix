//! Idle history maintenance timer display tests; each runs alone through scripts/gtk-test.sh.

use super::visibility_tests::{focused_pane, seeded_app, terminal};
use super::*;
use tililix_core::bench::LockSite;

/// `lines` numbered lines, fed through the pane's own output path.
fn print_history(pane: &TerminalWidget, lines: usize) {
    let text: String = (0..lines)
        .map(|n| format!("history {n:06}: the quick brown fox jumps over the lazy dog\r\n"))
        .collect();
    pane.process_output(text.as_bytes());
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh an_idle_pane_with_stage_work"]
fn an_idle_pane_with_stage_work_drains_it() {
    crate::test_display::init_test_display();
    let (app, _wid, tid) = seeded_app();
    let pane = terminal(&app, tid, focused_pane(&app, tid));
    print_history(&pane, 20_000);
    let remaining = |pane: &TerminalWidget| {
        pane.imp()
            .with_terminal(LockSite::Other, |t| t.work_remaining())
            .expect("a terminal")
    };
    // One fire per frame, as the timer would, until the stage is empty (bounded).
    let mut fires = 0;
    while !remaining(&pane).is_empty() && fires < 10_000 {
        pane.imp().fire_maintain_timer_for_test();
        fires += 1;
    }
    assert!(remaining(&pane).is_empty(), "work left after {fires} fires");
    assert!(pane.imp().maintain_steps() > 0, "a step ran");
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_busy_terminal_defers"]
fn a_busy_terminal_defers_the_timer_without_blocking() {
    crate::test_display::init_test_display();
    let (app, _wid, tid) = seeded_app();
    let pane = terminal(&app, tid, focused_pane(&app, tid));
    print_history(&pane, 2_000);
    // Settle: one fire with no output since arming runs a step.
    pane.imp().fire_maintain_timer_for_test();
    let before = pane.imp().maintain_steps();
    let shared = pane.imp().shared_for_test().expect("a terminal");
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        shared.with_terminal(LockSite::Other, |_| {
            locked_tx.send(()).expect("main is listening");
            release_rx.recv().expect("main releases");
        });
    });
    locked_rx.recv().expect("the holder has the lock");
    let start = Instant::now();
    pane.imp().fire_maintain_timer_for_test();
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "the fire waited"
    );
    assert_eq!(pane.imp().maintain_steps(), before, "no step ran");
    assert!(pane.imp().maintain_timer_armed(), "retried after a frame");
    release_tx.send(()).expect("the holder is waiting");
    holder.join().expect("the holder thread");
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh output_keeps_the_timer_quiet"]
fn output_keeps_the_timer_quiet() {
    crate::test_display::init_test_display();
    let (app, _wid, tid) = seeded_app();
    let pane = terminal(&app, tid, focused_pane(&app, tid));
    print_history(&pane, 100);
    assert!(pane.imp().maintain_timer_armed(), "output armed the timer");
    let before = pane.imp().maintain_steps();
    // More output after arming: the fire waits another quiet spell instead of running a step.
    print_history(&pane, 100);
    pane.imp().fire_maintain_timer_for_test();
    assert_eq!(pane.imp().maintain_steps(), before);
    assert!(pane.imp().maintain_timer_armed(), "waits again");
}
