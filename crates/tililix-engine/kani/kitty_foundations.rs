//! Kani harnesses for `graphics::kernels`. Compiled only under `cfg(kani)` (included by
//! `graphics/mod.rs`); run with `cargo kani -p tililix-engine --harness <name>` once Kani is
//! installed (`cargo install --locked kani-verifier && cargo kani setup`). Every harness has
//! a bounded twin under `tests/kitty_kernels.rs` that runs under `cargo test`.

use super::kernels::{
    b64_decoded_len, b64_max_decoded, charge_step, expected_len, pixel_charge, rect_in_bounds,
    release_step, walk_chain, ChainError, Counter, CHARGE_FLOOR, MAX_CHAIN,
};

/// Any sequence of up to six charges, exact releases and no-ops keeps `used <= limit` and
/// never records an accounting error.
#[kani::proof]
#[kani::unwind(8)]
fn counter_never_exceeds_limit() {
    let limit: u64 = kani::any();
    let mut counter = Counter::new(limit);
    let mut step = 0;
    while step < 6 {
        match kani::any::<u8>() % 3 {
            0 => {
                let _ = counter.charge(kani::any());
            }
            1 => {
                let n: u64 = kani::any();
                kani::assume(n <= counter.used());
                assert!(counter.release(n));
            }
            _ => {}
        }
        assert!(counter.used() <= limit);
        assert!(counter.errors() == 0);
        step += 1;
    }
}

/// An unconditional release never underflows and reports exactly the excess.
#[kani::proof]
fn release_never_underflows() {
    let used: u64 = kani::any();
    let n: u64 = kani::any();
    let (next, exact) = release_step(used, n);
    assert!(next <= used);
    assert!(exact == (n <= used));
    if exact {
        assert!(next == used - n);
    } else {
        assert!(next == 0);
    }
}

/// A charge either fits within the limit or changes nothing.
#[kani::proof]
fn charge_step_stays_within_the_limit() {
    let used: u64 = kani::any();
    let limit: u64 = kani::any();
    let n: u64 = kani::any();
    kani::assume(used <= limit);
    match charge_step(used, limit, n) {
        Some(next) => {
            assert!(next <= limit);
            assert!(next == used + n);
        }
        None => assert!(used.checked_add(n).map_or(true, |sum| sum > limit)),
    }
}

/// An accepted rectangle lies inside the image, and neither `u32` sum wraps.
#[kani::proof]
fn rect_in_bounds_never_wraps() {
    let (x, y, w, h): (u32, u32, u32, u32) = (kani::any(), kani::any(), kani::any(), kani::any());
    let (iw, ih): (u32, u32) = (kani::any(), kani::any());
    if rect_in_bounds(x, y, w, h, iw, ih) {
        assert!(x.checked_add(w).is_some());
        assert!(y.checked_add(h).is_some());
        assert!(u64::from(x) + u64::from(w) <= u64::from(iw));
        assert!(u64::from(y) + u64::from(h) <= u64::from(ih));
    } else {
        assert!(
            u64::from(x) + u64::from(w) > u64::from(iw)
                || u64::from(y) + u64::from(h) > u64::from(ih)
        );
    }
}

/// `expected_len` never overflows and is `None` above the pixel limit.
#[kani::proof]
fn expected_len_never_overflows() {
    let (w, h): (u32, u32) = (kani::any(), kani::any());
    let bpp: u8 = kani::any();
    let (max_side, max_pixels): (u32, u64) = (kani::any(), kani::any());
    match expected_len(w, h, bpp, max_side, max_pixels) {
        Some(len) => {
            assert!(w > 0 && h > 0 && w <= max_side && h <= max_side);
            assert!((1..=4).contains(&bpp));
            assert!(u64::from(w) * u64::from(h) <= max_pixels);
            assert!(len == u64::from(w) * u64::from(h) * u64::from(bpp) || len == u64::MAX);
        }
        None => {}
    }
}

/// The charge of a pixel buffer is at least the floor and at least its real size.
#[kani::proof]
fn pixel_charge_covers_the_buffer() {
    let (w, h): (u32, u32) = (kani::any(), kani::any());
    let charge = pixel_charge(w, h);
    assert!(charge >= CHARGE_FLOOR);
    let real = u128::from(w) * u128::from(h) * 4;
    assert!(u128::from(charge) >= real || charge == u64::MAX);
}

/// The base64 length functions never overflow, and the exact length is within the bound.
#[kani::proof]
fn base64_lengths_never_overflow() {
    let n: usize = kani::any();
    let bound = b64_max_decoded(n);
    assert!(bound <= n);
    if let Some(exact) = b64_decoded_len(n) {
        assert!(exact <= bound);
    }
}

/// A chain walk over any parent table of 12 nodes terminates with a root, a cycle or too deep.
#[kani::proof]
#[kani::unwind(12)]
fn walk_chain_terminates() {
    let parents: [Option<u8>; 12] = kani::any();
    let start: u8 = kani::any();
    let lookup = |node: u8| parents.get(usize::from(node)).copied().flatten();
    match walk_chain(start, lookup) {
        Ok(chain) => {
            assert!(chain.links <= MAX_CHAIN);
            assert!(lookup(chain.root).is_none());
        }
        Err(ChainError::Cycle | ChainError::TooDeep) => {}
    }
}
