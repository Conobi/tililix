//! Whole-pipeline checks: loader plus store, with the invariants asserted after each step.

mod store_support;

use store_support::Env;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::store::port::ScreenPort;

#[test]
fn a_chunked_transmission_then_a_placement_then_a_delete_round_trips() {
    let mut env = Env::new(GraphicsLimits::default());
    env.apc("a=t,f=32,s=1,v=1,i=1,m=1,q=2;AAAA");
    env.apc("m=0,q=2;AA==");
    assert!(env.p("i=1,p=1").contains("OK"));
    env.d("d=I,i=1");
    assert_eq!(env.state.store().len(), 0);
    assert_eq!(env.cfg.pool.used(), 0);
    env.check();
}

#[test]
fn a_hostile_storm_keeps_the_invariants() {
    let mut env = Env::new(GraphicsLimits::default().with_images(8).with_placements(16));
    let script = [
        "a=t,f=32,s=1,v=1,i=1,q=2;AAAAAA==",
        "a=p,i=1,p=1",
        "a=p,i=1,p=2,P=1,Q=1",
        "a=p,i=1,p=1,P=1,Q=2",
        "a=p,i=1,p=2,P=1,Q=2",
        "a=d,d=r,x=9,y=1",
        "a=d,d=p,x=1,y=1",
        "a=d,d=I,i=1",
        "a=p,i=1,p=1",
        "a=d,d=A",
    ];
    for round in 0..50 {
        for line in script {
            env.scr.set_cursor((round % 20) as u16, 0);
            env.apc(line);
            env.check();
        }
    }
}
