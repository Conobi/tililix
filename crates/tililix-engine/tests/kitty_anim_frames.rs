//! `a=f`: new frames, edits, refusals.
mod anim_support;
mod store_support;
use anim_support::*;
use store_support::Env;
use tililix_engine::graphics::animation::AnimStats;
use tililix_engine::graphics::placement::ImageId;

#[test]
fn a_new_frame_is_frame_two_and_replies_with_it() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 2, [255, 0, 0, 255]);
    let reply = frame(&mut env, 1, 2, 2, [0, 0, 255, 255], "q=0");
    assert!(
        reply.contains("i=1") && reply.contains("r=2") && reply.ends_with("OK\x1b\\"),
        "{reply}"
    );
    env.check();
}

#[test]
fn a_new_frame_does_not_change_what_is_shown() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 2, [255, 0, 0, 255]);
    frame(&mut env, 1, 2, 2, [0, 0, 255, 255], "q=2");
    assert_eq!(shown_px(&env, 1, 2, 0, 0), [255, 0, 0, 255]);
    env.check();
}

#[test]
fn a_frame_for_a_missing_image_is_enoent() {
    let mut env = Env::new(limits());
    let reply = frame(&mut env, 7, 2, 2, [0, 0, 255, 255], "q=0");
    assert!(reply.contains("ENOENT"), "{reply}");
}

#[test]
fn neither_id_nor_number_is_einval() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    env.apc(&format!(
        "a=f,f=32,s=1,v=1,q=0;{}",
        solid(1, 1, [1, 1, 1, 255])
    ));
    // The refusal names no id or number, so there is nobody to reply to.
    assert!(env.last.is_empty(), "{}", env.last);
    assert_eq!(
        env.state
            .store()
            .image(ImageId::new(1).unwrap())
            .unwrap()
            .frame_count(),
        1
    );
    env.check();
}

#[test]
fn one_by_one_pixel_frame_flood_stops_at_the_frame_cap() {
    let mut env = Env::new(limits()); // frames() == 4
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    for _ in 0..3 {
        assert!(frame(&mut env, 1, 1, 1, [2, 2, 2, 255], "q=0").contains("OK"));
    }
    let r = frame(&mut env, 1, 1, 1, [3, 3, 3, 255], "q=0");
    assert!(r.contains("ENOSPC"), "{r}");
    env.check();
}

#[test]
fn a_base_frame_that_does_not_exist_is_refused() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    let r = frame(&mut env, 1, 1, 1, [2, 2, 2, 255], "c=9,q=0");
    assert!(r.contains("EINVAL"), "{r}");
}

#[test]
fn frame_offset_wrap_is_refused() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 2, [1, 1, 1, 255]);
    let r = frame(&mut env, 1, 2, 2, [2, 2, 2, 255], "x=4294967295,q=0");
    assert!(r.contains("EINVAL"), "{r}");
    env.check();
}

#[test]
fn a_frame_larger_than_the_image_is_refused() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 2, [1, 1, 1, 255]);
    let r = frame(&mut env, 1, 3, 1, [2, 2, 2, 255], "q=0");
    assert!(r.contains("EINVAL"), "{r}");
}

fn stats(env: &Env) -> AnimStats {
    env.state.store().anim_stats()
}

#[test]
fn editing_the_shown_frame_copies_it_once_and_changes_the_generation() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 1, [1, 1, 1, 255]);
    let before = env
        .state
        .store()
        .image(ImageId::new(1).unwrap())
        .unwrap()
        .data()
        .generation;
    frame(&mut env, 1, 1, 1, [9, 9, 9, 255], "r=1,q=2");
    assert_eq!(stats(&env).frame_copies, 1);
    let after = env
        .state
        .store()
        .image(ImageId::new(1).unwrap())
        .unwrap()
        .data()
        .generation;
    assert_ne!(before, after);
    assert_eq!(shown_px(&env, 1, 2, 0, 0), [9, 9, 9, 255]);
    env.check();
}

#[test]
fn a_renderer_snapshot_of_the_shown_frame_is_not_changed_by_an_edit() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    let held = env
        .state
        .store()
        .image(ImageId::new(1).unwrap())
        .unwrap()
        .data()
        .clone();
    frame(&mut env, 1, 1, 1, [9, 9, 9, 255], "r=1,q=2");
    assert_eq!(&held.rgba.bytes[..4], &[1, 1, 1, 255]);
}

#[test]
fn a_whole_image_overwrite_adopts_the_payload_without_a_copy() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 1, [1, 1, 1, 255]);
    frame(&mut env, 1, 2, 1, [5, 5, 5, 255], "X=1,q=2");
    assert_eq!(stats(&env).frame_moves, 1);
    assert_eq!(stats(&env).frame_copies, 0);
    env.check();
}

#[test]
fn a_gap_is_set_on_create_and_on_edit_only_when_nonzero() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    frame(&mut env, 1, 1, 1, [2, 2, 2, 255], "z=70,q=2");
    assert_eq!(
        env.state
            .store()
            .image(ImageId::new(1).unwrap())
            .unwrap()
            .frame_gaps(),
        vec![0, 70]
    );
    frame(&mut env, 1, 1, 1, [3, 3, 3, 255], "r=2,z=0,q=2");
    assert_eq!(
        env.state
            .store()
            .image(ImageId::new(1).unwrap())
            .unwrap()
            .frame_gaps(),
        vec![0, 70]
    );
    frame(&mut env, 1, 1, 1, [3, 3, 3, 255], "r=2,z=-1,q=2");
    assert_eq!(
        env.state
            .store()
            .image(ImageId::new(1).unwrap())
            .unwrap()
            .frame_gaps(),
        vec![0, 0]
    );
}

#[test]
fn frame_flood_stops_at_the_byte_budget() {
    // 4 KiB screen budget, one 16x16 image of 1 KiB. Each 8x8 payload (256 bytes) is staged,
    // then copied into a 1 KiB frame: uploads 1 and 2 fit (2 KiB, then 3 KiB used); from upload 3
    // on the free room is 1 KiB, so the staging fits but the 1 KiB charge does not and nothing
    // else may be evicted: ENOSPC long before the frame cap of 1000. The staging never sees
    // pressure (the unpinned loader staging is not involved), and the edited image is never the victim.
    let mut env = Env::new(limits().with_frames(1000));
    image(&mut env, 1, 16, 16, [1, 1, 1, 255]);
    let mut refused = false;
    for _ in 0..16 {
        refused |= frame(&mut env, 1, 8, 8, [2, 2, 2, 255], "q=0").contains("ENOSPC");
    }
    assert!(refused);
    assert!(env.state.store().image(ImageId::new(1).unwrap()).is_some());
    env.check();
}

// Catches: a frame charge that may evict the image being edited.
#[test]
fn a_frame_charge_never_evicts_the_edited_image() {
    let mut env = Env::new(limits());
    image(&mut env, 2, 16, 16, [1, 1, 1, 255]); // other image, oldest
    image(&mut env, 1, 16, 16, [1, 1, 1, 255]);
    // 2 KiB used. Upload 1 fits (3 KiB). Upload 2 needs a 256-byte staging area (fits) and a
    // 1 KiB charge with 768 bytes free: it evicts image 2, the only victim, so the unpinned staging does not
    // apply. Uploads 3 and 4 are refused (ENOSPC): image 1 is pinned and alone.
    for _ in 0..4 {
        frame(&mut env, 1, 8, 8, [2, 2, 2, 255], "q=2");
    }
    assert!(
        env.state.store().image(ImageId::new(2).unwrap()).is_none(),
        "the other image paid"
    );
    assert!(
        env.state.store().image(ImageId::new(1).unwrap()).is_some(),
        "the edited image survives"
    );
    env.check();
}

#[test]
fn an_upload_staged_under_full_pressure_evicts_others_never_its_target() {
    // Three 1 KiB images leave 1 KiB of the 4 KiB screen budget; the base64 text of a 16x16
    // frame is larger than that. Staging it evicts the oldest image that is not its target
    // (as libghostty's frame reservation does), so the frame lands on image 1.
    let mut env = Env::new(limits());
    for id in 1..=3 {
        image(&mut env, id, 16, 16, [id as u8, 1, 1, 255]);
    }
    assert_eq!(env.cfg.pool.used(), 3_072);
    let reply = frame(&mut env, 1, 16, 16, [3, 3, 3, 255], "q=0");
    assert!(reply.contains("OK"), "{reply}");
    let store = env.state.store();
    let target = store
        .image(ImageId::new(1).unwrap())
        .expect("the target stays");
    assert_eq!(target.frame_count(), 2);
    assert!(
        store.image(ImageId::new(2).unwrap()).is_none(),
        "the oldest other goes"
    );
    env.check();
}

#[test]
fn a_new_frame_copies_its_base_frame_under_the_payload() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 1, [10, 10, 10, 255]);
    // 1x1 payload at x=1 over a copy of frame 1.
    frame(&mut env, 1, 1, 1, [200, 0, 0, 255], "c=1,x=1,X=1,q=2");
    env.apc("a=a,i=1,c=2,q=2");
    assert_eq!(shown_px(&env, 1, 2, 0, 0), [10, 10, 10, 255]);
    assert_eq!(shown_px(&env, 1, 2, 1, 0), [200, 0, 0, 255]);
    env.check();
}

#[test]
fn a_new_frame_without_a_base_starts_from_the_background_colour() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 1, [10, 10, 10, 255]);
    frame(&mut env, 1, 1, 1, [200, 0, 0, 255], "Y=16711935,q=2"); // 0x00FF00FF
    env.apc("a=a,i=1,c=2,q=2");
    assert_eq!(shown_px(&env, 1, 2, 1, 0), [0, 255, 0, 255]);
}

#[test]
fn editing_a_hidden_frame_writes_in_place_and_copies_nothing() {
    let mut env = Env::new(limits());
    image(&mut env, 1, 2, 1, [1, 1, 1, 255]);
    frame(&mut env, 1, 2, 1, [2, 2, 2, 255], "q=2"); // frame 2
    frame(&mut env, 1, 1, 1, [9, 9, 9, 255], "r=2,q=2"); // edit frame 2, hidden
    assert_eq!(stats(&env).frame_copies, 0);
    env.apc("a=a,i=1,c=2,q=2");
    assert_eq!(shown_px(&env, 1, 2, 0, 0), [9, 9, 9, 255]);
    assert_eq!(shown_px(&env, 1, 2, 1, 0), [2, 2, 2, 255]);
    env.check();
}
