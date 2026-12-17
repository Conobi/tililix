//! Kernels and limits: the arithmetic every Kitty budget stands on.

use tililix_engine::graphics::kernels::{
    b64_decoded_len, b64_max_decoded, charge_step, expected_len, pixel_charge, rect_in_bounds,
    release_step, walk_chain, Chain, ChainError, Counter, CHARGE_FLOOR, MAX_CHAIN,
};
use tililix_engine::graphics::limits::{GraphicsLimits, LimitsError};

/// Every sequence of five operations from a six-operation alphabet, for every limit up to 6.
#[test]
fn counter_never_exceeds_limit() {
    for limit in 0..=6_u64 {
        for code in 0..6_u32.pow(5) {
            let mut counter = Counter::new(limit);
            let mut rest = code;
            for _ in 0..5 {
                let op = rest % 6;
                rest /= 6;
                match op {
                    0 => {
                        counter.charge(1);
                    }
                    1 => {
                        counter.charge(2);
                    }
                    2 => {
                        counter.charge(5);
                    }
                    3 if counter.used() >= 1 => assert!(counter.release(1)),
                    4 if counter.used() >= 2 => assert!(counter.release(2)),
                    5 => {
                        let held = counter.used();
                        assert!(counter.release(held));
                    }
                    _ => {}
                }
                assert!(
                    counter.used() <= limit,
                    "limit {limit}, sequence {code}: used {}",
                    counter.used()
                );
                assert_eq!(counter.errors(), 0);
            }
        }
    }
}

#[test]
fn a_refused_charge_changes_nothing() {
    let mut counter = Counter::new(10);
    assert!(counter.charge(8));
    assert!(!counter.charge(3));
    assert_eq!(counter.used(), 8);
    assert!(counter.charge(2));
    assert_eq!(counter.used(), 10);
}

#[test]
fn releasing_more_than_charged_clamps_and_counts_an_error() {
    let mut counter = Counter::new(10);
    assert!(counter.charge(3));
    assert!(!counter.release(5));
    assert_eq!(counter.used(), 0);
    assert_eq!(counter.errors(), 1);
}

#[test]
fn charging_near_the_top_of_u64_never_wraps() {
    let mut counter = Counter::new(u64::MAX);
    assert!(counter.charge(u64::MAX));
    assert!(!counter.charge(1));
    assert_eq!(counter.used(), u64::MAX);
    assert_eq!(charge_step(u64::MAX, u64::MAX, 1), None);
    assert_eq!(charge_step(1, 10, u64::MAX), None);
}

#[test]
fn the_steps_are_the_counter_without_state() {
    assert_eq!(charge_step(4, 10, 6), Some(10));
    assert_eq!(charge_step(4, 10, 7), None);
    assert_eq!(release_step(4, 4), (0, true));
    assert_eq!(release_step(4, 5), (0, false));
}

/// Boundary cases, then every rectangle on a 6x6 grid against a plain `u64` reference.
#[test]
fn rect_in_bounds_never_wraps() {
    assert!(
        !rect_in_bounds(u32::MAX - 1, 0, 4, 1, 10, 10),
        "x + w wraps to 2 in u32"
    );
    assert!(!rect_in_bounds(0, u32::MAX, 1, 1, 10, u32::MAX));
    assert!(!rect_in_bounds(u32::MAX, 0, 1, 1, u32::MAX, 10));
    assert!(rect_in_bounds(u32::MAX, 0, 0, 0, u32::MAX, 10));
    assert!(rect_in_bounds(0, 0, 10, 10, 10, 10));
    assert!(!rect_in_bounds(1, 0, 10, 10, 10, 10));
    assert!(rect_in_bounds(0, 0, 0, 0, 0, 0));
    for x in 0..6_u32 {
        for y in 0..6 {
            for w in 0..6 {
                for h in 0..6 {
                    for iw in 0..6 {
                        for ih in 0..6 {
                            let want = u64::from(x) + u64::from(w) <= u64::from(iw)
                                && u64::from(y) + u64::from(h) <= u64::from(ih);
                            assert_eq!(rect_in_bounds(x, y, w, h, iw, ih), want);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn expected_len_checks_every_bound_before_multiplying() {
    let (side, pixels) = (10_000, 64_000_000);
    assert_eq!(expected_len(10, 20, 4, side, pixels), Some(800));
    assert_eq!(expected_len(10, 20, 3, side, pixels), Some(600));
    assert_eq!(
        expected_len(8_000, 8_000, 4, side, pixels),
        Some(256_000_000)
    );
    assert_eq!(expected_len(0, 20, 4, side, pixels), None);
    assert_eq!(expected_len(10, 0, 4, side, pixels), None);
    assert_eq!(expected_len(10_001, 1, 4, side, pixels), None);
    assert_eq!(expected_len(9_000, 9_000, 4, side, pixels), None, "81 Mpx");
    assert_eq!(expected_len(10, 20, 0, side, pixels), None);
    assert_eq!(expected_len(10, 20, 5, side, pixels), None);
    assert_eq!(
        expected_len(u32::MAX, u32::MAX, 4, u32::MAX, u64::MAX),
        Some(u64::MAX)
    );
}

#[test]
fn pixel_charge_has_a_floor_and_saturates() {
    assert_eq!(pixel_charge(1, 1), CHARGE_FLOOR);
    assert_eq!(pixel_charge(0, 0), CHARGE_FLOOR);
    assert_eq!(pixel_charge(8, 8), 256);
    assert_eq!(pixel_charge(10, 10), 400);
    assert_eq!(pixel_charge(u32::MAX, u32::MAX), u64::MAX);
}

#[test]
fn base64_lengths_agree_with_a_reference() {
    for data in 0..500_usize {
        let chars = data / 3 * 4 + [0, 2, 3][data % 3];
        assert_eq!(b64_decoded_len(chars), Some(data), "{data} bytes");
        assert!(b64_max_decoded(chars) >= data, "{data} bytes");
    }
    assert_eq!(b64_decoded_len(1), None);
    assert_eq!(b64_decoded_len(5), None);
    for n in 0..2_000_usize {
        if let Some(exact) = b64_decoded_len(n) {
            assert!(exact <= b64_max_decoded(n), "{n}");
        }
        assert!(b64_max_decoded(n) <= n, "{n}");
    }
    assert_eq!(b64_max_decoded(usize::MAX), usize::MAX / 4 * 3 + 3);
}

fn chain_of(parents: &'static [(u8, u8)]) -> impl FnMut(u8) -> Option<u8> {
    move |node| {
        parents
            .iter()
            .find(|(child, _)| *child == node)
            .map(|(_, parent)| *parent)
    }
}

#[test]
fn a_chain_walks_to_its_root() {
    assert_eq!(
        walk_chain(1_u8, chain_of(&[])),
        Ok(Chain { root: 1, links: 0 })
    );
    assert_eq!(
        walk_chain(1_u8, chain_of(&[(1, 2), (2, 3)])),
        Ok(Chain { root: 3, links: 2 })
    );
    let eight: &'static [(u8, u8)] = &[
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 4),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 8),
    ];
    assert_eq!(
        walk_chain(0_u8, chain_of(eight)),
        Ok(Chain {
            root: 8,
            links: MAX_CHAIN
        })
    );
}

#[test]
fn a_ninth_link_is_too_deep() {
    let nine: &'static [(u8, u8)] = &[
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 4),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 8),
        (8, 9),
    ];
    assert_eq!(walk_chain(0_u8, chain_of(nine)), Err(ChainError::TooDeep));
}

#[test]
fn a_cycle_is_reported_as_a_cycle() {
    assert_eq!(
        walk_chain(1_u8, chain_of(&[(1, 1)])),
        Err(ChainError::Cycle)
    );
    assert_eq!(
        walk_chain(1_u8, chain_of(&[(1, 2), (2, 1)])),
        Err(ChainError::Cycle)
    );
    assert_eq!(
        walk_chain(0_u8, chain_of(&[(0, 1), (1, 2), (2, 3), (3, 1)])),
        Err(ChainError::Cycle)
    );
}

/// A walk over any parent table of up to 12 nodes ends with a root, a cycle or too deep.
#[test]
fn walk_chain_terminates_for_every_small_parent_table() {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    for _ in 0..20_000 {
        let mut table = [None::<u8>; 12];
        for slot in &mut table {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let pick = (seed >> 33) as u8 % 14;
            *slot = if pick >= 12 { None } else { Some(pick) };
        }
        for start in 0..12_u8 {
            match walk_chain(start, |n| table.get(usize::from(n)).copied().flatten()) {
                Ok(chain) => {
                    assert!(chain.links <= MAX_CHAIN);
                    assert_eq!(table.get(usize::from(chain.root)).copied().flatten(), None);
                }
                Err(ChainError::Cycle | ChainError::TooDeep) => {}
            }
        }
    }
}

#[test]
fn the_defaults_are_the_documented_table() {
    let limits = GraphicsLimits::default();
    assert_eq!(limits.screen_bytes(), 320_000_000);
    assert_eq!(limits.pool_bytes(), 1_000_000_000);
    assert_eq!(limits.in_flight_bytes(), 250_000_000);
    assert_eq!(limits.loading_bytes(), 160_000_000);
    assert_eq!(limits.images(), 65_536);
    assert_eq!(limits.placements(), 16_384);
    assert_eq!(limits.frames(), 1_000);
    assert_eq!(limits.image_side(), 10_000);
    assert_eq!(limits.image_pixels(), 64_000_000);
    assert_eq!(limits.png_bytes(), 50_331_648);
    assert_eq!(limits.control_bytes(), 1_024);
    assert_eq!(limits.work_burst(), 4_000_000);
    assert_eq!(limits.work_cap(), 16_000_000);
    assert_eq!(limits.work_per_byte(), 96);
    assert_eq!(limits.compose_pixels(), 16_000_000);
    assert_eq!(limits.parent_chain(), 8);
    assert_eq!(limits.clone().validated(), Ok(limits));
}

#[test]
fn tiny_limits_are_valid() {
    assert!(GraphicsLimits::tiny().validated().is_ok());
}

#[test]
fn setters_replace_one_field() {
    let limits = GraphicsLimits::tiny().with_screen_bytes(1_000);
    assert_eq!(limits.screen_bytes(), 1_000);
    assert_eq!(limits.pool_bytes(), GraphicsLimits::tiny().pool_bytes());
}

#[test]
fn validation_names_the_first_bad_field() {
    let tiny = GraphicsLimits::tiny;
    let bad = |limits: GraphicsLimits| limits.validated();
    assert_eq!(
        bad(tiny().with_pool_bytes(0)),
        Err(LimitsError::Invalid("pool_bytes"))
    );
    assert_eq!(
        bad(tiny().with_screen_bytes(tiny().pool_bytes() + 1)),
        Err(LimitsError::Invalid("screen_bytes"))
    );
    assert_eq!(
        bad(tiny().with_in_flight_bytes(tiny().pool_bytes() + 1)),
        Err(LimitsError::Invalid("in_flight_bytes"))
    );
    assert_eq!(
        bad(tiny().with_loading_bytes(tiny().in_flight_bytes() + 1)),
        Err(LimitsError::Invalid("loading_bytes"))
    );
    assert_eq!(
        bad(tiny().with_images(0)),
        Err(LimitsError::Invalid("images"))
    );
    assert_eq!(
        bad(tiny().with_parent_chain(9)),
        Err(LimitsError::Invalid("parent_chain"))
    );
    assert_eq!(
        bad(tiny().with_parent_chain(0)),
        Err(LimitsError::Invalid("parent_chain"))
    );
    assert_eq!(
        bad(tiny().with_work_cap(1)),
        Err(LimitsError::Invalid("work_cap"))
    );
    assert_eq!(
        bad(tiny().with_work_per_byte(0)),
        Err(LimitsError::Invalid("work_per_byte"))
    );
    assert_eq!(
        bad(tiny().with_control_bytes(0)),
        Err(LimitsError::Invalid("control_bytes"))
    );
    assert_eq!(
        bad(tiny().with_pool_bytes(u64::MAX)),
        Err(LimitsError::Invalid("pool_bytes"))
    );
}

#[test]
fn zero_screen_bytes_is_valid_and_means_graphics_off() {
    assert!(GraphicsLimits::tiny()
        .with_screen_bytes(0)
        .validated()
        .is_ok());
}

#[test]
fn limits_past_what_the_decoder_and_a_file_read_can_serve_are_refused() {
    let default = GraphicsLimits::default();
    let bad = |limits: GraphicsLimits| limits.validated();
    assert_eq!(
        bad(default.clone().with_image_side(10_001)),
        Err(LimitsError::Invalid("image_side"))
    );
    assert_eq!(
        bad(default.clone().with_image_pixels(64_000_001)),
        Err(LimitsError::Invalid("image_pixels"))
    );
    assert_eq!(
        bad(default.clone().with_png_bytes(u64::from(u32::MAX) + 1)),
        Err(LimitsError::Invalid("png_bytes"))
    );
    assert!(default
        .with_png_bytes(u64::from(u32::MAX))
        .validated()
        .is_ok());
}

#[test]
fn a_config_is_only_built_from_valid_limits() {
    use tililix_engine::graphics::budget::GraphicsPool;
    use tililix_engine::graphics::store::GraphicsConfig;
    let bad_limits = GraphicsLimits::default().with_image_side(20_000);
    let pool = GraphicsPool::new(1_000_000);
    assert!(matches!(
        GraphicsConfig::try_new(pool.clone(), bad_limits),
        Err(LimitsError::Invalid("image_side"))
    ));
    assert!(GraphicsConfig::try_new(pool, GraphicsLimits::default()).is_ok());
}
