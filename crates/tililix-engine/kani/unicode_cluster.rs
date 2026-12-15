//! Kani harnesses for the break step and the cluster scan. Compiled only under `cfg(kani)`
//! (included by `unicode/mod.rs`); run with `cargo kani -p tililix-engine --harness <name>`.
//! Every harness has a bounded twin under `tests/unicode_*.rs` that runs under `cargo test`.

use super::{grapheme_break, width_effect, BreakState, ClusterLimits, ClusterScan, Gb, ScanStep};

/// Any state and any pair of classes lead to one of the six states.
#[kani::proof]
#[kani::unwind(8)]
fn break_step_stays_in_the_state_space() {
    let state_index: usize = kani::any();
    let (a, b): (usize, usize) = (kani::any(), kani::any());
    kani::assume(state_index < BreakState::ALL.len() && a < Gb::COUNT && b < Gb::COUNT);
    let mut state = BreakState::ALL[state_index];
    let _ = grapheme_break(Gb::ALL[a], Gb::ALL[b], &mut state);
    assert!(BreakState::ALL.contains(&state));
}

/// `width_effect` is total: no panic for any two values, in or out of range.
#[kani::proof]
fn width_effect_is_total() {
    let _ = width_effect(kani::any(), kani::any());
}

/// Three pushes under small caps never leave the cluster over them (the first scalar is
/// counted even when it alone is over, so the bounds assume room for it).
#[kani::proof]
#[kani::unwind(5)]
fn scan_never_exceeds_its_caps() {
    let max_scalars: usize = kani::any();
    let max_bytes: usize = kani::any();
    kani::assume((1..=4).contains(&max_scalars) && (4..=16).contains(&max_bytes));
    let first: u32 = kani::any();
    kani::assume(first <= 0x10_FFFF);
    let mut scan = ClusterScan::start(
        first,
        ClusterLimits {
            max_scalars,
            max_bytes,
        },
    );
    kani::assume(scan.bytes() <= max_bytes);
    for _ in 0..3 {
        let step = scan.push(kani::any());
        assert!(scan.scalars() <= max_scalars && scan.bytes() <= max_bytes);
        if step == ScanStep::Full {
            assert!(scan.scalars() == max_scalars || scan.bytes() + 4 > max_bytes);
        }
    }
}

/// `absorb` saturates: counters near the top of `usize` never wrap or panic.
#[kani::proof]
fn scan_counters_never_overflow() {
    let mut scan = ClusterScan::start(kani::any(), ClusterLimits::UNBOUNDED);
    for _ in 0..3 {
        scan.absorb(kani::any());
    }
    let _ = scan.push(kani::any());
    assert!(scan.scalars() >= 1 && scan.bytes() >= 1);
}
