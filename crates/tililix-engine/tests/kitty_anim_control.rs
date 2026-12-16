//! `a=a` control and `a=c` compose.
mod anim_support;
mod store_support;
use anim_support::*;
use store_support::Env;
use tililix_engine::graphics::placement::ImageId;

fn two_frames(env: &mut Env) {
    image(env, 1, 2, 1, [255, 0, 0, 255]);
    frame(env, 1, 2, 1, [0, 0, 255, 255], "X=1,q=2");
}

#[test]
fn a_successful_control_never_replies() {
    let mut env = Env::new(limits());
    two_frames(&mut env);
    env.apc("a=a,i=1,s=3,c=2,v=2,r=1,z=10");
    assert!(env.last.is_empty(), "{}", env.last);
}

#[test]
fn a_control_for_a_missing_image_is_enoent() {
    let mut env = Env::new(limits());
    env.apc("a=a,i=9,s=3");
    assert!(env.last.contains("ENOENT"));
}

#[test]
fn choosing_a_frame_changes_what_is_shown_and_the_generation() {
    let mut env = Env::new(limits());
    two_frames(&mut env);
    let g = env.state.store().mutations();
    env.apc("a=a,i=1,c=2");
    assert_eq!(shown_px(&env, 1, 2, 0, 0), [0, 0, 255, 255]);
    assert!(env.state.store().mutations() > g);
    env.check();
}

#[test]
fn choosing_a_missing_frame_or_the_same_frame_changes_nothing() {
    let mut env = Env::new(limits());
    two_frames(&mut env);
    let g = env.state.store().mutations();
    env.apc("a=a,i=1,c=9");
    env.apc("a=a,i=1,c=1");
    assert_eq!(env.state.store().mutations(), g);
}

#[test]
fn a_control_sent_before_the_first_frame_still_applies() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, [255, 0, 0, 255]);
    env.apc("a=a,i=1,r=1,z=30,s=3,q=2");
    frame(&mut env, 1, 1, 1, [0, 0, 255, 255], "X=1,z=40,q=2");
    let gaps = env
        .state
        .store()
        .image(ImageId::new(1).unwrap())
        .unwrap()
        .frame_gaps();
    assert_eq!(
        gaps,
        vec![30, 40],
        "the root gap set before the first frame is kept"
    );
    env.check();
}

#[test]
fn an_invalid_state_is_ignored() {
    let mut env = Env::new(limits());
    two_frames(&mut env);
    env.apc("a=a,i=1,s=9");
    assert!(env.last.is_empty());
}

// a=c
#[test]
fn compose_blends_the_source_frame_at_the_destination_corner() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 1, [10, 10, 10, 255]);
    frame(&mut env, 1, 2, 1, [200, 0, 0, 255], "X=1,q=2");
    // copy 1x1 from frame 2 corner (X=0,Y=0) onto frame 1 corner (x=1,y=0)
    env.apc("a=c,i=1,r=2,c=1,x=1,y=0,w=1,h=1,X=0,Y=0,C=1,q=0");
    assert!(env.last.contains("OK"), "{}", env.last);
    assert_eq!(shown_px(&env, 1, 2, 1, 0), [200, 0, 0, 255]);
    assert_eq!(shown_px(&env, 1, 2, 0, 0), [10, 10, 10, 255]);
    env.check();
}

#[test]
fn compose_checks_frames_before_rectangles() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 1, [1, 1, 1, 255]);
    env.apc("a=c,i=1,r=5,c=1,x=99,q=0");
    assert!(env.last.contains("ENOENT"));
    env.apc("a=c,i=1,r=1,c=1,x=99,q=0");
    assert!(env.last.contains("EINVAL"));
}

#[test]
fn compose_inside_one_frame_refuses_overlap_and_allows_apart() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 4, 1, [1, 1, 1, 255]);
    env.apc("a=c,i=1,r=1,c=1,x=1,w=2,X=0,C=1,q=0");
    assert!(env.last.contains("EINVAL"), "{}", env.last);
    env.apc("a=c,i=1,r=1,c=1,x=2,w=2,X=0,C=1,q=0");
    assert!(env.last.contains("OK"));
    env.check();
}

#[test]
fn compose_offset_wrap_is_refused() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 2, [1, 1, 1, 255]);
    env.apc("a=c,i=1,r=1,c=1,x=4294967295,w=2,h=2,q=0");
    assert!(env.last.contains("EINVAL"));
    env.check();
}

#[test]
fn compose_over_the_pixel_cap_is_refused() {
    let mut env = Env::new(limits()); // compose_pixels() == 256
                                      // 17x17 is the smallest square over the cap that one upload (2 KiB loading limit) carries.
    image(&mut env, 1, 17, 17, [1, 1, 1, 255]);
    frame(&mut env, 1, 17, 17, [2, 2, 2, 255], "X=1,q=2"); // adopted whole: no cap
    env.apc("a=c,i=1,r=1,c=2,q=0");
    assert!(env.last.contains("EINVAL"), "{}", env.last);
}

// Catches: a compose that skips the work-meter check.
#[test]
fn compose_work_cap_answers_busy_and_changes_nothing() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 16, 16, [1, 1, 1, 255]);
    frame(&mut env, 1, 16, 16, [2, 2, 2, 255], "q=2");
    let mut busy = false;
    for _ in 0..200 {
        env.apc("a=c,i=1,r=1,c=2,q=0");
        busy |= env.last.contains("EBUSY");
    }
    assert!(busy);
    env.check();
}

#[test]
fn deleting_a_frame_keeps_the_others_in_order_and_frees_its_bytes() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 1, [1, 1, 1, 255]);
    frame(&mut env, 1, 2, 1, [2, 2, 2, 255], "X=1,q=2");
    frame(&mut env, 1, 2, 1, [3, 3, 3, 255], "X=1,q=2");
    let used = env.cfg.pool.used();
    env.apc("a=d,d=f,i=1,r=2");
    assert!(env.cfg.pool.used() < used);
    env.apc("a=a,i=1,c=2,q=2");
    assert_eq!(shown_px(&env, 1, 2, 0, 0), [3, 3, 3, 255]);
    env.check();
}

#[test]
fn deleting_frame_one_promotes_frame_two_to_the_image() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 1, [1, 1, 1, 255]);
    frame(&mut env, 1, 2, 1, [2, 2, 2, 255], "X=1,q=2");
    env.apc("a=d,d=f,i=1,r=1");
    assert_eq!(shown_px(&env, 1, 2, 0, 0), [2, 2, 2, 255]);
    env.check();
}

#[test]
fn delete_frame_index_is_clamped() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 1, [1, 1, 1, 255]);
    frame(&mut env, 1, 2, 1, [2, 2, 2, 255], "X=1,q=2");
    env.apc("a=d,d=f,i=1,r=4294967295");
    env.check();
    assert_eq!(
        env.state
            .store()
            .image(ImageId::new(1).unwrap())
            .unwrap()
            .frame_gaps()
            .len(),
        1
    );
}

#[test]
fn removing_a_frame_before_the_shown_one_keeps_showing_the_same_pixels() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    frame(&mut env, 1, 1, 1, [2, 2, 2, 255], "X=1,q=2");
    frame(&mut env, 1, 1, 1, [3, 3, 3, 255], "X=1,q=2");
    env.apc("a=a,i=1,c=3,q=2");
    env.apc("a=d,d=f,i=1,r=1");
    assert_eq!(shown_px(&env, 1, 1, 0, 0), [3, 3, 3, 255]);
    env.check();
}

#[test]
fn d_upper_f_on_an_unanimated_image_removes_the_image() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    env.apc("a=d,d=F,i=1");
    assert!(env.state.store().image(ImageId::new(1).unwrap()).is_none());
    env.check();
}

#[test]
fn d_lower_f_on_an_unanimated_image_does_nothing() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    env.apc("a=d,d=f,i=1");
    assert!(env.state.store().image(ImageId::new(1).unwrap()).is_some());
}
