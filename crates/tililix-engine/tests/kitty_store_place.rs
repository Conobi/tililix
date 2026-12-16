//! `a=p`: replies, keys, replacement, offsets, virtual placements, anchors and the cap.

mod store_support;

use store_support::Env;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::placement::{Anchored, ImageId, PlacementKey, PlacementSlot};
use tililix_engine::graphics::store::port::{AnchorError, ScreenPort};

fn env() -> Env {
    let mut env = Env::new(GraphicsLimits::default());
    env.px(1, 1, 1);
    env
}

fn key(image: u32, id: u32) -> PlacementKey {
    PlacementKey {
        image: ImageId::new(image).expect("non zero"),
        slot: PlacementSlot::External(id),
    }
}

#[test]
fn a_placement_is_ok_and_names_its_ids() {
    let mut env = env();
    let reply = env.p("i=1,p=2");
    assert!(
        reply.contains("i=1") && reply.contains("p=2") && reply.contains("OK"),
        "{reply}"
    );
    assert_eq!(env.placements(), vec![(1, 2)]);
    assert_eq!(env.scr.tracked(), 1, "one anchor, at the cursor");
    env.check();
}

#[test]
fn a_missing_image_is_enoent_and_no_ids_mean_no_reply() {
    let mut env = env();
    assert!(env.p("i=9,p=1").contains("ENOENT: image not found"));
    assert_eq!(env.p("p=1"), "", "nothing named, nothing said");
    assert!(env.placements().is_empty());
}

#[test]
fn an_id_and_a_number_together_are_einval() {
    let mut env = env();
    assert!(env.p("i=1,I=2,p=1").contains("mutually exclusive"));
}

#[test]
fn a_number_finds_the_newest_image_and_the_reply_names_its_id() {
    let mut env = env();
    env.apc("a=t,f=32,s=1,v=1,I=7,q=2;AAAAAA==");
    let reply = env.p("I=7,p=1");
    assert!(
        reply.contains("I=7") && reply.contains("i=2147483647") && reply.contains("OK"),
        "{reply}"
    );
}

#[test]
fn the_same_key_twice_replaces_and_renews_the_stamp() {
    let mut env = env();
    env.p("i=1,p=1");
    let first = env
        .state
        .store()
        .placement(key(1, 1))
        .expect("placed")
        .created;
    env.scr.set_cursor(3, 3);
    env.p("i=1,p=1,z=5");
    assert_eq!(env.placements(), vec![(1, 1)]);
    let p = env.state.store().placement(key(1, 1)).expect("placed");
    assert!(p.created > first);
    assert_eq!(p.geometry.z, 5);
    assert_eq!(env.scr.tracked(), 1, "the old anchor was released");
    env.check();
}

#[test]
fn p_zero_makes_two_internal_placements() {
    let mut env = env();
    env.p("i=1");
    env.p("i=1");
    assert_eq!(env.state.store().placement_count(), 2);
    assert_eq!(env.scr.tracked(), 2);
    env.check();
}

#[test]
fn virtual_with_a_parent_is_rejected_before_the_image_lookup() {
    let mut env = env();
    let reply = env.p("i=77,p=1,U=1,P=1,Q=1");
    assert!(
        reply.contains("virtual placement cannot refer to a parent"),
        "{reply}"
    );
}

#[test]
fn a_virtual_placement_has_no_anchor_and_counts_toward_the_cap() {
    let mut env = Env::new(GraphicsLimits::default().with_placements(2));
    env.px(1, 1, 1);
    assert!(env.p("i=1,p=1,U=1").contains("OK"));
    assert_eq!(env.scr.tracked(), 0);
    assert!(matches!(
        env.state
            .store()
            .placement(key(1, 1))
            .expect("placed")
            .anchored,
        Anchored::Virtual
    ));
    env.p("i=1,p=2,U=1");
    assert!(
        env.p("i=1,p=3,U=1")
            .contains("ENOSPC: placement limit reached"),
        "no fixed victim"
    );
    env.check();
}

#[test]
fn offsets_clamp_inside_the_first_cell() {
    let mut env = env();
    env.p("i=1,p=1,X=99,Y=99");
    let g = env
        .state
        .store()
        .placement(key(1, 1))
        .expect("placed")
        .geometry;
    assert_eq!((g.x_offset, g.y_offset), (9, 19));
}

#[test]
fn a_position_already_pruned_is_ok_and_makes_no_placement() {
    let mut env = env();
    env.scr.fail_next_track(AnchorError::AlreadyPruned);
    assert!(env.p("i=1,p=1").contains("OK"));
    assert!(env.placements().is_empty());
    assert_eq!(env.scr.tracked(), 0);
}

#[test]
fn a_full_anchor_table_is_enospc_and_tracks_nothing_more() {
    let mut env = env();
    env.scr =
        tililix_engine::graphics::store::rig::FakeScreen::new(24, 80, (10, 20)).with_max_anchors(1);
    assert!(env.p("i=1,p=1").contains("OK"));
    assert!(env.p("i=1,p=2").contains("ENOSPC: placement limit reached"));
    assert_eq!((env.placements(), env.scr.tracked()), (vec![(1, 1)], 1));
    env.check();
}

#[test]
fn replacing_when_the_anchor_table_is_full_frees_the_old_anchor_first() {
    let mut env = env();
    env.scr =
        tililix_engine::graphics::store::rig::FakeScreen::new(24, 80, (10, 20)).with_max_anchors(1);
    env.p("i=1,p=1");
    assert!(env.p("i=1,p=1,z=3").contains("OK"));
    assert_eq!(
        env.state
            .store()
            .placement(key(1, 1))
            .expect("placed")
            .geometry
            .z,
        3
    );
    assert_eq!(env.scr.tracked(), 1);
}

#[test]
fn the_placement_cap_evicts_the_oldest_off_screen_placement() {
    let mut env = Env::new(GraphicsLimits::default().with_placements(3));
    env.px(1, 1, 1);
    for (row, p) in [(0, 1), (1, 2), (2, 3)] {
        env.scr.set_cursor(row, 0);
        env.p(&format!("i=1,p={p}"));
    }
    env.scr.scroll_up(1);
    env.scr.set_cursor(23, 0);
    assert!(env.p("i=1,p=4").contains("OK"));
    assert_eq!(
        env.placements(),
        vec![(1, 2), (1, 3), (1, 4)],
        "placement 1 left the screen"
    );
    assert_eq!(env.scr.tracked(), 3, "its anchor was released");
    env.check();
}

#[test]
fn the_placement_cap_never_evicts_the_chain_the_new_placement_hangs_from() {
    let mut env = Env::new(GraphicsLimits::default().with_placements(3));
    env.px(1, 1, 1);
    env.px(2, 1, 1);
    for (row, p) in [(0, 1), (1, 2), (2, 3)] {
        env.scr.set_cursor(row, 0);
        env.p(&format!("i=1,p={p}"));
    }
    env.scr.scroll_up(3);
    env.scr.set_cursor(23, 0);
    // Placement (1, 1) is the oldest off-screen victim and the parent of the new one.
    let reply = env.p("i=2,p=1,P=1,Q=1");
    env.check();
    assert!(reply.contains("OK"), "{reply}");
    assert_eq!(
        env.placements(),
        vec![(1, 1), (1, 3), (2, 1)],
        "the next oldest off-screen placement paid, not the parent"
    );
}

#[test]
fn the_placement_cap_refuses_when_every_placement_is_on_screen() {
    let mut env = Env::new(GraphicsLimits::default().with_placements(2));
    env.px(1, 1, 1);
    for (row, p) in [(0, 1), (1, 2)] {
        env.scr.set_cursor(row, 0);
        env.p(&format!("i=1,p={p}"));
    }
    env.scr.set_cursor(2, 0);
    assert!(env.p("i=1,p=3").contains("ENOSPC: placement limit reached"));
    assert_eq!(env.placements(), vec![(1, 1), (1, 2)]);
    env.check();
}

#[test]
fn a_replacement_at_the_cap_needs_no_victim() {
    let mut env = Env::new(GraphicsLimits::default().with_placements(2));
    env.px(1, 1, 1);
    env.p("i=1,p=1");
    env.p("i=1,p=2");
    assert!(env.p("i=1,p=2,z=9").contains("OK"));
    assert_eq!(env.placements(), vec![(1, 1), (1, 2)]);
}

#[test]
fn creation_costs_128_units_and_a_short_meter_is_ebusy() {
    let limits = GraphicsLimits::default()
        .with_work_burst(100)
        .with_work_cap(100)
        .with_work_per_byte(1);
    let mut env = Env::new(limits);
    env.px(1, 1, 1);
    let reply = env.p("i=1,p=1");
    assert!(reply.contains("EBUSY:graphics work limit"), "{reply}");
    assert!(env.placements().is_empty());
    assert_eq!(env.scr.tracked(), 0, "a refusal leaves no anchor behind");
}

#[test]
fn a_replacement_that_loses_its_anchor_twice_takes_its_children_with_it() {
    let mut env = env();
    env.px(2, 1, 1);
    assert!(env.p("i=1,p=1").contains("OK"));
    assert!(env.p("i=2,p=1,P=1,Q=1").contains("OK"));
    env.scr.fail_next_track(AnchorError::Full);
    env.scr.fail_next_track(AnchorError::Full);
    let reply = env.p("i=1,p=1");
    assert!(reply.contains("ENOSPC"), "{reply}");
    assert!(
        env.placements().is_empty(),
        "the child went with its parent"
    );
    env.check();
}

#[test]
fn a_placement_flood_at_the_cap_is_throttled_by_the_meter() {
    let limits = GraphicsLimits::default()
        .with_placements(50)
        .with_work_burst(60_000)
        .with_work_cap(60_000);
    let mut env = Env::new(limits);
    env.px(1, 1, 1);
    for p in 1..=50 {
        env.p(&format!("i=1,p={p}"));
    }
    assert_eq!(env.state.store().placement_count(), 50);
    // Every placement left the screen: each new key takes the oldest as its victim, and
    // looking for it is paid for by the placements the store tracks, not by the ones it finds.
    env.scr.scroll_up(30);
    env.scr.set_cursor(23, 0);
    let busy = (100..300)
        .filter(|p| env.p(&format!("i=1,p={p}")).contains("EBUSY"))
        .count();
    assert!(busy >= 100, "only {busy} of 200 refused");
}
