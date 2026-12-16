//! The host: `a=T`, graphics off, and the other screen as the first victim.

mod store_support;

use store_support::Env;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::rig::fakes::b64;
use tililix_engine::graphics::store::port::ScreenPort;
use tililix_engine::storage::ScreenKey;

#[test]
fn a_t_transmits_and_places_in_one_command() {
    let mut env = Env::new(GraphicsLimits::default());
    let reply = env.cmd("a=T,f=32,s=1,v=1,i=5,p=3;AAAAAA==");
    assert!(reply.contains("OK"), "{reply}");
    assert_eq!(env.placements(), vec![(5, 3)]);
    assert_eq!(env.scr.tracked(), 1);
    env.check();
}

#[test]
fn a_failed_display_keeps_the_image_and_says_why() {
    let mut env = Env::new(GraphicsLimits::default());
    let reply = env.cmd("a=T,f=32,s=1,v=1,i=5,p=3,U=1,P=1,Q=1;AAAAAA==");
    assert!(
        reply.contains("virtual placement cannot refer to a parent"),
        "{reply}"
    );
    assert_eq!(env.state.store().len(), 1, "the image stays, unplaced");
    assert!(env.placements().is_empty());
    env.check();
}

#[test]
fn a_t_at_the_placement_cap_with_everything_on_screen_is_enospc_and_keeps_the_image() {
    let mut env = Env::new(GraphicsLimits::default().with_placements(1));
    env.cmd("a=T,f=32,s=1,v=1,i=1,p=1;AAAAAA==");
    env.scr.set_cursor(1, 0);
    let reply = env.cmd("a=T,f=32,s=1,v=1,i=2,p=1;AAAAAA==");
    assert!(reply.contains("ENOSPC"), "{reply}");
    assert_eq!(env.state.store().len(), 2);
    env.check();
}

#[test]
fn a_screen_with_a_zero_limit_runs_no_graphics() {
    let mut env = Env::new(GraphicsLimits::default());
    env.cfg.pane.set_screen_limit(ScreenKey::Primary, 0);
    env.apc("a=t,f=32,s=1,v=1,i=1,q=2;AAAAAA==");
    assert_eq!(env.state.store().len(), 0);
    assert_eq!(env.replies.len(), 0, "graphics off: not even a reply");
}

#[test]
fn the_inactive_screen_is_evicted_before_the_active_one() {
    use tililix_engine::graphics::store::StateEvictor;
    let limits = GraphicsLimits::default()
        .with_pool_bytes(3328)
        .with_screen_bytes(3328)
        .with_in_flight_bytes(3328)
        .with_loading_bytes(3328);
    let mut env = Env::new(limits);
    env.px(2, 8, 8); // 256 bytes on the active screen: it must survive
                     // The alternate screen of the same pane holds 1,536 bytes.
    let mut alt = Env::on_screen(env.cfg.clone(), ScreenKey::Alternate);
    alt.px(1, 16, 24);
    assert_eq!(alt.state.store().len(), 1);
    // 16x24 RGBA = 1,536 bytes: with the transfer in flight the pool is short, one eviction is
    // needed and the order says the inactive screen pays first. (Measured: a 16x28 transfer
    // would also cost the active image.)
    let payload = String::from_utf8(b64(&vec![5_u8; 16 * 24 * 4])).expect("ascii");
    let cmd = format!("a=t,f=32,s=16,v=24,i=9,q=2;{payload}");
    let mut ev = StateEvictor::new(&mut alt.state, &mut alt.scr);
    env.apc_with(&mut ev, &cmd);
    assert_eq!(
        env.state.store().len(),
        2,
        "images 2 and 9 on the active screen"
    );
    assert_eq!(
        alt.state.store().len(),
        0,
        "the alternate screen paid first"
    );
}
