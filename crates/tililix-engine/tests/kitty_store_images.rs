//! Images: ids, numbers, generations, the count cap, the eviction cost, the pool.

mod store_support;

use store_support::Env;
use tililix_engine::graphics::budget::GraphicsPool;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::placement::ImageId;
use tililix_engine::graphics::rig::fakes::b64;
use tililix_engine::graphics::store::{GraphicsConfig, GraphicsState, ImageData};
use tililix_engine::storage::ScreenKey;

fn id(n: u32) -> ImageId {
    ImageId::new(n).expect("non zero")
}

fn ids(env: &Env) -> Vec<u32> {
    env.state
        .store()
        .ids()
        .into_iter()
        .map(ImageId::get)
        .collect()
}

#[test]
fn a_transmitted_image_is_stored_and_found_by_its_number() {
    let mut env = Env::new(GraphicsLimits::default());
    let reply = env.cmd("a=t,f=32,s=1,v=1,I=9;AAAAAA==");
    assert!(reply.contains("I=9") && reply.contains("OK"), "{reply}");
    assert_eq!(ids(&env), vec![2_147_483_647], "the loader assigned the id");
    assert_eq!(
        env.state.store().newest_with_number(9),
        Some(id(2_147_483_647))
    );
    let image = env.state.store().image(id(2_147_483_647)).expect("stored");
    assert_eq!(
        (image.data().width, image.data().height, image.number()),
        (1, 1, 9)
    );
    env.check();
}

#[test]
fn the_newest_image_with_a_number_wins() {
    let mut env = Env::new(GraphicsLimits::default());
    env.apc("a=t,f=32,s=1,v=1,I=4,q=2;AAAAAA==");
    env.apc("a=t,f=32,s=1,v=1,I=4,q=2;AAAAAA==");
    assert_eq!(ids(&env), vec![2_147_483_647, 2_147_483_648]);
    assert_eq!(
        env.state.store().newest_with_number(4),
        Some(id(2_147_483_648))
    );
    assert_eq!(env.state.store().newest_with_number(5), None);
}

#[test]
fn retransmitting_an_id_makes_a_fresh_generation() {
    let mut env = Env::new(GraphicsLimits::default());
    env.px(1, 1, 1);
    let first = env
        .state
        .store()
        .image(id(1))
        .expect("stored")
        .data()
        .generation;
    env.px(1, 1, 1);
    let second = env
        .state
        .store()
        .image(id(1))
        .expect("stored")
        .data()
        .generation;
    assert!(second > first);
    assert_eq!(ids(&env), vec![1]);
    env.check();
}

#[test]
fn the_image_count_cap_evicts_the_oldest_instead_of_refusing() {
    let mut env = Env::new(GraphicsLimits::default().with_images(3));
    for n in 1..=5 {
        env.px(n, 1, 1);
    }
    assert_eq!(ids(&env), vec![3, 4, 5]);
    env.check();
}

#[test]
fn evicting_twenty_thousand_images_is_not_quadratic() {
    let limits = GraphicsLimits::default().with_images(30_000);
    let mut env = Env::new(limits);
    for n in 1..=20_000 {
        env.px(n, 1, 1);
    }
    while env.state.evict_one(&mut env.scr).is_some() {}
    let usage = env.state.usage();
    assert_eq!(usage.evictions, 20_000);
    assert!(
        usage.evict_steps <= 40_000,
        "two steps an eviction at most: {}",
        usage.evict_steps
    );
    assert_eq!(env.state.store().len(), 0);
    assert_eq!(env.cfg.pool.used(), 0, "every lease came back");
    env.check();
}

#[test]
fn a_full_pool_answers_enospc_and_never_touches_another_panes_images() {
    let limits = GraphicsLimits::default()
        .with_pool_bytes(1024)
        .with_screen_bytes(1024)
        .with_in_flight_bytes(1024)
        .with_loading_bytes(1024)
        .validated()
        .expect("valid");
    let pool = GraphicsPool::new(limits.pool_bytes());
    let mut a =
        Env::on(GraphicsConfig::try_new(pool.clone(), limits.clone()).expect("valid limits"));
    let mut b = Env::on(GraphicsConfig::try_new(pool.clone(), limits).expect("valid limits"));
    for n in 1..=3 {
        a.px(n, 1, 1);
    }
    let payload = String::from_utf8(b64(&vec![1_u8; 12 * 12 * 4])).expect("ascii");
    b.apc(&format!("a=t,f=32,s=12,v=12,i=1;{payload}"));
    let reply = b
        .replies
        .first()
        .map(tililix_engine::graphics::rig::fakes::text)
        .unwrap_or_default();
    assert!(reply.contains("ENOSPC"), "{reply}");
    assert_eq!(ids(&a), vec![1, 2, 3], "the other pane keeps every image");
    assert_eq!(ids(&b), Vec::<u32>::new());
    assert_eq!(pool.used(), 768);
    a.check();
    b.check();
}

#[test]
fn pool_returns_to_zero_after_drop() {
    let mut env = Env::new(GraphicsLimits::default());
    let pool = env.cfg.pool.clone();
    for n in 1..=4 {
        env.px(n, 3, 3);
    }
    assert!(pool.used() > 0);
    drop(env);
    assert_eq!(pool.used(), 0);
    assert_eq!(pool.accounting_errors(), 0);
}

#[test]
fn implicit_ids_skip_the_ones_in_use() {
    let mut env = Env::new(GraphicsLimits::default());
    env.apc("a=t,f=32,s=1,v=1,q=2;AAAAAA==");
    env.apc("a=t,f=32,s=1,v=1,q=2;AAAAAA==");
    assert_eq!(ids(&env), vec![2_147_483_647, 2_147_483_648]);
}

#[test]
fn the_shared_types_cross_threads_as_the_spec_says() {
    fn send<T: Send>() {}
    fn send_sync<T: Send + Sync>() {}
    send::<GraphicsState>();
    send_sync::<ImageData>();
}

#[test]
fn eviction_goes_transient_then_unused_then_used_then_placed() {
    let mut env = Env::new(GraphicsLimits::default());
    env.px(1, 1, 1);
    env.p("i=1,p=1"); // placed
    env.px(2, 1, 1);
    env.p("i=2,p=1");
    env.d("d=i,i=2"); // unplaced, used
    env.px(3, 1, 1); // unplaced, unused
    env.apc("a=t,f=32,s=1,v=1,i=4,N=1,q=2;AAAAAA=="); // transient, unused
    let mut order = Vec::new();
    while env.state.evict_one(&mut env.scr).is_some() {
        order.push(ids(&env));
    }
    assert_eq!(
        order,
        vec![vec![1, 2, 3], vec![1, 2], vec![1], vec![]],
        "4, 3, 2, 1: not by age"
    );
    assert_eq!(env.scr.tracked(), 0);
    env.check();
}

#[test]
fn a_placement_charge_never_evicts_its_own_image() {
    let limits = GraphicsLimits::default()
        .with_screen_bytes(256 * 2)
        .with_in_flight_bytes(256 * 2)
        .with_loading_bytes(256 * 2);
    let mut env = Env::new(limits);
    env.px(1, 1, 1);
    env.px(2, 1, 1);
    // Both images fill the screen: placing on 2 needs 256 more, image 1 must go, 2 must stay.
    let reply = env.p("i=2,p=1");
    assert!(reply.contains("OK"), "{reply}");
    assert_eq!(ids(&env), vec![2]);
    assert_eq!(env.placements(), vec![(2, 1)]);
    // Nothing else to evict: the next placement on the only image is refused, image kept.
    let reply = env.p("i=2,p=2");
    assert!(reply.contains("ENOSPC: graphics memory full"), "{reply}");
    assert_eq!(ids(&env), vec![2]);
    env.check();
}

#[test]
fn a_child_charge_never_evicts_its_parents_image() {
    let limits = GraphicsLimits::default()
        .with_screen_bytes(1024)
        .with_in_flight_bytes(1024)
        .with_loading_bytes(1024);
    let mut env = Env::new(limits);
    for n in 1..=3 {
        env.px(n, 1, 1);
    }
    // A transfer in flight holds 256 bytes beside the images, so the limit drops afterwards.
    env.cfg.pane.set_screen_limit(ScreenKey::Primary, 256 * 3);
    assert!(
        env.p("i=1,p=1").contains("OK"),
        "placing evicts image 2, the oldest unpinned"
    );
    assert_eq!(ids(&env), vec![1, 3]);
    // 768 bytes are held: images 1 (placed) and 3 and one placement. Image 3 (the child's) and
    // image 1 (its parent's) are both pinned, so nothing can be evicted for the next charge.
    let reply = env.p("i=3,p=1,P=1,Q=1");
    assert!(reply.contains("ENOSPC: graphics memory full"), "{reply}");
    assert_eq!(
        ids(&env),
        vec![1, 3],
        "neither the child's image nor the parent's was evicted"
    );
    assert_eq!(env.placements(), vec![(1, 1)]);
    env.check();
}

#[test]
fn a_refused_placement_evicts_nothing() {
    let mut env = Env::new(GraphicsLimits::default());
    env.px(1, 1, 1);
    env.px(2, 1, 1);
    let before = env.cfg.pool.used();
    assert!(env.p("i=1,p=1,P=9,Q=1").contains("ENOPARENT"));
    assert_eq!((ids(&env), env.cfg.pool.used()), (vec![1, 2], before));
}
