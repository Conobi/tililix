//! Offscreen animations freeze and catch up on return.
mod anim_support;
mod store_support;
use anim_support::*;
use proptest::prelude::*;
use store_support::Env;
use tililix_engine::graphics::animation::Animation;
use tililix_engine::graphics::animation::PlayState;
use tililix_engine::graphics::placement::ImageId;

#[test]
fn offscreen_tick_does_not_repaint() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    frame(&mut env, 1, 1, 1, [2, 2, 2, 255], "X=1,q=2");
    place(&mut env, 1);
    env.apc("a=a,i=1,s=3,r=1,z=10");
    let g = env.state.tick(1000).generation;
    let t = env.state.tick(5000);
    assert!(!t.advanced && t.generation == g && t.next_ms.is_none());
}

#[test]
fn animation_catches_up_when_scrolled_back_into_view() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    frame(&mut env, 1, 1, 1, [2, 2, 2, 255], "X=1,z=10,q=2");
    frame(&mut env, 1, 1, 1, [3, 3, 3, 255], "X=1,z=10,q=2");
    place(&mut env, 1);
    env.apc("a=a,i=1,s=3,r=1,z=10");
    let id = ImageId::new(1).unwrap();
    env.state.note_visible(&[id], 0);
    env.state.tick(0);
    env.state.note_visible(&[], 10); // scrolled out
    let changed = env.state.note_visible(&[id], 30_000_025); // 1,000,000 cycles of 30 ms and 25 ms: frame 3
    assert!(changed);
    assert_eq!(shown_px(&env, 1, 1, 0, 0), [3, 3, 3, 255]);
    env.check();
}

#[test]
fn note_visible_ignores_unknown_and_static_images() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    place(&mut env, 1);
    let ids: Vec<ImageId> = (1..=10_000).filter_map(ImageId::new).collect();
    assert!(!env.state.note_visible(&ids, 0));
    assert_eq!(env.state.tick(10).next_ms, None);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]
    /// `catch_up(now)` equals walking the clock one millisecond at a time.
    #[test]
    fn catch_up_equals_a_per_millisecond_walk(
        gaps in proptest::collection::vec(0u32..5, 2..7),
        loading in any::<bool>(),
        loops in 0u32..4,
        start in 0u64..20,
        elapsed in 0u64..200,
    ) {
        let state = if loading { PlayState::Loading } else { PlayState::Running };
        let mut walk = Animation::for_tests(&gaps);
        let mut fast = Animation::for_tests(&gaps);
        for a in [&mut walk, &mut fast] { a.set_state(state); a.set_max_loops(loops); a.step(start); }
        for t in 1..=elapsed { walk.step(start + t); }
        fast.catch_up(start + elapsed);
        prop_assert_eq!(walk.current(), fast.current());
    }
}

#[test]
fn a_call_catches_up_only_a_bounded_number_of_frames_and_the_next_call_the_rest() {
    let mut env = Env::new(big().with_images(100).with_placements(100));
    for id in 1..=50_u32 {
        image(&mut env, id, 1, 1, [1, 1, 1, 255]);
        for _ in 1..100 {
            env.apc(&format!(
                "a=f,f=32,s=1,v=1,i={id},X=1,z=40,q=2;{}",
                solid(1, 1, [2, 2, 2, 255])
            ));
        }
        place(&mut env, id);
        env.apc(&format!("a=a,i={id},r=1,z=40,s=3,q=2"));
    }
    let ids: Vec<ImageId> = (1..=50).filter_map(ImageId::new).collect();
    // 100 frames each: 40 images are 4,000 frames, the 41st would pass 4,096.
    let left = env.state.note_visible(&ids, 0);
    assert!(left, "work was left over");
    let stats = env.state.store().anim_stats();
    assert_eq!((stats.catch_ups, stats.catch_ups_deferred), (40, 10));
    env.state.note_visible(&ids, 0);
    let stats = env.state.store().anim_stats();
    assert_eq!((stats.catch_ups, stats.catch_ups_deferred), (50, 10));
    assert!(!env.state.note_visible(&ids, 0), "nothing is left");
    env.check();
}

#[test]
fn one_image_longer_than_the_budget_is_still_caught_up_alone() {
    let mut env = Env::new(big());
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    for _ in 1..1000 {
        env.apc(&format!(
            "a=f,f=32,s=1,v=1,i=1,X=1,z=40,q=2;{}",
            solid(1, 1, [2, 2, 2, 255])
        ));
    }
    place(&mut env, 1);
    env.apc("a=a,i=1,r=1,z=40,s=3,q=2");
    let id = ImageId::new(1).unwrap();
    env.state.note_visible(&[id], 0);
    assert_eq!(env.state.store().anim_stats().catch_ups, 1);
}
