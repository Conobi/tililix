//! Random command sequences against the store: invariants after every step, and the eviction
//! order against a model.

mod store_support;

use proptest::prelude::*;
use store_support::Env;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::store::port::ScreenPort;

#[allow(clippy::disallowed_types)] // proptest's `prop_oneof!` expands to `std::sync::Arc`
fn command() -> impl Strategy<Value = String> {
    let id = 1_u32..=6;
    let pl = 1_u32..=4;
    prop_oneof![
        id.clone()
            .prop_map(|i| format!("a=t,f=32,s=1,v=1,i={i},q=2;AAAAAA==")),
        (id.clone(), pl.clone()).prop_map(|(i, p)| format!("a=p,i={i},p={p}")),
        (id.clone(), pl.clone(), id.clone(), pl.clone())
            .prop_map(|(i, p, pi, q)| format!("a=p,i={i},p={p},P={pi},Q={q}")),
        (id.clone(), pl.clone()).prop_map(|(i, p)| format!("a=p,i={i},p={p},U=1")),
        id.clone().prop_map(|i| format!("a=d,d=i,i={i}")),
        id.clone().prop_map(|i| format!("a=d,d=I,i={i}")),
        (1_u32..=8, 1_u32..=24).prop_map(|(x, y)| format!("a=d,d=p,x={x},y={y}")),
        Just("a=d,d=a".to_string()),
        Just("a=d,d=A".to_string()),
        (0_u32..=7, 0_u32..=7).prop_map(|(x, y)| format!("a=d,d=r,x={x},y={y}")),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    #[test]
    fn store_invariants_hold(steps in proptest::collection::vec((command(), 0_u16..24), 1..40)) {
        let mut env = Env::new(GraphicsLimits::default().with_images(4).with_placements(6));
        for (cmd, row) in steps {
            env.scr.set_cursor(row, 0);
            env.apc(&cmd);
            env.check();
            prop_assert!(env.state.store().len() <= 4);
            prop_assert!(env.state.store().placement_count() <= 6);
        }
        let pool = env.cfg.pool.clone();
        drop(env);
        prop_assert_eq!(pool.used(), 0);
    }

    #[test]
    fn eviction_order_matches_the_class_model(
        ops in proptest::collection::vec((0_u32..4, 1_u32..=8), 1..24)
    ) {
        // op.0: 0 transmit, 1 transmit transient, 2 place, 3 delete placement (keep image).
        let mut env = Env::new(GraphicsLimits::default());
        let mut model: std::collections::BTreeMap<u32, (u8, u64)> = Default::default();
        let mut clock = 0_u64;
        for (kind, id) in ops {
            clock += 1;
            match kind {
                0 | 1 => {
                    let n = if kind == 1 { ",N=1" } else { "" };
                    env.apc(&format!("a=t,f=32,s=1,v=1,i={id}{n},q=2;AAAAAA=="));
                    model.insert(id, (if kind == 1 { 0 } else { 1 }, clock));
                }
                2 if model.contains_key(&id) => {
                    env.scr.set_cursor((id % 20) as u16, 0);
                    env.p(&format!("i={id},p=1"));
                    model.insert(id, (3, model[&id].1));
                }
                3 if model.contains_key(&id) => {
                    env.d(&format!("d=i,i={id}"));
                    // Only an image that was placed becomes "used"; deleting nothing changes nothing.
                    if model[&id].0 == 3 {
                        model.insert(id, (2, model[&id].1));
                    }
                }
                _ => {}
            }
        }
        // The production rule is `rank_of(placements, used, transient)` with `Rank` ordered
        // UnplacedTransient (0) < Unplaced (1) < UnplacedUsed (2) < Placed (3), then oldest
        // transmission first. The model's class is that rank's number. No tie can occur: a
        // transmission's tick is unique, so the id never decides an order (it is only the last
        // sort key). Pins are set only inside a placement charge, never while this test calls
        // `evict_one` (`a_placement_charge_never_evicts_its_own_image` pins that behaviour).
        let mut want: Vec<(u8, u64, u32)> = model.iter().map(|(i, (c, t))| (*c, *t, *i)).collect();
        want.sort();
        let want: Vec<u32> = want.into_iter().map(|(_, _, i)| i).collect();
        let mut got = Vec::new();
        loop {
            let before = env.state.store().ids();
            if env.state.evict_one(&mut env.scr).is_none() { break; }
            let after = env.state.store().ids();
            got.extend(before.into_iter().filter(|i| !after.contains(i)).map(|i| i.get()));
        }
        prop_assert_eq!(got, want);
    }
}
