//! Idle scrollback compression wake-path display tests; each runs alone through
//! scripts/gtk-test.sh. Real glib timers, real libghostty-vt; every pump has a deadline (none holds the terminal lock while pumping).

use super::visibility_tests::{focused_pane, seeded_app, terminal};
use super::*;
use glib::prelude::ObjectExt;
use tililix_core::bench::LockSite;
use tililix_vt::MemoryUsage;

const WAIT: Duration = Duration::from_secs(15);

/// `lines` numbered lines of compressible text, fed through the pane's own output path.
fn print_history(pane: &TerminalWidget, lines: usize) {
    let mut text = String::with_capacity(lines * 64);
    for n in 0..lines {
        text.push_str(&format!(
            "history {n:06}: the quick brown fox jumps over the lazy dog\r\n"
        ));
    }
    pane.process_output(text.as_bytes());
}

fn usage(pane: &TerminalWidget) -> MemoryUsage {
    pane.imp()
        .with_terminal(LockSite::Other, |t| t.memory_usage())
        .expect("a terminal")
}

/// The front pane of a fresh window, nothing printed yet.
fn fresh_pane() -> (Application, TerminalWidget) {
    let (app, _wid, tid) = seeded_app();
    let pane = terminal(&app, tid, focused_pane(&app, tid));
    (app, pane)
}

/// Prints `lines` lines and checks the history spans several pages, none compressed yet.
fn load(pane: &TerminalWidget, lines: usize) {
    print_history(pane, lines);
    let before = usage(pane);
    assert!(before.pages > 4, "only {} pages of history", before.pages);
    assert_eq!(before.compressed_pages, 0);
    // The fresh pane's own empty pass (its first draw armed the timer) is not the test's.
    pane.imp().reset_compression_counts_for_test();
}

/// A pane with `lines` lines of history, nothing compressed yet.
fn loaded(lines: usize) -> (Application, TerminalWidget) {
    let (app, pane) = fresh_pane();
    load(&pane, lines);
    (app, pane)
}

/// Waits for the first completed pass and returns the memory then.
fn compressed(pane: &TerminalWidget) -> MemoryUsage {
    assert!(
        pump_until(WAIT, || pane.imp().compression_passes() >= 1),
        "no pass completed"
    );
    let packed = usage(pane);
    assert!(packed.compressed_pages > 0, "nothing was compressed");
    packed
}

use crate::application::Application;

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh compression_idle_pane_compresses_its_history"]
fn compression_idle_pane_compresses_its_history() {
    let (_app, pane) = loaded(20_000);
    let resident = usage(&pane).resident_bytes;
    // The re-arm after a pending batch is the short back-off, not the quiet interval.
    let mut shortest = None::<Duration>;
    assert!(
        pump_until(WAIT, || {
            if let Some(d) = pane.imp().compression_last_delay() {
                shortest = Some(shortest.map_or(d, |s| s.min(d)));
            }
            pane.imp().compression_passes() >= 1
        }),
        "no pass completed"
    );
    assert!(
        shortest.is_some_and(|d| d < Duration::from_millis(100)),
        "a pass re-armed no short back-off: {shortest:?}"
    );
    let after = usage(&pane);
    assert!(after.compressed_pages > 0, "nothing was compressed");
    assert!(
        after.resident_bytes * 2 < resident,
        "{after:?} vs {resident} B"
    );
    assert!(
        !pane.imp().compression_timer_armed(),
        "a completed pass left the timer armed"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh compression_waits_for_quiet"]
fn compression_waits_for_quiet() {
    let (_app, pane) = loaded(20_000);
    // Output that scrolls (a moved token) every 100 ms never leaves the 250 ms quiet period.
    // The gate's clock is advanced by hand and the timer fired, so no real time passes.
    for _ in 0..8 {
        pane.imp().advance_compression_clock_for_test(100);
        print_history(&pane, 10);
        pane.imp().fire_compression_timer_for_test();
        assert_eq!(
            pane.imp().compression_steps(),
            0,
            "a step ran while the token kept moving"
        );
    }
    pane.imp().advance_compression_clock_for_test(1_000);
    pane.imp().fire_compression_timer_for_test();
    assert!(
        pane.imp().compression_steps() > 0,
        "compression never started after the output stopped"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh compression_output_without_a_token_change_does_not_delay"]
fn compression_output_without_a_token_change_does_not_delay() {
    let (_app, pane) = loaded(20_000);
    // A program redrawing in place (a spinner): output every 100 ms, no scroll, no token.
    // The gate's clock is advanced by hand and the timer fired, so no real time passes.
    for _ in 0..8 {
        pane.imp().advance_compression_clock_for_test(100);
        pane.process_output(b"\x1b[1;1Hx");
        pane.imp().fire_compression_timer_for_test();
    }
    assert!(
        pane.imp().compression_steps() > 0,
        "constant in-place output starved compression"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh compression_hidden_pane_still_compresses"]
fn compression_hidden_pane_still_compresses() {
    let (_app, pane) = fresh_pane();
    // Hidden before any output, so only the output wake can arm the timer (no draw ever runs).
    pane.imp().force_toplevel_for_test(Some(true), Some(true));
    assert!(!pane.imp().is_visible());
    load(&pane, 20_000);
    compressed(&pane);
    assert!(!pane.imp().is_visible(), "the pane was revealed");
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh compression_hidden_resize_keeps_the_history_compressed"]
fn compression_hidden_resize_keeps_the_history_compressed() {
    let (_app, pane) = fresh_pane();
    pane.imp().force_toplevel_for_test(Some(true), Some(true));
    load(&pane, 20_000);
    let packed = compressed(&pane);

    // A resize reflows the history without leaving it resident, and moves the token; a
    // hidden pane copies nothing but must still hand the token to the gate.
    let passes = pane.imp().compression_passes();
    pane.imp()
        .resize_terminal_and_copy(|t| t.resize(24, 100))
        .expect("the lock")
        .expect("resize");
    let resident = |u: MemoryUsage| u.pages - u.compressed_pages;
    assert!(
        resident(usage(&pane)) <= resident(packed) + 8,
        "the resize left the history resident"
    );
    assert!(
        pump_until(WAIT, || pane.imp().compression_passes() > passes),
        "a hidden pane's resize never led to recompression"
    );
    assert!(usage(&pane).compressed_pages > 0);
    assert!(!pane.imp().is_visible(), "the pane was revealed");
}

/// The pane's lazy reflow counters.
fn reflow_state(pane: &TerminalWidget) -> tililix_vt::ReflowState {
    pane.imp()
        .with_terminal(LockSite::Other, |t| t.reflow_state())
        .expect("a terminal")
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh reflow_steps_run_after_a_resize_and_the_timer_stops"]
fn reflow_steps_run_after_a_resize_and_the_timer_stops() {
    let (_app, pane) = loaded(60_000);
    pane.imp()
        .resize_terminal_and_copy(|t| t.resize(24, 40))
        .expect("the lock")
        .expect("resize");
    let stale = reflow_state(&pane).stale_rows;
    assert!(stale > 0, "the resize reflowed everything at once");
    assert!(
        pane.imp().compression_timer_armed(),
        "stale rows left no timer to reflow them"
    );
    // Quiet is waited out by moving the gate's clock, not by sleeping.
    pane.imp().advance_compression_clock_for_test(1_000);
    pane.imp().fire_compression_timer_for_test();
    assert_eq!(pane.imp().reflow_steps(), 1);
    assert!(
        reflow_state(&pane).stale_rows < stale,
        "a step reflowed nothing"
    );

    wait_for("the reflow never ended", || {
        reflow_state(&pane).stale_rows == 0
    });
    assert!(
        pump_until(WAIT, || pane.imp().compression_passes() >= 1),
        "no compression pass followed the reflow"
    );
    assert!(
        !pane.imp().compression_timer_armed(),
        "the timer was left armed"
    );
}

/// `pane` resized to `cols` columns under the lock, as the pane's own resize does.
fn resize_to(pane: &TerminalWidget, cols: usize) {
    pane.imp()
        .resize_terminal_and_copy(|t| t.resize(24, cols))
        .expect("the lock")
        .expect("resize");
}

/// The text the pane's snapshot shows, after a copy under a blocking lock.
fn shown(pane: &TerminalWidget) -> Vec<String> {
    pane.imp().refresh_snapshot_blocking();
    pane.imp().snapshot_text()
}

/// The history line `history_line(n)` prints: `print_history`'s text.
fn history_line(n: usize) -> String {
    format!("history {n:06}: the quick brown fox jumps over the lazy dog")
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh reflow_a_resize_draws_at_once_and_the_bottom_is_right"]
fn reflow_a_resize_draws_at_once_and_the_bottom_is_right() {
    let (_app, pane) = loaded(60_000);
    resize_to(&pane, 40);
    assert!(
        reflow_state(&pane).stale_rows > 0,
        "the resize reflowed it all"
    );
    // The new grid was copied in the resize's own hold, not by a later draw.
    assert_eq!(
        pane.imp().frame.lock_uses.borrow().last().copied(),
        Some("resize-copy")
    );
    let rows = pane.imp().snapshot_text();
    assert_eq!(rows.len(), 24);
    let last = history_line(59_999);
    assert!(
        rows.iter().any(|r| r.as_str() == &last[..40]),
        "the newest line, wrapped at 40: {rows:?}"
    );
    assert!(rows.iter().any(|r| r.as_str() == &last[40..]));
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh reflow_stale_history_shows_its_old_width_then_rewraps"]
fn reflow_stale_history_shows_its_old_width_then_rewraps() {
    let (_app, pane) = loaded(60_000);
    resize_to(&pane, 40);
    pane.imp()
        .with_terminal(LockSite::Other, |t| t.scroll_viewport_to_row(0));
    let rows = shown(&pane);
    // Old width: each row is a whole 59-column line, clipped to the 40 the pane shows.
    assert_eq!(rows[0], history_line(0)[..40]);
    assert_eq!(
        rows[1],
        history_line(1)[..40],
        "rows are still the old lines"
    );
    assert!(reflow_state(&pane).viewport_stale);
    let within_bounds = |pane: &TerminalWidget| {
        let (total, offset, len) = pane
            .imp()
            .with_terminal(LockSite::Other, |t| t.scrollbar_state())
            .expect("a terminal");
        assert!(offset + len <= total, "{offset} + {len} past {total}");
        total
    };
    let before = within_bounds(&pane);
    // The viewport is on stale rows: the timer needs no quiet period and steps by itself.
    wait_for("the reflow never ended", || {
        reflow_state(&pane).stale_rows == 0
    });
    let rows = shown(&pane);
    assert_eq!(rows[0], history_line(0)[..40]);
    assert_eq!(rows[1], history_line(0)[40..], "the line re-wrapped");
    assert!(
        within_bounds(&pane) > before,
        "the total grew with the wrapped rows"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh reflow_a_resize_drag_spends_no_steps_until_quiet"]
fn reflow_a_resize_drag_spends_no_steps_until_quiet() {
    let (_app, pane) = loaded(60_000);
    for cols in [39, 38, 37, 36, 35] {
        pane.imp().advance_compression_clock_for_test(100);
        resize_to(&pane, cols);
        pane.imp().fire_compression_timer_for_test();
        assert_eq!(pane.imp().reflow_steps(), 0, "a step ran at {cols} columns");
    }
    pane.imp().advance_compression_clock_for_test(1_000);
    pane.imp().fire_compression_timer_for_test();
    assert!(
        pane.imp().reflow_steps() >= 1,
        "the quiet period never ended"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh reflow_a_stale_viewport_skips_the_quiet_wait"]
fn reflow_a_stale_viewport_skips_the_quiet_wait() {
    let (_app, pane) = loaded(60_000);
    resize_to(&pane, 40);
    // Looking at the bottom: stale rows wait for quiet.
    pane.imp().fire_compression_timer_for_test();
    assert_eq!(
        pane.imp().reflow_steps(),
        0,
        "a step ran inside the quiet period"
    );
    // Looking at stale rows: no wait.
    pane.imp()
        .with_terminal(LockSite::Other, |t| t.scroll_viewport_to_row(0));
    pane.imp().fire_compression_timer_for_test();
    assert_eq!(pane.imp().reflow_steps(), 1, "the boost never started");
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh reflow_a_hidden_pane_finishes_and_recompresses"]
fn reflow_a_hidden_pane_finishes_and_recompresses() {
    let (_app, pane) = fresh_pane();
    pane.imp().force_toplevel_for_test(Some(true), Some(true));
    load(&pane, 60_000);
    compressed(&pane);
    let passes = pane.imp().compression_passes();
    resize_to(&pane, 40);
    assert!(reflow_state(&pane).stale_rows > 0);
    wait_for("a hidden pane's reflow never ended", || {
        reflow_state(&pane).stale_rows == 0
    });
    // Compression steps interleave with the reflow, so a pass can end before it does: the
    // pane is done when nothing is stale and the timer stopped looking.
    wait_for("the timer never stopped", || {
        !pane.imp().compression_timer_armed()
    });
    assert!(
        pane.imp().compression_passes() > passes,
        "no pass completed"
    );
    assert!(usage(&pane).compressed_pages > 0);
    assert!(!pane.imp().is_visible(), "the pane was revealed");
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh reflow_a_disposed_pane_is_not_kept_alive_mid_reflow"]
fn reflow_a_disposed_pane_is_not_kept_alive_mid_reflow() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let text: String = (0..60_000)
        .map(|n| format!("{}\r\n", history_line(n)))
        .collect();
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.feed(text.as_bytes()));
    resize_to(&widget, 40);
    assert!(reflow_state(&widget).stale_rows > 0);
    assert!(
        widget.imp().compression_timer_armed(),
        "no timer for the reflow"
    );
    let weak = widget.downgrade();
    drop(widget);
    wait_for("the reflow timer holds the pane alive", || {
        weak.upgrade().is_none()
    });
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh compression_complete_parks_and_a_newline_wakes"]
fn compression_complete_parks_and_a_newline_wakes() {
    let (_app, pane) = loaded(20_000);
    compressed(&pane);
    assert!(!pane.imp().compression_timer_armed());

    // A character that scrolls nothing moves no token: no pass.
    let steps = pane.imp().compression_steps();
    pane.process_output(b"x");
    pane.imp().advance_compression_clock_for_test(1_000);
    pane.imp().fire_compression_timer_for_test();
    assert_eq!(
        pane.imp().compression_steps(),
        steps,
        "output that moved no token started a pass (if a plain character moves the token, stop and report)"
    );

    // Enter at the bottom of a full screen scrolls: the token moves and a pass follows.
    let passes = pane.imp().compression_passes();
    pane.process_output(b"\r\n");
    assert!(
        pump_until(WAIT, || pane.imp().compression_passes() > passes),
        "a newline at the bottom started no pass"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh compression_scroll_wakes_a_pass"]
fn compression_scroll_wakes_a_pass() {
    let (_app, pane) = loaded(20_000);
    compressed(&pane);
    let passes = pane.imp().compression_passes();
    // A viewport scroll moves the token: the draw that follows sees it.
    pane.imp()
        .with_terminal(LockSite::Other, |t| t.scroll_viewport_to_row(0));
    pane.imp().queue_draw();
    assert!(
        pump_until(WAIT, || pane.imp().compression_passes() > passes),
        "a scroll woke no pass"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh compression_search_open_keeps_the_history_compressed"]
fn compression_search_open_keeps_the_history_compressed() {
    TerminalWidget::start_maintainers_for_test();
    let (_app, pane) = loaded(20_000);
    let packed = compressed(&pane);

    // The pane's maintainer fills its text copy: lock turns that read the whole
    // history without restoring a page. No query is typed; nothing is posted back.
    pane.open_find();
    wait_for("the search maintainer never started", || {
        pane.search_maintainer_running_for_test()
    });
    wait_for("the fill never ended", || pane.search_settled_for_test());
    let after = usage(&pane);
    assert!(
        after.pages - after.compressed_pages <= packed.pages - packed.compressed_pages + 8,
        "the fill restored history pages"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh compression_busy_terminal_retries_after_the_quiet_interval"]
fn compression_busy_terminal_retries_after_the_quiet_interval() {
    let (_app, pane) = loaded(20_000);
    let shared = pane.imp().shared_for_test().expect("a terminal");
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = {
        let shared = shared.clone();
        std::thread::spawn(move || {
            let _guard = shared.lock().expect("lock");
            locked_tx.send(()).expect("the test waits");
            let _ = release_rx.recv();
        })
    };
    locked_rx.recv().expect("the holder locked");
    let steps = pane.imp().compression_steps();
    pane.imp().fire_compression_timer_for_test();
    assert_eq!(
        pane.imp().compression_steps(),
        steps,
        "a step ran on a busy terminal"
    );
    assert_eq!(
        pane.imp().compression_last_delay(),
        Some(Duration::from_millis(250)),
        "a busy terminal is retried after the quiet interval"
    );
    assert!(pane.imp().compression_timer_armed());
    drop(release_tx);
    holder.join().expect("holder");
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh compression_disposed_widget_is_not_kept_alive_by_its_timer"]
fn compression_disposed_widget_is_not_kept_alive_by_its_timer() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    widget
        .imp()
        .arm_compression_timer_for_test(Duration::from_secs(10));
    assert!(widget.imp().compression_timer_armed());
    let weak = widget.downgrade();
    drop(widget);
    wait_for("the timer closure holds the pane alive", || {
        weak.upgrade().is_none()
    });
    assert!(
        weak.upgrade().is_none(),
        "the timer closure holds the pane alive"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh compression_copying_a_selection_recompresses_what_it_read"]
fn compression_copying_a_selection_recompresses_what_it_read() {
    let (_app, pane) = loaded(20_000);
    compressed(&pane);
    assert!(!pane.imp().compression_timer_armed());

    // Reading the selection can restore history pages without moving the token.
    pane.imp().set_selection((0, 0), (3, 10));
    let passes = pane.imp().compression_passes();
    assert!(pane.imp().selection_text().is_some(), "nothing selected");
    assert!(
        pane.imp().compression_timer_armed(),
        "a selection copy left the compressor parked"
    );
    assert!(
        pump_until(WAIT, || pane.imp().compression_passes() > passes),
        "no pass followed the copy"
    );
}
