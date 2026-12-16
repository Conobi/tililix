//! The frame clock of an animation, bare and through the store's tick.
mod anim_support;
mod store_support;

use anim_support::*;
use store_support::Env;
use tililix_engine::graphics::animation::{Animation, PlayState};
use tililix_engine::graphics::placement::ImageId;

fn anim(gaps: &[u32]) -> Animation {
    Animation::for_tests(gaps)
}

#[test]
fn the_first_step_only_anchors_the_clock() {
    let mut a = anim(&[30, 40]);
    a.set_state(PlayState::Running);
    let s = a.step(1000);
    assert!(!s.moved);
    assert_eq!(s.next_at, Some(1030));
    assert_eq!(a.current(), 0);
}

#[test]
fn a_step_before_the_gap_is_over_changes_nothing() {
    let mut a = anim(&[30, 40]);
    a.set_state(PlayState::Running);
    a.step(1000);
    let s = a.step(1010);
    assert!(!s.moved);
    assert_eq!(s.next_at, Some(1030));
}

#[test]
fn due_steps_advance_one_frame_and_wrap() {
    let mut a = anim(&[30, 40]);
    a.set_state(PlayState::Running);
    a.step(1000);
    assert_eq!((a.step(1030).moved, a.current()), (true, 1));
    assert_eq!(a.step(1030).next_at, Some(1070));
    assert_eq!((a.step(1070).moved, a.current()), (true, 0));
}

#[test]
fn gapless_frames_are_skipped() {
    let mut a = anim(&[10, 0, 10]);
    a.set_state(PlayState::Running);
    a.step(0);
    a.step(10);
    assert_eq!(a.current(), 2);
}

#[test]
fn a_finite_loop_budget_parks_on_the_last_frame() {
    let mut a = anim(&[10, 10]);
    a.set_state(PlayState::Running);
    a.set_max_loops(1);
    a.step(0);
    a.step(10);
    let s = a.step(20);
    assert!(!s.moved && s.next_at.is_none());
    assert_eq!(a.current(), 1);
}

#[test]
fn loading_parks_at_the_end_and_never_wraps() {
    let mut a = anim(&[10, 10]);
    a.set_state(PlayState::Loading);
    a.step(0);
    a.step(10);
    let s = a.step(20);
    assert!(!s.moved && s.next_at.is_none());
    assert_eq!(a.current(), 1);
}

// Catches: a due time computed with wrapping instead of saturating addition.
#[test]
fn extreme_gaps_never_overflow() {
    let mut a = anim(&[u32::MAX, u32::MAX]);
    a.set_state(PlayState::Running);
    let first = a.step(u64::MAX - 1);
    assert!(!first.moved);
    assert_eq!(first.next_at, Some(u64::MAX));
    let last = a.step(u64::MAX);
    assert!(last.moved);
    assert_eq!(last.next_at, Some(u64::MAX));
}

#[test]
fn a_bare_clock_that_goes_backwards_reanchors() {
    let mut a = anim(&[30, 30]);
    a.set_state(PlayState::Running);
    a.step(1000);
    let s = a.step(500);
    assert_eq!(s.next_at, Some(530));
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];

/// Image 1: a 1x1 red root shown 30 ms, then a blue frame shown 40 ms; placed, never started.
fn two_frames() -> Env {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, RED);
    frame(&mut env, 1, 1, 1, BLUE, "X=1,z=40,q=2");
    place(&mut env, 1);
    env.apc("a=a,i=1,r=1,z=30,q=2");
    env
}

/// `two_frames`, running and looping (the reference's ROOT, BLUE_40, ROOT_GAP_30, RUN).
fn two_frame_env() -> Env {
    let mut env = two_frames();
    env.apc("a=a,i=1,s=3,q=2");
    env
}

#[test]
fn a_running_animation_follows_the_upstream_reference_ticks() {
    let mut env = two_frame_env();
    assert_eq!(shown_px(&env, 1, 1, 0, 0), RED);
    // The first tick only starts the root frame's 30 ms timer.
    let t0 = tick(&mut env, 1, 1000);
    assert!(!t0.advanced);
    assert_eq!(t0.next_ms, Some(1030));
    // An early tick changes nothing and reports the same time.
    let early = tick(&mut env, 1, 1010);
    assert!(!early.advanced);
    assert_eq!(early.next_ms, Some(1030));
    assert_eq!(
        early.generation, t0.generation,
        "an idle tick moved the generation"
    );
    // On time, the blue frame shows with a new generation.
    let t1 = tick(&mut env, 1, 1030);
    assert!(t1.advanced);
    assert_eq!(t1.next_ms, Some(1070));
    assert!(t1.generation > t0.generation);
    assert_eq!(shown_px(&env, 1, 1, 0, 0), BLUE);
    // It loops back to the first frame.
    let t2 = tick(&mut env, 1, 1070);
    assert!(t2.advanced);
    assert_eq!(t2.next_ms, Some(1100));
    assert!(t2.generation > t1.generation);
    assert_eq!(shown_px(&env, 1, 1, 0, 0), RED);
    // After a stop command nothing plays, and the generation stays put.
    env.apc("a=a,i=1,s=1,q=2");
    let stopped = tick(&mut env, 1, 1100);
    assert!(!stopped.advanced);
    assert_eq!(stopped.next_ms, None);
    assert_eq!(tick(&mut env, 1, 1200).generation, stopped.generation);
    env.check();
}

#[test]
fn nothing_plays_without_an_animation() {
    let mut env = Env::new(limits());
    let empty = tick(&mut env, 1, 0);
    assert!(!empty.advanced && empty.next_ms.is_none());
    image(&mut env, 1, 1, 1, RED);
    place(&mut env, 1);
    let before = tick(&mut env, 1, 0);
    let after = tick(&mut env, 1, 1000);
    assert!(
        !after.advanced && after.next_ms.is_none(),
        "a static image ticked"
    );
    assert_eq!(before.generation, after.generation);
}

#[test]
fn an_animation_that_was_never_started_does_not_play() {
    let mut env = two_frames();
    for now in [0, 1000, 5000] {
        let out = tick(&mut env, 1, now);
        assert!(
            !out.advanced && out.next_ms.is_none(),
            "stopped is the initial state"
        );
    }
}

#[test]
fn an_unplaced_animation_does_not_play() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, RED);
    frame(&mut env, 1, 1, 1, BLUE, "X=1,z=40,q=2");
    env.apc("a=a,i=1,r=1,z=30,q=2");
    env.apc("a=a,i=1,s=3,q=2");
    for now in [0, 1000, 5000] {
        let out = tick(&mut env, 1, now);
        assert!(
            !out.advanced && out.next_ms.is_none(),
            "an unplaced image woke the timer"
        );
    }
}

#[test]
fn a_spent_loop_budget_stops_on_the_last_frame() {
    let mut env = two_frame_env();
    env.apc("a=a,i=1,s=3,v=2,q=2"); // v=N plays N-1 loops
    assert_eq!(tick(&mut env, 1, 1000).next_ms, Some(1030));
    let shown = tick(&mut env, 1, 1030);
    assert!(shown.advanced);
    assert_eq!(shown.next_ms, Some(1070));
    // The wrap would start a second loop: refused, no timer.
    let spent = tick(&mut env, 1, 1070);
    assert!(!spent.advanced);
    assert_eq!(spent.next_ms, None);
    assert_eq!(shown_px(&env, 1, 1, 0, 0), BLUE);
    assert_eq!(tick(&mut env, 1, 9999).next_ms, None);
}

#[test]
fn a_loading_animation_parks_until_a_frame_arrives() {
    let mut env = two_frames();
    env.apc("a=a,i=1,s=2,q=2");
    assert_eq!(tick(&mut env, 1, 1000).next_ms, Some(1030));
    assert!(tick(&mut env, 1, 1030).advanced);
    let parked = tick(&mut env, 1, 1070);
    assert!(!parked.advanced);
    assert_eq!(parked.next_ms, None, "a parked animation schedules nothing");
    // A new frame arrives: the clock resumes on it.
    frame(&mut env, 1, 1, 1, GREEN, "X=1,z=25,q=2");
    let resumed = tick(&mut env, 1, 1100);
    assert!(resumed.generation > parked.generation);
    assert!(resumed.advanced);
    assert_eq!(resumed.next_ms, Some(1125));
    assert_eq!(shown_px(&env, 1, 1, 0, 0), GREEN);
    env.check();
}

#[test]
fn a_zero_storage_limit_mid_animation_ends_the_ticks() {
    let mut env = two_frame_env();
    assert_eq!(tick(&mut env, 1, 1000).next_ms, Some(1030));
    env.state.set_limit(0, &mut env.scr); // limit 0 evicts every image
    let out = tick(&mut env, 1, 1030);
    assert!(!out.advanced && out.next_ms.is_none());
    assert_eq!(env.state.store().len(), 0);
    env.check();
}

#[test]
fn a_clock_that_goes_backwards_reanchors() {
    let mut env = two_frame_env();
    assert_eq!(tick(&mut env, 1, 1000).next_ms, Some(1030));
    let back = tick(&mut env, 1, 500);
    assert!(!back.advanced);
    assert_eq!(back.next_ms, Some(530));
}

#[test]
fn the_largest_clock_value_does_not_overflow() {
    let mut env = two_frame_env();
    assert_eq!(tick(&mut env, 1, u64::MAX - 1).next_ms, Some(u64::MAX));
    let last = tick(&mut env, 1, u64::MAX);
    assert!(last.advanced);
    assert_eq!(
        last.next_ms, None,
        "the next change would be after the end of time"
    );
    env.check();
}

#[test]
fn tick_with_no_animated_image_is_free() {
    let mut env = Env::new(
        limits()
            .with_images(100)
            .with_placements(100)
            .with_screen_bytes(16_384),
    );
    for id in 1..=100 {
        image(&mut env, id, 1, 1, RED);
        place(&mut env, id);
    }
    let ids: Vec<ImageId> = (1..=100).filter_map(ImageId::new).collect();
    env.state.note_visible(&ids, 0);
    let out = env.state.tick(10);
    assert!(!out.advanced && out.next_ms.is_none());
    assert_eq!(env.state.store().anim_stats().tick_steps, 0);
}

#[test]
fn tick_work_does_not_grow_with_frames() {
    let mut a = two_frame_env();
    let before = a.state.store().anim_stats().tick_steps;
    tick(&mut a, 1, 1000);
    let two = a.state.store().anim_stats().tick_steps - before;
    let mut b = Env::new(big());
    image(&mut b, 1, 1, 1, [1, 1, 1, 255]);
    for _ in 0..200 {
        frame(&mut b, 1, 1, 1, [2, 2, 2, 255], "X=1,z=5,q=2");
    }
    place(&mut b, 1);
    b.apc("a=a,i=1,s=3,q=2");
    let before = b.state.store().anim_stats().tick_steps;
    tick(&mut b, 1, 1000);
    assert_eq!(b.state.store().anim_stats().tick_steps - before, two);
}
