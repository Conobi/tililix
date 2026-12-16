//! `P`/`Q`: parents, chains of at most 8 links, cycles, heights, subtree removal.

mod store_support;

use store_support::Env;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::store::port::ScreenPort;

fn env() -> Env {
    let mut env = Env::new(GraphicsLimits::default());
    for n in 1..=3 {
        env.px(n, 1, 1);
    }
    env
}

/// Image 1 placement 1 is the root; each next link hangs under the one before.
fn chain(env: &mut Env, links: u32) {
    env.px(1, 1, 1);
    env.p("i=1,p=1");
    for n in 2..=links {
        env.px(n, 1, 1);
        let reply = env.p(&format!("i={n},p=1,P={},Q=1", n - 1));
        assert!(reply.contains("OK"), "link {n}: {reply}");
    }
}

#[test]
fn a_child_names_its_parent_and_costs_no_anchor() {
    let mut env = env();
    env.p("i=1,p=1");
    assert!(env.p("i=2,p=1,P=1,Q=1,H=2,V=-1").contains("OK"));
    assert_eq!(env.scr.tracked(), 1, "only the root is anchored");
    env.check();
}

#[test]
fn a_missing_parent_image_or_placement_is_enoparent() {
    let mut env = env();
    assert!(env.p("i=2,p=1,P=9,Q=1").contains("ENOPARENT"));
    assert!(
        env.p("i=2,p=1,P=1,Q=1").contains("ENOPARENT"),
        "image 1 has no placement 1 yet"
    );
    assert!(env.placements().is_empty());
}

#[test]
fn parent_fallback_picks_the_lowest_placement_id() {
    let mut env = env();
    env.p("i=1,p=5");
    env.scr.set_cursor(1, 0);
    env.p("i=1,p=2");
    assert!(
        env.p("i=2,p=1,P=1").contains("OK"),
        "Q omitted: the lowest id of image 1"
    );
    use tililix_engine::graphics::placement::{Anchored, ImageId, PlacementKey, PlacementSlot};
    let k = PlacementKey {
        image: ImageId::new(2).expect("non zero"),
        slot: PlacementSlot::External(1),
    };
    match env.state.store().placement(k).expect("placed").anchored {
        Anchored::Relative { parent, .. } => assert_eq!(parent.slot, PlacementSlot::External(2)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_placement_cannot_be_its_own_parent() {
    let mut env = env();
    env.p("i=1,p=1");
    assert!(env
        .p("i=1,p=1,P=1,Q=1")
        .contains("placement cannot be its own parent"));
    assert_eq!(
        env.placements(),
        vec![(1, 1)],
        "the old placement is untouched"
    );
    env.check();
}

#[test]
fn a_cycle_is_refused_and_leaves_the_graph_alone() {
    let mut env = env();
    env.p("i=1,p=1");
    env.p("i=2,p=1,P=1,Q=1");
    env.p("i=3,p=1,P=2,Q=1");
    assert!(env.p("i=1,p=1,P=3,Q=1").contains("ECYCLE"));
    assert_eq!(env.placements(), vec![(1, 1), (2, 1), (3, 1)]);
    env.check();
}

#[test]
fn the_eighth_link_fits_and_the_ninth_is_etoodeep() {
    let mut env = Env::new(GraphicsLimits::default());
    chain(&mut env, 9);
    assert_eq!(env.state.store().placement_count(), 9, "root + 8 links");
    env.px(10, 1, 1);
    assert!(env.p("i=10,p=1,P=9,Q=1").contains("ETOODEEP"));
    assert_eq!(env.state.store().placement_count(), 9);
    env.check();
}

#[test]
fn moving_a_deep_subtree_under_a_new_parent_is_judged_by_its_height() {
    let mut env = Env::new(GraphicsLimits::default());
    chain(&mut env, 5); // 1 <- 2 <- 3 <- 4 <- 5
    env.px(20, 1, 1);
    env.p("i=20,p=1");
    for n in 21..=26 {
        env.px(n, 1, 1);
        env.p(&format!("i={n},p=1,P={},Q=1", n - 1));
    } // 20 <- ... <- 26, 6 links
      // Hang chain 1.. under 26: 6 + 1 + 4 = 11 links deep, too deep.
    assert!(env.p("i=1,p=1,P=26,Q=1").contains("ETOODEEP"));
    env.check();
}

#[test]
fn replacing_a_parent_keeps_its_children() {
    let mut env = env();
    env.p("i=1,p=1");
    env.p("i=2,p=1,P=1,Q=1");
    env.scr.set_cursor(4, 4);
    assert!(env.p("i=1,p=1,z=7").contains("OK"));
    assert_eq!(env.placements(), vec![(1, 1), (2, 1)]);
    env.check();
}

#[test]
fn a_dropped_parent_is_enoparent_not_a_stale_link() {
    let mut env = Env::new(GraphicsLimits::default());
    env.scr =
        tililix_engine::graphics::store::rig::FakeScreen::new(24, 80, (10, 20)).without_history();
    env.px(1, 1, 1);
    env.px(2, 1, 1);
    env.p("i=1,p=1");
    env.scr.scroll_up(1);
    assert!(
        env.p("i=2,p=1,P=1,Q=1").contains("ENOPARENT"),
        "pruned parent"
    );
}

#[test]
fn removing_the_root_removes_the_whole_subtree() {
    let mut env = Env::new(GraphicsLimits::default());
    chain(&mut env, 4);
    env.d("d=i,i=1,p=1");
    assert!(env.placements().is_empty());
    assert_eq!(env.scr.tracked(), 0);
    env.check();
}

#[test]
fn relative_creation_is_metered_per_node() {
    let limits = GraphicsLimits::default()
        .with_work_burst(100)
        .with_work_cap(100)
        .with_work_per_byte(1);
    let mut env = Env::new(limits);
    env.px(1, 1, 1);
    assert!(
        env.p("i=1,p=1").contains("EBUSY"),
        "128 units never fit in a cap of 100"
    );
}
