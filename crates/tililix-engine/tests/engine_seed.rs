//! The table hash seed: fresh per `product`, reproducible when given, never zero.

use std::num::NonZeroU64;
use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Engine, EngineConfig, HostConfig, HostInfo};
use tililix_engine::parser::ValidatedLimits;
use tililix_engine::storage::Size;

const SIZE: Size = Size { rows: 24, cols: 80 };

#[test]
fn two_product_configs_draw_different_seeds() {
    let seeds: Vec<NonZeroU64> = (0..16).map(|_| HostConfig::product(SIZE).seed).collect();
    let mut sorted = seeds.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), seeds.len(), "seeds repeated: {seeds:?}");
}

#[test]
fn a_given_seed_is_reproducible_and_reaches_the_tables() {
    let seed = NonZeroU64::new(0x5EED_0001).expect("non-zero");
    let a = HostConfig::product_seeded(SIZE, seed);
    let b = HostConfig::product_seeded(SIZE, seed);
    assert_eq!(a.seed, b.seed);
    let digest = |cfg: HostConfig| {
        let mut e = Engine::new(HostInfo::new(cfg).expect("host"), ValidatedLimits::DEFAULT);
        let mut fx = Effects::new(DrainBudget::DEFAULT);
        let mut input = String::new();
        for i in 0..3_000_u32 {
            input.push_str(&format!(
                "\x1b[38;2;{};{};{}mx",
                i & 255,
                (i >> 8) & 255,
                i % 7
            ));
        }
        let _ = e.feed(input.as_bytes(), &mut fx);
        (e.table_usage(), e.hash_seed())
    };
    assert_eq!(digest(a), digest(b));
}

#[test]
fn with_config_takes_the_seed_it_is_given() {
    let seed = NonZeroU64::new(77).expect("non-zero");
    let e = Engine::with_config(EngineConfig::new(SIZE, seed)).expect("engine");
    assert_eq!(e.hash_seed(), seed);
}

#[test]
fn two_default_engines_have_different_seeds_and_zero_is_unrepresentable() {
    let mk = || {
        Engine::new(
            HostInfo::new(HostConfig::product(SIZE)).expect("host"),
            ValidatedLimits::DEFAULT,
        )
        .hash_seed()
    };
    assert_ne!(mk(), mk());
    // `NonZeroU64::new(0)` is `None`, so no config can carry a zero seed; the type is the guard.
    assert!(NonZeroU64::new(0).is_none());
    assert_eq!(std::mem::size_of::<Option<NonZeroU64>>(), 8);
}
