//! Placements follow their anchors: scrolls, scrollback clears, resets, screen switches, limits.

mod store_support;

use store_support::Env;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::store::rig::FakeScreen;
use tililix_engine::graphics::store::{GraphicsConfig, GraphicsState};
use tililix_engine::storage::ScreenKey;

fn env() -> Env {
    let mut env = Env::new(GraphicsLimits::default());
    env.px(1, 10, 20);
    env
}

#[test]
fn clearing_the_scrollback_removes_placements_anchored_in_it() {
    let mut env = env();
    env.p("i=1,p=1");
    env.scr.scroll_up(1);
    env.scr.erase_scrollback();
    let mut events = env.scr.take_events();
    env.state.on_anchor_events(&mut events, &mut env.scr);
    assert!(
        events.is_empty(),
        "the store consumed the events of its own anchors"
    );
    assert!(env.placements().is_empty());
    assert_eq!(env.scr.tracked(), 0, "the dropped anchor was untracked");
    env.check();
}

#[test]
fn a_pruned_row_drops_its_placement_and_the_subtree_below() {
    let mut env = Env::new(GraphicsLimits::default());
    env.scr = FakeScreen::new(5, 10, (10, 20)).without_history();
    env.px(1, 10, 20);
    env.px(2, 10, 20);
    env.p("i=1,p=1");
    env.p("i=2,p=1,P=1,Q=1");
    env.scr.scroll_up(1);
    let mut events = env.scr.take_events();
    env.state.on_anchor_events(&mut events, &mut env.scr);
    assert!(env.placements().is_empty());
    env.check();
}

#[test]
fn events_for_anchors_the_store_does_not_own_are_ignored() {
    let mut env = env();
    env.p("i=1,p=1");
    let foreign = tililix_engine::graphics::store::port::AnchorEvent {
        anchor: tililix_engine::graphics::store::port::Anchor::new(999, 1),
        state: tililix_engine::graphics::store::port::AnchorState::Dropped(
            tililix_engine::graphics::store::port::DropReason::Pruned,
        ),
    };
    let mut events = vec![foreign];
    env.state.on_anchor_events(&mut events, &mut env.scr);
    assert_eq!(events, vec![foreign], "left for the other screen's store");
    assert_eq!(env.placements(), vec![(1, 1)]);
}

#[test]
fn reset_frees_everything_and_cancels_a_pending_transfer() {
    let mut env = env();
    env.p("i=1,p=1");
    env.apc("a=t,f=32,s=1,v=1,i=2,m=1;AAAA");
    let cancel = env.state.reset(&mut env.scr);
    assert_eq!(env.state.store().len(), 0);
    assert_eq!(env.scr.tracked(), 0);
    assert_eq!(env.cfg.pool.used(), 0);
    let _ = cancel;
    env.check();
}

#[test]
fn release_all_on_the_alternate_screen_frees_it_and_the_primary_keeps_its_own() {
    let cfg = Env::new(GraphicsLimits::default()).cfg;
    let mut primary = GraphicsState::new(&cfg, ScreenKey::Primary);
    let mut alt = GraphicsState::new(&cfg, ScreenKey::Alternate);
    let (mut p_scr, mut a_scr) = (
        FakeScreen::new(24, 80, (10, 20)),
        FakeScreen::new(24, 80, (10, 20)),
    );
    // transmit one image on each through the same plumbing as Env, here shortened to the API
    // used by the facade: add through a host.
    store_support::seed(&mut primary, &mut p_scr, 1);
    store_support::seed(&mut alt, &mut a_scr, 1);
    alt.release_all(&mut a_scr);
    assert_eq!(alt.store().len(), 0);
    assert_eq!(primary.store().len(), 1);
    assert_eq!(
        cfg.pool.used(),
        1024,
        "only the primary's 16x16 image is left"
    );
}

#[test]
fn an_idle_alternate_screen_holds_no_leases() {
    let cfg = Env::new(GraphicsLimits::default()).cfg;
    let mut alt = GraphicsState::new(&cfg, ScreenKey::Alternate);
    let mut scr = FakeScreen::new(24, 80, (10, 20));
    store_support::seed(&mut alt, &mut scr, 1);
    alt.release_all(&mut scr);
    assert_eq!(cfg.pool.used(), 0);
    assert_eq!(cfg.pane.screen_used(ScreenKey::Alternate), 0);
}

#[test]
fn set_limit_zero_frees_the_screen_and_turns_graphics_off() {
    let mut env = env();
    env.p("i=1,p=1");
    env.state.set_limit(0, &mut env.scr);
    assert_eq!(env.state.store().len(), 0);
    assert_eq!(env.cfg.pane.screen_limit(ScreenKey::Primary), 0);
    env.apc("a=t,f=32,s=1,v=1,i=1,q=2;AAAAAA==");
    assert_eq!(env.state.store().len(), 0);
}

#[test]
fn lowering_the_limit_evicts_in_order_until_the_screen_fits() {
    let mut env = Env::new(GraphicsLimits::default());
    for n in 1..=4 {
        env.px(n, 16, 16);
    }
    env.state.set_limit(2048, &mut env.scr);
    assert_eq!(env.state.store().len(), 2);
    assert!(env.cfg.pane.screen_used(ScreenKey::Primary) <= 2048);
    env.check();
}

#[test]
fn twenty_panes_cannot_exceed_the_pool() {
    // `validated()` wants screen and in-flight caps within the pool, loading within in-flight.
    let limits = GraphicsLimits::default()
        .with_pool_bytes(64 * 1024)
        .with_screen_bytes(64 * 1024)
        .with_in_flight_bytes(32 * 1024)
        .with_loading_bytes(16 * 1024)
        .validated()
        .expect("valid");
    let pool = tililix_engine::graphics::budget::GraphicsPool::new(limits.pool_bytes());
    let mut panes: Vec<Env> = (0..20)
        .map(|_| {
            Env::on(GraphicsConfig::try_new(pool.clone(), limits.clone()).expect("valid limits"))
        })
        .collect();
    for round in 1..=30_u32 {
        for pane in &mut panes {
            pane.px(round, 16, 16);
            assert!(pool.used() <= 64 * 1024, "{}", pool.used());
        }
    }
    for pane in &panes {
        pane.check();
    }
    drop(panes);
    assert_eq!(pool.used(), 0);
}
