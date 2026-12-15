//! Kani proofs of the storage kernels `sweep_plan` and `slot_alloc` (with its release and match
//! companions). Run with `cargo kani -p tililix-engine` from the engine crate; compiled only under
//! `cfg(kani)`, through `storage::kernels`.
#![allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

use crate::storage::kernels::{slot_alloc, slot_matches, slot_release, sweep_plan, SlotAlloc};

/// Up to 3 ids and a free list of up to 2, anything in range or out of range.
#[kani::proof]
#[kani::unwind(6)]
#[kani::solver(cadical)]
fn sweep_plan_keeps_marked_ids_and_frees_the_rest() {
    let marks: [bool; 3] = kani::any();
    let free_raw: [u32; 2] = kani::any();
    let free_len: usize = kani::any();
    kani::assume(free_len <= 2);
    let free = &free_raw[..free_len];
    let plan = sweep_plan(&marks, free);

    for (n, &id) in plan.new_free.iter().enumerate() {
        let i = id as usize;
        assert!(i >= 1 && i < 3, "free ids are real and never id 0");
        assert!(!marks[i], "a marked id is never free");
        for &other in &plan.new_free[n + 1..] {
            assert!(other != id, "no duplicate in the free list");
        }
    }
    for i in 1..3_usize {
        if !marks[i] {
            assert!(
                plan.new_free.contains(&(i as u32)),
                "an unmarked id is freed or already free"
            );
        }
    }
    for &id in &plan.freed_ids {
        assert!(plan.new_free.contains(&id));
        assert!(!free.contains(&id), "freed ids were not free before");
    }
}

#[kani::proof]
#[kani::unwind(6)]
fn slot_alloc_never_hands_out_a_retired_slot() {
    let gens: [u32; 4] = kani::any();
    let free_raw: [u32; 4] = kani::any();
    let free_len: usize = kani::any();
    kani::assume(free_len <= 4);
    let free = &free_raw[..free_len];
    match slot_alloc(&gens, free) {
        SlotAlloc::Reuse {
            free_index,
            slot,
            generation,
        } => {
            assert!(free_index < free_len);
            assert!(free[free_index] == slot);
            assert!((slot as usize) < 4);
            assert!(generation == gens[slot as usize]);
            assert!(generation != u32::MAX, "a retired slot is never reused");
        }
        SlotAlloc::Fresh { slot } => {
            assert!(slot == 4);
            for &s in free {
                assert!(
                    !((s as usize) < 4 && gens[s as usize] != u32::MAX),
                    "a usable free slot was skipped"
                );
            }
        }
        SlotAlloc::Exhausted => assert!(false, "four slots cannot exhaust u32"),
    }
}

#[kani::proof]
fn a_released_handle_never_matches_again() {
    let mut gens: [u32; 4] = kani::any();
    let slot: u32 = kani::any();
    kani::assume(slot < 4);
    let issued = gens[slot as usize];
    kani::assume(issued != u32::MAX);
    let released = slot_release(issued);
    gens[slot as usize] = released.generation;
    assert!(!slot_matches(&gens, slot, issued));
    assert!(released.retired == (released.generation == u32::MAX));
}

#[kani::proof]
fn no_handle_matches_a_retired_slot() {
    let mut gens: [u32; 4] = kani::any();
    let slot: u32 = kani::any();
    kani::assume(slot < 4);
    gens[slot as usize] = u32::MAX;
    let generation: u32 = kani::any();
    assert!(!slot_matches(&gens, slot, generation));
}
