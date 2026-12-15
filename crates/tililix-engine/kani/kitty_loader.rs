//! Kani harnesses for the loader kernels. Compiled only under `cfg(kani)` (included by
//! `graphics/mod.rs`); run with `cargo kani -p tililix-engine --harness <name>`. Bounded twins
//! live in `tests/kitty_loader_kernels.rs` and run under `cargo test`.

use super::kernels::{staging_next, widen_in_place};

/// Widening in place reads every source pixel before it can be overwritten: the result equals
/// widening from a copy of the input, for every `bpp` and up to six pixels of symbolic bytes.
#[kani::proof]
#[kani::unwind(8)]
fn widen_in_place_reads_before_it_writes() {
    let bpp: usize = kani::any();
    kani::assume((1..=4).contains(&bpp));
    let pixels: usize = kani::any();
    kani::assume(pixels <= 6);
    let mut buf = [0_u8; 24];
    for byte in buf.iter_mut() {
        *byte = kani::any();
    }
    let original = buf;
    assert!(widen_in_place(&mut buf, pixels, bpp));
    let mut i = 0;
    while i < pixels {
        let s = i * bpp;
        let want = match bpp {
            1 => [original[s], original[s], original[s], 255],
            2 => [original[s], original[s], original[s], original[s + 1]],
            3 => [original[s], original[s + 1], original[s + 2], 255],
            _ => [
                original[s],
                original[s + 1],
                original[s + 2],
                original[s + 3],
            ],
        };
        assert!(buf[i * 4..i * 4 + 4] == want);
        i += 1;
    }
}

/// The next staging size always moves forward, never passes `max(loading_max, needed)`, and is
/// a multiple of the step unless it stopped at that ceiling.
#[kani::proof]
fn staging_next_makes_progress_and_stays_on_the_step() {
    let held: u64 = kani::any();
    let needed: u64 = kani::any();
    let step: u64 = kani::any();
    let loading_max: u64 = kani::any();
    kani::assume(held < needed);
    let next = staging_next(held, needed, step, loading_max);
    let ceiling = if loading_max > needed {
        loading_max
    } else {
        needed
    };
    assert!(next > held);
    assert!(next <= ceiling);
    if step > 0 && next < ceiling {
        assert!(next % step == 0);
    }
}
