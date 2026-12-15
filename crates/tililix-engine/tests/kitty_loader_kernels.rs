//! The loader's kernels: in-place widening, the staging step, lease identity.

use proptest::prelude::*;
use tililix_engine::graphics::budget::{
    ChargeKind, Charger, GraphicsPool, NoEvictor, PaneShare, PixelBuf,
};
use tililix_engine::graphics::kernels::{staging_next, widen_in_place};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::storage::ScreenKey;

/// Out-of-place reference: what each pixel of `bpp` bytes becomes in RGBA8.
fn widen_reference(src: &[u8], pixels: usize, bpp: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for px in src.chunks_exact(bpp).take(pixels) {
        match bpp {
            1 => out.extend_from_slice(&[px[0], px[0], px[0], 255]),
            2 => out.extend_from_slice(&[px[0], px[0], px[0], px[1]]),
            3 => out.extend_from_slice(&[px[0], px[1], px[2], 255]),
            _ => out.extend_from_slice(px),
        }
    }
    out
}

/// The bounded twin of the Kani harness `widen_in_place_reads_before_it_writes`.
#[test]
fn widening_in_place_matches_a_reference_for_every_bpp_and_size() {
    for bpp in 1..=4_usize {
        for pixels in 0..=40_usize {
            let src: Vec<u8> = (0..pixels * bpp).map(|i| (i * 37 + 11) as u8).collect();
            let mut buf = src.clone();
            buf.resize(pixels * 4, 0);
            assert!(widen_in_place(&mut buf, pixels, bpp));
            assert_eq!(
                buf,
                widen_reference(&src, pixels, bpp),
                "bpp {bpp}, {pixels} px"
            );
        }
    }
}

#[test]
fn widening_refuses_a_short_buffer_a_bad_bpp_and_an_overflowing_count() {
    let mut buf = vec![9_u8; 7];
    assert!(
        !widen_in_place(&mut buf, 2, 3),
        "7 bytes cannot hold 2 pixels of 4"
    );
    assert_eq!(buf, vec![9_u8; 7], "a refusal touches nothing");
    assert!(!widen_in_place(&mut buf, 1, 0));
    assert!(!widen_in_place(&mut buf, 1, 5));
    assert!(!widen_in_place(&mut buf, usize::MAX, 3));
    assert!(widen_in_place(&mut [], 0, 1), "no pixels is trivially done");
}

proptest! {
    #[test]
    fn widening_matches_the_reference_on_random_bytes(
        bpp in 1_usize..=4,
        bytes in proptest::collection::vec(any::<u8>(), 0..200),
    ) {
        let pixels = bytes.len() / bpp;
        let mut buf = bytes[..pixels * bpp].to_vec();
        buf.resize(pixels * 4, 0);
        prop_assert!(widen_in_place(&mut buf, pixels, bpp));
        prop_assert_eq!(buf, widen_reference(&bytes, pixels, bpp));
    }
}

/// The bounded twin of `staging_next_makes_progress_and_stays_on_the_step`.
#[test]
fn the_staging_step_always_advances_and_never_passes_its_ceiling() {
    for step in 1..=6_u64 {
        for loading_max in 0..=20_u64 {
            for needed in 1..=24_u64 {
                let ceiling = loading_max.max(needed);
                for held in 0..needed {
                    let next = staging_next(held, needed, step, loading_max);
                    assert!(next > held, "no progress: held {held}, step {step}");
                    assert!(next <= ceiling, "past the ceiling {ceiling}: {next}");
                    assert!(
                        next.is_multiple_of(step) || next == ceiling,
                        "off the step: {next}, step {step}, ceiling {ceiling}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_zero_step_cannot_stall_the_staging_loop() {
    assert_eq!(staging_next(0, 10, 0, 100), 100);
    assert_eq!(staging_next(u64::MAX - 1, u64::MAX, 4, 0), u64::MAX);
}

#[test]
fn a_lease_knows_its_pool_and_pane_and_a_pixel_buffer_agrees() {
    let limits = GraphicsLimits::default();
    let (pool, pane) = (
        GraphicsPool::new(limits.pool_bytes()),
        PaneShare::new(&limits),
    );
    let (other_pool, other_pane) = (
        GraphicsPool::new(limits.pool_bytes()),
        PaneShare::new(&limits),
    );
    let mut none = NoEvictor;
    let lease = Charger::new(&pool, &pane, ScreenKey::Primary, &mut none, None)
        .charge(256, ChargeKind::Pixels)
        .expect("fits");
    assert!(lease.belongs_to(&pool, &pane));
    assert!(!lease.belongs_to(&other_pool, &pane), "another pool");
    assert!(!lease.belongs_to(&pool, &other_pane), "another pane");
    let pixels = PixelBuf::new(vec![0; 4].into_boxed_slice(), lease).expect("paid");
    assert!(pixels.belongs_to(&pool, &pane));
    assert!(!pixels.belongs_to(&other_pool, &other_pane));
}
