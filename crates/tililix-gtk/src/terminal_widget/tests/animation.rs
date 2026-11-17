//! Kitty animation wake-path display tests; each runs alone through
//! scripts/gtk-test.sh. Real glib timers, short gaps; every pump has a deadline (none holds the terminal lock while pumping).

use super::pacer_tests::{renders, two_panes};
use super::visibility_tests::{
    activate, background_tab, focused_pane, seeded_app, split, terminal,
};
use super::*;
use glib::prelude::ObjectExt;
use std::collections::HashSet;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WAIT: Duration = Duration::from_secs(5);

/// A two-frame animation (red then blue, `gap_ms` each) as image 1 over one
/// cell; `extra` is appended to the run command (`",v=2"` plays it once).
fn animation(gap_ms: u32, extra: &str) -> Vec<u8> {
    format!(
        "\x1b_Ga=T,f=32,i=1,s=1,v=1,c=1,r=1,q=2;/wAA/w==\x1b\\\
         \x1b_Ga=f,f=32,i=1,s=1,v=1,z={gap_ms},q=2;AAD//w==\x1b\\\
         \x1b_Ga=a,i=1,r=1,z={gap_ms},q=2\x1b\\\
         \x1b_Ga=a,i=1,s=3{extra},q=2\x1b\\"
    )
    .into_bytes()
}

/// A third (green) frame for the animation above.
fn extra_frame(gap_ms: u32) -> Vec<u8> {
    format!("\x1b_Ga=f,f=32,i=1,s=1,v=1,z={gap_ms},q=2;AP8A/w==\x1b\\").into_bytes()
}

/// The first pixel of image 1 in the pane's snapshot.
fn shown_pixel(pane: &TerminalWidget) -> Option<[u8; 4]> {
    let snap = pane.imp().snapshot();
    let image = snap.kitty().images.get(&1)?;
    Some([image.rgba[0], image.rgba[1], image.rgba[2], image.rgba[3]])
}

/// The front pane of a fresh window, animation fed and its timer armed.
fn playing(gap_ms: u32) -> (Application, TerminalWidget) {
    let (app, _wid, tid) = seeded_app();
    let pane = terminal(&app, tid, focused_pane(&app, tid));
    pane.process_output(&animation(gap_ms, ""));
    assert!(
        pump_until(WAIT, || pane.animation_timer_armed_and_ticked()),
        "the animation never started"
    );
    (app, pane)
}

impl TerminalWidget {
    fn animation_timer_armed_and_ticked(&self) -> bool {
        self.imp().animation_timer_armed() && self.imp().animation_ticks() >= 2
    }
}

use crate::application::Application;

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_plays_without_pty_output"]
fn animation_plays_without_pty_output() {
    let (_app, pane) = playing(30);
    let mut seen = HashSet::new();
    let both = pump_until(WAIT, || {
        seen.extend(shown_pixel(&pane));
        seen.contains(&RED) && seen.contains(&BLUE)
    });
    assert!(both, "only {seen:?} reached the snapshot");
    assert!(
        pane.imp().animation_timer_armed(),
        "a looping animation keeps its timer"
    );

    let (ticks, refreshes) = (
        pane.imp().animation_ticks(),
        pane.imp().frame.refreshes.get(),
    );
    assert!(
        pump_until(WAIT, || pane.imp().animation_ticks() > ticks
            && pane.imp().frame.refreshes.get() > refreshes),
        "the timer stopped re-arming, or frames advanced with no draw"
    );

    // Frames reach the screen at the animation's pace (30 ms gaps), not at the
    // cursor blink's: a draw that waits for the next blink shows far fewer changes.
    let mut last = shown_pixel(&pane);
    let mut changes = 0u32;
    pump_until(Duration::from_millis(600), || {
        let now = shown_pixel(&pane);
        changes += u32::from(now != last);
        last = now;
        false
    });
    assert!(
        changes >= 4,
        "only {changes} frame changes reached the snapshot in 600 ms"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_idle_pane_arms_no_timer"]
fn animation_idle_pane_arms_no_timer() {
    let (app, _wid, tid) = seeded_app();
    let pane = terminal(&app, tid, focused_pane(&app, tid));
    // A frame-count wait: no timer may arm in these frames.
    wait_frames(&pane, 10);
    assert!(
        !pane.imp().animation_timer_armed(),
        "an image-less pane armed a timer"
    );
    assert!(
        pane.imp().animation_ticks() <= 2,
        "{} ticks at idle",
        pane.imp().animation_ticks()
    );
    let settled = pane.imp().animation_ticks();
    pane.process_output(b"plain output\r\n");
    // A frame-count wait: nothing may happen in these frames.
    wait_frames(&pane, 6);
    assert!(!pane.imp().animation_timer_armed());
    for i in 0..5 {
        pane.process_output(format!("more {i}\r\n").as_bytes());
        await_frame(&pane);
    }
    assert_eq!(
        pane.imp().animation_ticks(),
        settled,
        "plain output (same storage generation) must not tick"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_stop_ends_the_timer"]
fn animation_stop_ends_the_timer() {
    let (_app, pane) = playing(30);
    pane.process_output(b"\x1b_Ga=a,i=1,s=1,q=2\x1b\\");
    assert!(
        pump_until(WAIT, || !pane.imp().animation_timer_armed()),
        "a stopped animation kept its timer"
    );
    let ticks = pane.imp().animation_ticks();
    // A frame-count wait: nothing may happen in these frames.
    wait_frames(&pane, 6);
    assert_eq!(
        pane.imp().animation_ticks(),
        ticks,
        "ticks went on after the stop"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_loop_budget_ends_on_the_last_frame"]
fn animation_loop_budget_ends_on_the_last_frame() {
    let (app, _wid, tid) = seeded_app();
    let pane = terminal(&app, tid, focused_pane(&app, tid));
    pane.process_output(&animation(30, ",v=2"));
    let done = pump_until(WAIT, || {
        shown_pixel(&pane) == Some(BLUE) && !pane.imp().animation_timer_armed()
    });
    assert!(done, "the single loop did not end on the blue frame");
    let ticks = pane.imp().animation_ticks();
    // A frame-count wait: nothing may happen in these frames.
    wait_frames(&pane, 6);
    assert_eq!(shown_pixel(&pane), Some(BLUE));
    assert_eq!(pane.imp().animation_ticks(), ticks);
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_hidden_pane_arms_no_timer"]
fn animation_hidden_pane_arms_no_timer() {
    let (_app, pane) = playing(30);
    pane.imp().force_toplevel_for_test(Some(true), Some(true));
    assert!(!pane.imp().is_visible());
    assert!(
        !pane.imp().animation_timer_armed(),
        "hide left the timer armed"
    );

    // A fire that raced the hide ticks nothing and arms nothing.
    let frozen = pane.imp().animation_ticks();
    pane.imp().fire_animation_timer_for_test();
    assert_eq!(pane.imp().animation_ticks(), frozen);
    assert!(!pane.imp().animation_timer_armed());
    // A frame-count wait: nothing may happen in these frames.
    wait_frames(&pane, 6);
    assert_eq!(pane.imp().animation_ticks(), frozen, "a hidden pane ticked");

    // Reveal arms a 0 ms timer; the first tick follows.
    pane.imp().force_toplevel_for_test(None, None);
    assert!(pane.imp().animation_timer_armed(), "reveal armed no timer");
    assert_eq!(pane.imp().animation_last_delay(), Some(Duration::ZERO));
    assert_eq!(pane.imp().animation_ticks(), frozen, "armed, not yet fired");
    assert!(pump_until(WAIT, || pane.imp().animation_ticks() > frozen));
    assert!(pane.imp().animation_timer_armed(), "playback resumed");
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_background_tab_pauses_and_resumes"]
fn animation_background_tab_pauses_and_resumes() {
    let (app, wid, tid) = seeded_app();
    let pane = terminal(&app, tid, focused_pane(&app, tid));
    pane.process_output(&animation(30, ""));
    assert!(pump_until(WAIT, || pane.imp().animation_ticks() >= 2));
    let bg = background_tab(&app, wid, tid);
    activate(&app, wid, bg);
    assert!(!pane.imp().is_visible());
    assert!(!pane.imp().animation_timer_armed());
    let frozen = pane.imp().animation_ticks();
    // A frame-count wait: nothing may happen in these frames.
    wait_frames(&pane, 6);
    assert_eq!(pane.imp().animation_ticks(), frozen);
    activate(&app, wid, tid);
    assert!(pump_until(WAIT, || pane.imp().animation_ticks() > frozen
        && pane.imp().animation_timer_armed()));
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_kick_replaces_a_slow_timer"]
fn animation_kick_replaces_a_slow_timer() {
    let (_app, pane) = playing(3000);
    assert!(
        pane.imp()
            .animation_last_delay()
            .is_some_and(|d| d >= Duration::from_millis(2500)),
        "the timer should be waiting out a 3 s gap: {:?}",
        pane.imp().animation_last_delay()
    );
    let (ticks, kicks) = (pane.imp().animation_ticks(), pane.imp().animation_kicks());
    let started = Instant::now();
    pane.process_output(&extra_frame(3000));
    assert!(
        pump_until(Duration::from_millis(1500), || pane.imp().animation_ticks()
            > ticks),
        "a new frame waited for the slow timer"
    );
    assert!(started.elapsed() < Duration::from_millis(2000));
    assert!(
        pane.imp().animation_kicks() > kicks,
        "no kick replaced the timer"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_kick_backs_off_after_a_long_tick_hold"]
fn animation_kick_backs_off_after_a_long_tick_hold() {
    let (_app, pane) = playing(3000);
    let kicks = pane.imp().animation_kicks();
    pane.imp()
        .set_animation_hold_for_test(Duration::from_millis(200));
    pane.process_output(&extra_frame(3000));
    assert!(
        pump_until(WAIT, || pane.imp().animation_kicks() > kicks),
        "no kick replaced the timer"
    );
    // 4 x 200 ms after the tick ended, not at once.
    assert!(
        pane.imp()
            .animation_last_delay()
            .is_some_and(|d| d >= Duration::from_millis(500)),
        "the kick ignored the tick's hold: {:?}",
        pane.imp().animation_last_delay()
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_screen_switch_kicks_the_new_screen"]
fn animation_screen_switch_kicks_the_new_screen() {
    let (_app, pane) = playing(30);
    let kicks = pane.imp().animation_kicks();
    pane.process_output(b"\x1b[?1049h");
    assert!(
        pump_until(WAIT, || pane.imp().animation_kicks() > kicks
            && !pane.imp().animation_timer_armed()),
        "the alternate screen has no animation: its kick must arm nothing"
    );
    let parked = pane.imp().animation_ticks();
    // A frame-count wait: nothing may happen in these frames.
    wait_frames(&pane, 6);
    assert_eq!(
        pane.imp().animation_ticks(),
        parked,
        "the main screen's animation ticked"
    );

    let advances = pane.imp().animation_advances();
    pane.process_output(b"\x1b[?1049l");
    assert!(
        pump_until(WAIT, || pane.imp().animation_advances() > advances),
        "switching back did not restart the main screen's animation"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_unfocused_pane_draws_at_the_pacer_cadence"]
fn animation_unfocused_pane_draws_at_the_pacer_cadence() {
    let (_app, _window, _focused, unfocused) = two_panes();
    unfocused.process_output(&animation(10, ""));
    assert!(pump_until(WAIT, || unfocused.imp().animation_ticks() >= 2));
    let (before, advances) = (renders(&unfocused), unfocused.imp().animation_advances());
    let started = crate::window::pacer_now();
    // Run until enough frames advanced (bounded), then judge the cap over what elapsed.
    assert!(
        pump_until(WAIT, || unfocused.imp().animation_advances() - advances
            >= 10),
        "fewer than 10 frames advanced"
    );
    let elapsed = crate::window::pacer_now() - started;
    let drawn = renders(&unfocused) - before;
    let advanced = unfocused.imp().animation_advances() - advances;
    let interval = tililix_term::pacing::UNFOCUSED_INTERVAL.as_micros();
    let cap = u64::try_from(elapsed.as_micros().div_ceil(interval)).unwrap_or(u64::MAX) + 2;
    assert!(advanced >= 10);
    assert!(drawn > 0, "the unfocused animation never drew");
    assert!(
        drawn <= cap,
        "{drawn} renders over {elapsed:?}, 30 Hz cap {cap}"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_window_move_draws_the_last_frame"]
fn animation_window_move_draws_the_last_frame() {
    let (app, wid, tid) = seeded_app();
    let first = focused_pane(&app, tid);
    let moved = split(&app, tid, first);
    let term = terminal(&app, tid, moved);
    let old_window = app.window_widget(wid).expect("window");
    // One loop of 60 ms frames: the last frame is still ahead at the tear-off.
    term.process_output(&animation(60, ",v=2"));
    let torn = app
        .workspace()
        .borrow_mut()
        .tear_off_pane_to_new_window(tid, moved)
        .expect("a tear-off");
    crate::reconcile::apply(&app, &torn);
    let (new_wid, new_tid) = app
        .workspace()
        .borrow()
        .locate_pane(moved)
        .expect("the pane lives on");
    assert_ne!(new_wid, wid);
    let term = terminal(&app, new_tid, moved);
    assert!(
        pump_until(WAIT, || shown_pixel(&term) == Some(BLUE)),
        "the final frame never reached the moved pane"
    );
    assert!(
        !old_window.tracks_paced_pane_for_test(&term),
        "the old pacer kept the pane"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_deferred_draw_survives_a_rewire"]
fn animation_deferred_draw_survives_a_rewire() {
    let (_app, window, _focused, unfocused) = two_panes();
    // Leave the unfocused pane's draw deferred in its window's pacer: the first
    // request takes the leading edge, a second one right after is held back.
    let mut deferred = false;
    for _ in 0..5 {
        let drawn = unfocused.imp().frame.refreshes.get();
        unfocused.imp().request_output_draw();
        assert!(pump_until(WAIT, || unfocused.imp().frame.refreshes.get() > drawn));
        unfocused.imp().request_output_draw();
        if window.tracks_paced_pane_for_test(&unfocused) {
            deferred = true;
            break;
        }
    }
    assert!(deferred, "could not leave a draw deferred in the pacer");
    let before = unfocused.imp().frame.refreshes.get();
    // The window change the old pacer loses the pane on, without unmap/map.
    unfocused.imp().rewire_toplevel_for_test();
    assert!(
        !window.tracks_paced_pane_for_test(&unfocused),
        "the pacer kept the pane"
    );
    assert!(
        pump_until(Duration::from_secs(1), || unfocused
            .imp()
            .frame
            .refreshes
            .get()
            > before),
        "the draw the old pacer held back was lost"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_disposed_widget_is_not_kept_alive_by_its_timer"]
fn animation_disposed_widget_is_not_kept_alive_by_its_timer() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    // Long enough to still be pending when the pane is dropped.
    widget
        .imp()
        .arm_animation_timer_for_test(Duration::from_secs(10));
    assert!(widget.imp().animation_timer_armed());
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
#[ignore = "needs a display; run alone via scripts/gtk-test.sh animation_equal_generation_on_another_screen_kicks"]
fn animation_equal_generation_on_another_screen_kicks() {
    let (app, _wid, tid) = seeded_app();
    let pane = terminal(&app, tid, focused_pane(&app, tid));
    // Settle: the first refresh costs one kick and one tick, then nothing moves.
    await_frame(&pane);
    drain_idle();
    let seen = pane
        .imp()
        .snapshot()
        .kitty_stamp()
        .expect("kitty graphics are on");
    pane.imp().set_animation_last_tick_for_test(Some(seen));

    // The same generation on the same screen is our own tick's: no kick.
    let kicks = pane.imp().animation_kicks();
    pane.imp().consider_animation_kick(Some(seen));
    // A frame-count wait: nothing may happen in these frames.
    wait_frames(&pane, 6);
    assert_eq!(
        pane.imp().animation_kicks(),
        kicks,
        "our own generation kicked"
    );

    // The same number on the other screen is another storage's: it must kick.
    let other = tililix_vt::StorageStamp {
        screen: match seen.screen {
            tililix_vt::snapshot::ScreenKey::Primary => tililix_vt::snapshot::ScreenKey::Alternate,
            tililix_vt::snapshot::ScreenKey::Alternate => tililix_vt::snapshot::ScreenKey::Primary,
        },
        generation: seen.generation,
    };
    pane.imp().consider_animation_kick(Some(other));
    assert!(
        pump_until(WAIT, || pane.imp().animation_kicks() > kicks),
        "an equal generation of another screen did not kick"
    );
}
