//! Kitty animation tick against real libghostty-vt: the upstream reference
//! sequence, the cases where nothing plays, and what the snapshot exposes.

#![deny(unsafe_code)]

use tililix_vt::snapshot::{RenderHandle, ScreenKey, Snapshot};
use tililix_vt::{enable_kitty_graphics, Terminal};

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// 1x1 red root frame placed over one cell as image 1.
const ROOT: &str = "\x1b_Ga=T,f=32,i=1,s=1,v=1,c=1,r=1,q=2;/wAA/w==\x1b\\";
/// Same image, root frame transmitted but not placed.
const ROOT_UNPLACED: &str = "\x1b_Ga=t,f=32,i=1,s=1,v=1,q=2;/wAA/w==\x1b\\";
/// Blue second frame, 40 ms.
const BLUE_40: &str = "\x1b_Ga=f,f=32,i=1,s=1,v=1,z=40,q=2;AAD//w==\x1b\\";
/// Green third frame, 25 ms.
const GREEN_25: &str = "\x1b_Ga=f,f=32,i=1,s=1,v=1,z=25,q=2;AP8A/w==\x1b\\";
/// The root frame shows for 30 ms (it starts gapless, which would skip it).
const ROOT_GAP_30: &str = "\x1b_Ga=a,i=1,r=1,z=30,q=2\x1b\\";
const RUN: &str = "\x1b_Ga=a,i=1,s=3,q=2\x1b\\";
/// Run with a one-loop budget (`v=N` plays N-1 loops).
const RUN_ONCE: &str = "\x1b_Ga=a,i=1,s=3,v=2,q=2\x1b\\";
const LOADING: &str = "\x1b_Ga=a,i=1,s=2,q=2\x1b\\";
const STOP: &str = "\x1b_Ga=a,i=1,s=1,q=2\x1b\\";

fn kitty_terminal() -> (Terminal, RenderHandle, Snapshot) {
    let mut term = Terminal::new(24, 80, 100).expect("terminal");
    enable_kitty_graphics(&mut term, 1 << 20).expect("kitty graphics");
    term.set_cell_size(10, 20);
    let render = term.render_handle();
    (term, render, Snapshot::new())
}

fn feed_all(term: &mut Terminal, parts: &[&str]) {
    for part in parts {
        term.feed(part.as_bytes());
    }
}

fn refresh(term: &mut Terminal, render: &RenderHandle, snap: &mut Snapshot) {
    let mut guard = render.lock();
    term.begin_snapshot(&mut guard, snap);
    guard.finish_snapshot(snap);
}

fn pixel(snap: &Snapshot) -> [u8; 4] {
    let rgba = &snap.kitty().images[&1].rgba;
    [rgba[0], rgba[1], rgba[2], rgba[3]]
}

/// Mirrors upstream's "animation_tick advances a running animation" (red 30 ms,
/// blue 40 ms, looping): same clock values, same `next_ms`.
#[test]
fn a_running_animation_follows_the_upstream_reference_ticks() {
    let (mut term, render, mut snap) = kitty_terminal();
    feed_all(&mut term, &[ROOT, BLUE_40, ROOT_GAP_30, RUN]);
    refresh(&mut term, &render, &mut snap);
    assert_eq!(pixel(&snap), RED);

    // The first tick only starts the root frame's 30 ms timer.
    let t0 = term.kitty_animation_tick(1000);
    assert!(!t0.advanced);
    assert_eq!(t0.next_ms, Some(1030));

    // An early tick changes nothing and reports the same time.
    let early = term.kitty_animation_tick(1010);
    assert!(!early.advanced);
    assert_eq!(early.next_ms, Some(1030));
    assert_eq!(
        early.generation, t0.generation,
        "an idle tick moved the generation"
    );

    // On time, the blue frame shows with a new storage generation.
    let t1 = term.kitty_animation_tick(1030);
    assert!(t1.advanced);
    assert_eq!(t1.next_ms, Some(1070));
    assert!(t1.generation > t0.generation);
    refresh(&mut term, &render, &mut snap);
    assert_eq!(pixel(&snap), BLUE);

    // It loops back to the first frame.
    let t2 = term.kitty_animation_tick(1070);
    assert!(t2.advanced);
    assert_eq!(t2.next_ms, Some(1100));
    assert!(t2.generation > t1.generation);
    refresh(&mut term, &render, &mut snap);
    assert_eq!(pixel(&snap), RED);

    // After a stop command nothing plays: NO_VALUE leaves everything alone.
    term.feed(STOP.as_bytes());
    let stopped = term.kitty_animation_tick(1100);
    assert!(!stopped.advanced);
    assert_eq!(stopped.next_ms, None);
    let again = term.kitty_animation_tick(1200);
    assert_eq!(again.generation, stopped.generation);
}

#[test]
fn nothing_plays_without_an_animation() {
    let (mut term, _render, _snap) = kitty_terminal();
    let empty = term.kitty_animation_tick(0);
    assert!(!empty.advanced && empty.next_ms.is_none());

    term.feed(ROOT.as_bytes());
    let before = term.kitty_animation_tick(0);
    let after = term.kitty_animation_tick(1000);
    assert!(
        !after.advanced && after.next_ms.is_none(),
        "a static image ticked"
    );
    assert_eq!(before.generation, after.generation);
}

#[test]
fn an_animation_that_was_never_started_does_not_play() {
    let (mut term, _render, _snap) = kitty_terminal();
    feed_all(&mut term, &[ROOT, BLUE_40, ROOT_GAP_30]);
    for now in [0, 1000, 5000] {
        let out = term.kitty_animation_tick(now);
        assert!(
            !out.advanced && out.next_ms.is_none(),
            "stopped is the initial state"
        );
    }
}

#[test]
fn an_unplaced_animation_does_not_play() {
    let (mut term, _render, _snap) = kitty_terminal();
    feed_all(&mut term, &[ROOT_UNPLACED, BLUE_40, ROOT_GAP_30, RUN]);
    for now in [0, 1000, 5000] {
        let out = term.kitty_animation_tick(now);
        assert!(
            !out.advanced && out.next_ms.is_none(),
            "an unplaced image woke the timer"
        );
    }
}

#[test]
fn a_spent_loop_budget_stops_on_the_last_frame() {
    let (mut term, render, mut snap) = kitty_terminal();
    feed_all(&mut term, &[ROOT, BLUE_40, ROOT_GAP_30, RUN_ONCE]);
    assert_eq!(term.kitty_animation_tick(1000).next_ms, Some(1030));
    let shown = term.kitty_animation_tick(1030);
    assert!(shown.advanced);
    assert_eq!(shown.next_ms, Some(1070));
    // The wrap would start a second loop: refused, no timer.
    let spent = term.kitty_animation_tick(1070);
    assert!(!spent.advanced);
    assert_eq!(spent.next_ms, None);
    refresh(&mut term, &render, &mut snap);
    assert_eq!(pixel(&snap), BLUE);
    assert_eq!(term.kitty_animation_tick(9999).next_ms, None);
}

#[test]
fn a_loading_animation_parks_until_a_frame_arrives() {
    let (mut term, _render, _snap) = kitty_terminal();
    feed_all(&mut term, &[ROOT, BLUE_40, ROOT_GAP_30, LOADING]);
    assert_eq!(term.kitty_animation_tick(1000).next_ms, Some(1030));
    assert!(term.kitty_animation_tick(1030).advanced);
    let parked = term.kitty_animation_tick(1070);
    assert!(!parked.advanced);
    assert_eq!(parked.next_ms, None, "a parked animation schedules nothing");

    // A new frame (a PTY write) moves the storage generation and resumes it.
    term.feed(GREEN_25.as_bytes());
    let resumed = term.kitty_animation_tick(1100);
    assert!(
        resumed.generation > parked.generation,
        "a frame did not move the generation"
    );
    assert!(resumed.advanced);
    assert_eq!(resumed.next_ms, Some(1125));
}

#[test]
fn a_zero_storage_limit_mid_animation_ends_the_ticks() {
    let (mut term, _render, _snap) = kitty_terminal();
    feed_all(&mut term, &[ROOT, BLUE_40, ROOT_GAP_30, RUN]);
    assert_eq!(term.kitty_animation_tick(1000).next_ms, Some(1030));
    // Library behaviour: limit 0 deletes everything. Reached only through the vt setter in
    // tests; no app path sets the limit (the setting was dropped, so it stays libghostty's default).
    term.set_kitty_image_storage_limit(0).expect("limit 0");
    let out = term.kitty_animation_tick(1030);
    assert!(!out.advanced && out.next_ms.is_none());
}

/// The snapshot exposes the storage generation its refresh saw, with the screen.
#[test]
fn the_snapshot_reports_the_storage_stamp_it_saw() {
    let (mut term, render, mut snap) = kitty_terminal();
    feed_all(&mut term, &[ROOT, BLUE_40, ROOT_GAP_30, RUN]);
    refresh(&mut term, &render, &mut snap);
    let seen = snap.kitty_stamp().expect("kitty is enabled");
    assert_eq!(seen.screen, ScreenKey::Primary);
    term.kitty_animation_tick(1000);
    let advanced = term.kitty_animation_tick(1030);
    refresh(&mut term, &render, &mut snap);
    let after = snap.kitty_stamp().expect("kitty is enabled");
    assert_eq!(after.generation, advanced.generation);
    assert!(after.generation > seen.generation);

    term.feed(b"\x1b[?1049h");
    refresh(&mut term, &render, &mut snap);
    assert_eq!(
        snap.kitty_stamp().expect("stamp").screen,
        ScreenKey::Alternate
    );
    let alt = term.kitty_animation_tick(1100);
    assert_eq!(
        alt.screen,
        ScreenKey::Alternate,
        "the tick read the active screen"
    );
    assert!(
        alt.next_ms.is_none(),
        "the main screen's animation must not tick here"
    );
}

/// An animation placed only in scrollback keeps ticking, but its frames are not
/// on screen: the snapshot generation (what the presenter keys on) must not move.
#[test]
fn offscreen_tick_does_not_repaint() {
    let (mut term, render, mut snap) = kitty_terminal();
    feed_all(&mut term, &[ROOT, BLUE_40, ROOT_GAP_30, RUN]);
    for _ in 0..40 {
        term.feed(b"\r\n");
    }
    refresh(&mut term, &render, &mut snap);
    assert!(
        snap.kitty().entries.is_empty(),
        "the image is still on screen"
    );
    refresh(&mut term, &render, &mut snap);
    let settled = snap.generation();

    assert!(
        term.kitty_animation_tick(1000).next_ms.is_some(),
        "a placed image ticks off screen"
    );
    let advanced = term.kitty_animation_tick(1030);
    assert!(advanced.advanced);
    refresh(&mut term, &render, &mut snap);
    assert_eq!(
        snap.generation(),
        settled,
        "an off-screen frame repainted the pane"
    );
    assert_eq!(
        snap.kitty_stamp().expect("stamp").generation,
        advanced.generation
    );
}

/// A tick during a synchronized-output hold neither panics nor leaks into the
/// held frame: the stamp stays the one read before the hold until it ends.
#[test]
fn a_tick_during_a_synchronized_output_hold_is_harmless() {
    let (mut term, render, mut snap) = kitty_terminal();
    feed_all(&mut term, &[ROOT, BLUE_40, ROOT_GAP_30, RUN]);
    refresh(&mut term, &render, &mut snap);
    let before = snap.kitty_stamp().expect("stamp");
    term.feed(b"\x1b[?2026h");
    term.kitty_animation_tick(1000);
    let advanced = term.kitty_animation_tick(1030);
    assert!(advanced.advanced, "ticks continue during a hold");
    refresh(&mut term, &render, &mut snap);
    assert_eq!(
        snap.kitty_stamp(),
        Some(before),
        "a held refresh read the live storage"
    );
    term.feed(b"\x1b[?2026l");
    refresh(&mut term, &render, &mut snap);
    assert_eq!(
        snap.kitty_stamp().expect("stamp").generation,
        advanced.generation
    );
}

/// Positive control for the test above: a visible frame change does move it.
#[test]
fn a_visible_tick_repaints() {
    let (mut term, render, mut snap) = kitty_terminal();
    feed_all(&mut term, &[ROOT, BLUE_40, ROOT_GAP_30, RUN]);
    refresh(&mut term, &render, &mut snap);
    refresh(&mut term, &render, &mut snap);
    let settled = snap.generation();
    term.kitty_animation_tick(1000);
    assert!(term.kitty_animation_tick(1030).advanced);
    refresh(&mut term, &render, &mut snap);
    assert!(
        snap.generation() > settled,
        "a visible frame change did not repaint"
    );
}
