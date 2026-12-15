//! Pure kernels that production code calls and Kani proves. No hashing, `Arc` or locks in here,
//! and no second copy of their arithmetic anywhere else in the crate.

/// Counts kernel calls in a thread-local (feature `kernel-trace`), so tests can check that
/// production code reaches each kernel.
#[cfg(feature = "kernel-trace")]
pub mod trace {
    use std::cell::Cell;

    /// A kernel with a call counter.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Kernel {
        /// [`sweep_plan`](super::sweep_plan).
        SweepPlan,
        /// [`slot_alloc`](super::slot_alloc).
        SlotAlloc,
        /// [`slot_release`](super::slot_release).
        SlotRelease,
        /// [`slot_matches`](super::slot_matches).
        SlotMatches,
    }

    std::thread_local! {
        static CALLS: Cell<[u64; 4]> = const { Cell::new([0; 4]) };
    }

    fn slot(kernel: Kernel) -> usize {
        match kernel {
            Kernel::SweepPlan => 0,
            Kernel::SlotAlloc => 1,
            Kernel::SlotRelease => 2,
            Kernel::SlotMatches => 3,
        }
    }

    /// Counts one call of `kernel` on this thread.
    pub fn record(kernel: Kernel) {
        CALLS.with(|calls| {
            let mut all = calls.get();
            if let Some(count) = all.get_mut(slot(kernel)) {
                *count = count.saturating_add(1);
            }
            calls.set(all);
        });
    }

    /// Calls of `kernel` on this thread since the last [`reset`].
    pub fn calls(kernel: Kernel) -> u64 {
        CALLS.with(|calls| calls.get().get(slot(kernel)).copied().unwrap_or(0))
    }

    /// Zeroes every counter of this thread.
    pub fn reset() {
        CALLS.with(|calls| calls.set([0; 4]));
    }
}

/// What a sweep does to one table's ids.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SweepPlan {
    /// The whole free list afterwards, popped from the end.
    pub new_free: Vec<u32>,
    /// The ids this sweep frees, ascending.
    pub freed_ids: Vec<u32>,
}

/// Which ids a sweep frees.
///
/// `marks[i]` says id `i` is reachable; `free` is the current free list. Id 0 is reserved and never
/// freed. Old free entries that are marked, out of range or repeated are dropped; every unmarked
/// id that was not already free is freed and appended in ascending order.
pub fn sweep_plan(marks: &[bool], free: &[u32]) -> SweepPlan {
    #[cfg(feature = "kernel-trace")]
    trace::record(trace::Kernel::SweepPlan);
    let mut is_free = vec![false; marks.len()];
    let mut new_free = Vec::with_capacity(free.len());
    for &id in free {
        let Ok(i) = usize::try_from(id) else { continue };
        let marked = marks.get(i).copied().unwrap_or(true);
        if i == 0 || marked {
            continue;
        }
        if let Some(seen) = is_free.get_mut(i) {
            if !*seen {
                *seen = true;
                new_free.push(id);
            }
        }
    }
    let mut freed_ids = Vec::new();
    for (i, &marked) in marks.iter().enumerate().skip(1) {
        let already = is_free.get(i).copied().unwrap_or(true);
        if !marked && !already {
            if let Ok(id) = u32::try_from(i) {
                freed_ids.push(id);
                new_free.push(id);
            }
        }
    }
    SweepPlan {
        new_free,
        freed_ids,
    }
}

/// What the next anchor allocation does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SlotAlloc {
    /// Take `slot` out of the free list at `free_index`; its current generation is `generation`.
    Reuse {
        /// Position in the free list the caller removes.
        free_index: usize,
        /// The slot to hand out.
        slot: u32,
        /// The generation the new handle carries.
        generation: u32,
    },
    /// Append a new slot with generation 0.
    Fresh {
        /// The index of the new slot.
        slot: u32,
    },
    /// No slot index fits in `u32`.
    Exhausted,
}

/// Picks the slot for a new handle: the last free slot that is not retired, else a fresh one.
///
/// A slot whose generation reached `u32::MAX` is retired and is never handed out again, so a
/// stale handle cannot meet a new tenant. Skipped free entries stay in the list.
pub fn slot_alloc(gens: &[u32], free: &[u32]) -> SlotAlloc {
    #[cfg(feature = "kernel-trace")]
    trace::record(trace::Kernel::SlotAlloc);
    for (free_index, &slot) in free.iter().enumerate().rev() {
        let Ok(i) = usize::try_from(slot) else {
            continue;
        };
        if let Some(&generation) = gens.get(i) {
            if generation != u32::MAX {
                return SlotAlloc::Reuse {
                    free_index,
                    slot,
                    generation,
                };
            }
        }
    }
    match u32::try_from(gens.len()) {
        Ok(slot) => SlotAlloc::Fresh { slot },
        Err(_) => SlotAlloc::Exhausted,
    }
}

/// A slot's generation after its tenant leaves.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SlotRelease {
    /// The slot's new generation; every older handle mismatches it.
    pub generation: u32,
    /// The slot reached `u32::MAX` and must not go back on the free list.
    pub retired: bool,
}

/// Bumps a released slot's generation, saturating, and says whether it is now retired.
pub fn slot_release(generation: u32) -> SlotRelease {
    #[cfg(feature = "kernel-trace")]
    trace::record(trace::Kernel::SlotRelease);
    let next = generation.saturating_add(1);
    SlotRelease {
        generation: next,
        retired: next == u32::MAX,
    }
}

/// Whether the handle `(slot, generation)` names the slot's current tenant.
///
/// Never true for `generation == u32::MAX` (no handle carries it) or for a retired slot.
pub fn slot_matches(gens: &[u32], slot: u32, generation: u32) -> bool {
    #[cfg(feature = "kernel-trace")]
    trace::record(trace::Kernel::SlotMatches);
    generation != u32::MAX
        && usize::try_from(slot)
            .ok()
            .and_then(|i| gens.get(i))
            .is_some_and(|&current| current == generation)
}

#[cfg(kani)]
#[path = "../../kani/storage_kernels.rs"]
mod proofs;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every free list of at most three ids drawn from `0..6` (ids 4 and 5 are out of range for 4 marks).
    fn free_lists() -> Vec<Vec<u32>> {
        let mut all = vec![Vec::new()];
        for a in 0..6_u32 {
            all.push(vec![a]);
            for b in 0..6_u32 {
                all.push(vec![a, b]);
                for c in 0..6_u32 {
                    all.push(vec![a, b, c]);
                }
            }
        }
        all
    }

    #[test]
    fn sweep_plan_frees_exactly_the_unmarked_ids_for_every_input() {
        for bits in 0..16_u32 {
            let marks: Vec<bool> = (0..4).map(|i| (bits >> i) & 1 == 1).collect();
            for free in free_lists() {
                let plan = sweep_plan(&marks, &free);
                let mut kept: Vec<u32> = Vec::new();
                for &f in &free {
                    if (1..4).contains(&f) && !marks[f as usize] && !kept.contains(&f) {
                        kept.push(f);
                    }
                }
                let newly: Vec<u32> = (1..4_u32)
                    .filter(|&i| !marks[i as usize] && !kept.contains(&i))
                    .collect();
                assert_eq!(plan.freed_ids, newly, "marks {marks:?} free {free:?}");
                assert_eq!(
                    plan.new_free,
                    [kept, newly].concat(),
                    "marks {marks:?} free {free:?}"
                );
                assert!(!plan.new_free.contains(&0), "id 0 is never freed");
            }
        }
    }

    #[test]
    fn sweep_plan_of_nothing_is_empty() {
        let plan = sweep_plan(&[], &[]);
        assert!(plan.new_free.is_empty() && plan.freed_ids.is_empty());
        let plan = sweep_plan(&[false], &[]);
        assert!(plan.new_free.is_empty(), "a lone id 0 is reserved");
    }

    #[test]
    fn newly_freed_ids_come_last_in_ascending_order() {
        let plan = sweep_plan(&[true, false, true, false, false], &[]);
        assert_eq!(plan.new_free, [1, 3, 4]);
    }

    const GENS: [u32; 4] = [0, 1, u32::MAX - 1, u32::MAX];

    /// All generation triples over `GENS` (three slots) and all free lists over slots `0..4`.
    #[test]
    fn slot_alloc_never_returns_a_retired_slot_and_prefers_the_last_usable() {
        for &g0 in &GENS {
            for &g1 in &GENS {
                for &g2 in &GENS {
                    let gens = [g0, g1, g2];
                    for free in free_lists() {
                        let usable = |s: u32| (s as usize) < 3 && gens[s as usize] != u32::MAX;
                        match slot_alloc(&gens, &free) {
                            SlotAlloc::Reuse {
                                free_index,
                                slot,
                                generation,
                            } => {
                                assert_eq!(free[free_index], slot);
                                assert!(usable(slot), "gens {gens:?} free {free:?}");
                                assert_eq!(generation, gens[slot as usize]);
                                assert!(
                                    free[free_index + 1..].iter().all(|&s| !usable(s)),
                                    "not the last usable one"
                                );
                            }
                            SlotAlloc::Fresh { slot } => {
                                assert_eq!(slot, 3);
                                assert!(
                                    free.iter().all(|&s| !usable(s)),
                                    "a usable free slot was skipped"
                                );
                            }
                            SlotAlloc::Exhausted => panic!("three slots cannot exhaust u32"),
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_released_handle_never_matches_again_and_the_last_generation_retires() {
        for &issued in &GENS {
            if issued == u32::MAX {
                continue;
            }
            let released = slot_release(issued);
            assert_eq!(released.generation, issued.saturating_add(1));
            assert_eq!(released.retired, released.generation == u32::MAX);
            let gens = [released.generation];
            assert!(
                slot_matches(&[issued], 0, issued),
                "the live handle matches before the release"
            );
            assert!(
                !slot_matches(&gens, 0, issued),
                "the stale handle matches after it"
            );
        }
        assert!(slot_release(u32::MAX - 1).retired);
        assert!(!slot_release(u32::MAX - 2).retired);
    }

    #[test]
    fn no_handle_matches_a_retired_generation_or_an_unknown_slot() {
        for &g in &GENS {
            assert!(!slot_matches(&[u32::MAX], 0, g));
        }
        assert!(!slot_matches(&[5], 1, 5), "slot out of range");
        assert!(!slot_matches(&[u32::MAX], 0, u32::MAX));
    }
}
