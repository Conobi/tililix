//! A linear-probing index of `u32` ids with a hard probe cap: a lookup or an insert examines at most
//! [`MAX_PROBE`] slots, whatever keys an attacker feeds it.
//!
//! The table stores a 32-bit tag of the hash beside each id and never the key: the caller's `eq` decides a
//! match from the id, so the key lives once, in the table that owns the entry.

use crate::storage::hash::splitmix;

/// Slots a probe may examine; the table is at least twice this, so a window never meets itself.
pub(crate) const MAX_PROBE: usize = 32;
/// Smallest table, in slots.
const MIN_SLOTS: usize = 64;

/// One slot; tag 0 is empty, and a stored tag is `(hash >> 32) as u32 | 1`.
#[derive(Clone, Copy, Default, Debug)]
struct Slot {
    tag: u32,
    id: u32,
}

/// What a probe found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Probe {
    /// The id whose content matched.
    Found(u32),
    /// Not present; the caller may allocate and [`ProbeTable::fill`] this slot.
    Vacant(usize),
    /// The window is full: refuse, allocate nothing.
    Capped,
}

/// Outcome of [`ProbeTable::rebuild`].
pub(crate) struct Rebuilt {
    /// Ids no build could index; found by id only.
    pub(crate) unindexed: Vec<u32>,
    /// The salt of the last build; the caller hashes new keys with it from now on.
    pub(crate) salt: u64,
    /// Builds run, at most three.
    #[cfg_attr(not(test), allow(dead_code))] // read by the tests that bound the builds
    pub(crate) builds: u32,
}

/// The tag stored for `hash`: never zero.
fn tag_of(hash: u64) -> u32 {
    ((hash >> 32) as u32) | 1
}

/// Puts `id` in the first empty slot of its window; `false` when the window is full.
fn place(slots: &mut [Slot], hash: u64, id: u32) -> bool {
    let mask = slots.len().wrapping_sub(1);
    let home = (hash as usize) & mask;
    for i in 0..MAX_PROBE {
        work_add!(probe_slots, 1);
        if let Some(slot) = slots.get_mut(home.wrapping_add(i) & mask) {
            if slot.tag == 0 {
                *slot = Slot {
                    tag: tag_of(hash),
                    id,
                };
                return true;
            }
        }
    }
    false
}

/// A hash index over `u32` ids with a probe cap and tags.
#[derive(Debug)]
pub(crate) struct ProbeTable {
    slots: Vec<Slot>,
    len: usize,
}

impl ProbeTable {
    /// An empty table that behaves as one of the minimum size and allocates its slots on the first
    /// [`fill`](Self::fill), so a pane that never styles, clusters or links holds none.
    pub(crate) fn new() -> ProbeTable {
        ProbeTable {
            slots: Vec::new(),
            len: 0,
        }
    }

    /// Ids indexed.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Slots held, for byte accounting: 0 until the first fill.
    pub(crate) fn slots_len(&self) -> usize {
        self.slots.len()
    }

    /// Whether the load passed one half: time to [`rebuild`](Self::rebuild) bigger.
    pub(crate) fn wants_growth(&self) -> bool {
        self.len.saturating_mul(2) > self.slots.len()
    }

    /// Looks `hash` up; `eq(id)` says whether the entry behind a tag match is the wanted one.
    ///
    /// Examines at most [`MAX_PROBE`] slots: the first empty slot ends the walk as `Vacant`, a full window
    /// is `Capped`.
    // Inlined: it is the hot lookup of every SGR change, and `eq` is a closure the call site knows.
    #[inline(always)]
    pub(crate) fn probe(&self, hash: u64, mut eq: impl FnMut(u32) -> bool) -> Probe {
        if self.slots.is_empty() {
            // Nothing stored yet: the first fill allocates `MIN_SLOTS`, whose mask this slot is for.
            return Probe::Vacant((hash as usize) & MIN_SLOTS.wrapping_sub(1));
        }
        let mask = self.slots.len().wrapping_sub(1);
        let home = (hash as usize) & mask;
        let tag = tag_of(hash);
        for i in 0..MAX_PROBE {
            work_add!(probe_slots, 1);
            let at = home.wrapping_add(i) & mask;
            let Some(slot) = self.slots.get(at) else {
                return Probe::Capped;
            };
            if slot.tag == 0 {
                return Probe::Vacant(at);
            }
            if slot.tag == tag && eq(slot.id) {
                return Probe::Found(slot.id);
            }
        }
        Probe::Capped
    }

    /// The id whose content matches, if indexed.
    pub(crate) fn find(&self, hash: u64, eq: impl FnMut(u32) -> bool) -> Option<u32> {
        match self.probe(hash, eq) {
            Probe::Found(id) => Some(id),
            Probe::Vacant(_) | Probe::Capped => None,
        }
    }

    /// Stores `id` in the `slot` a `Vacant` probe of `hash` returned, with nothing inserted since.
    pub(crate) fn fill(&mut self, slot: usize, hash: u64, id: u32) {
        if self.slots.is_empty() {
            self.slots.resize(MIN_SLOTS, Slot::default());
        }
        if let Some(s) = self.slots.get_mut(slot) {
            debug_assert_eq!(s.tag, 0, "fill of an occupied slot");
            *s = Slot {
                tag: tag_of(hash),
                id,
            };
            self.len = self.len.saturating_add(1);
        }
    }

    /// Forgets every id and returns to the unallocated state.
    pub(crate) fn clear(&mut self) {
        self.slots = Vec::new();
        self.len = 0;
    }

    /// Indexes `ids` afresh, each hashed by `hash_of(id, salt)`: at most three builds, so a crafted flood
    /// cannot make this quadratic.
    ///
    /// Build 1 uses twice the ids' slots, build 2 doubles that, build 3 keeps that size with a reseeded salt;
    /// `salted` false (the hash ignores the salt) skips build 3, which could only repeat build 2.
    /// An id that still does not fit is returned in `unindexed` and left out. The ids must be distinct live
    /// entries, so an insert only needs a vacant slot, never `eq`.
    pub(crate) fn rebuild(
        &mut self,
        ids: &[u32],
        salt: u64,
        salted: bool,
        hash_of: impl Fn(u32, u64) -> u64,
    ) -> Rebuilt {
        let base = ids
            .len()
            .saturating_mul(2)
            .max(MIN_SLOTS)
            .checked_next_power_of_two()
            .unwrap_or(MIN_SLOTS);
        let mut salt = salt;
        let mut unindexed = Vec::new();
        let mut builds = 0_u32;
        let builds_allowed = if salted { 3_u32 } else { 2 };
        for build in 0..builds_allowed {
            builds = build.wrapping_add(1);
            let size = if build == 0 {
                base
            } else {
                base.saturating_mul(2)
            };
            if build == 2 {
                salt = splitmix(salt) | 1;
            }
            self.slots.clear();
            self.slots.resize(size, Slot::default());
            unindexed.clear();
            for &id in ids {
                if !place(&mut self.slots, hash_of(id, salt), id) {
                    unindexed.push(id);
                }
            }
            if unindexed.is_empty() {
                break;
            }
        }
        self.len = ids.len().saturating_sub(unindexed.len());
        Rebuilt {
            unindexed,
            salt,
            builds,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inserts `key` (the id) with a given hash through the two-phase API.
    fn put(t: &mut ProbeTable, hash: u64, key: u32) -> Probe {
        let p = t.probe(hash, |id| id == key);
        if let Probe::Vacant(slot) = p {
            t.fill(slot, hash, key);
        }
        p
    }

    #[test]
    fn the_33rd_key_of_one_home_slot_is_refused_and_the_32_accepted_are_all_found() {
        let mut t = ProbeTable::new();
        let hash = 0xDEAD_BEEF_0000_0007_u64; // one home slot (7) in a 64-slot table, one tag
        let mut accepted = Vec::new();
        for key in 0..40_u32 {
            match put(&mut t, hash, key) {
                Probe::Found(_) => panic!("key {key} cannot already be present"),
                Probe::Vacant(_) => accepted.push(key),
                Probe::Capped => {}
            }
        }
        assert_eq!(accepted, (0..32).collect::<Vec<_>>());
        assert_eq!(t.len(), 32, "a Capped probe fills nothing");
        for key in 0..40 {
            assert_eq!(t.find(hash, |id| id == key), (key < 32).then_some(key));
        }
    }

    #[test]
    fn a_probe_examines_at_most_32_slots_for_every_home_slot_and_key_count() {
        for home in 0..64_u64 {
            let mut t = ProbeTable::new();
            let hash = (0x1234_u64 << 32) | home;
            crate::storage::work::reset();
            for key in 0..40_u32 {
                put(&mut t, hash, key);
            }
            let before = crate::storage::work::take().probe_slots;
            assert!(before <= 40 * 32, "home {home}: {before} slots");
            // A miss on a full window costs 32 slots.
            crate::storage::work::reset();
            let _ = t.find(hash, |id| id == 999);
            assert_eq!(crate::storage::work::take().probe_slots, 32);
        }
    }

    #[test]
    fn equal_tags_with_different_content_never_give_a_false_hit() {
        let mut t = ProbeTable::new();
        put(&mut t, 0x9999_0000_0000_0003, 1);
        assert_eq!(t.find(0x9999_0000_0000_0003, |id| id == 2), None);
        assert_eq!(t.find(0x9999_0000_0000_0003, |id| id == 1), Some(1));
    }

    #[test]
    fn the_last_home_slot_wraps_and_the_table_matches_a_hashmap_model() {
        let mut t = ProbeTable::new();
        let mut model = std::collections::BTreeMap::new();
        for key in 0..200_u32 {
            let hash = u64::from(key.wrapping_mul(2_654_435_761)) << 20 | (63 - u64::from(key % 3));
            if let Probe::Vacant(_) = put(&mut t, hash, key) {
                model.insert(key, hash);
            }
            while t.wants_growth() {
                let live: Vec<u32> = model.keys().copied().collect();
                let r = t.rebuild(&live, 1, true, |id, _| *model.get(&id).expect("live"));
                assert!(r.unindexed.is_empty());
            }
        }
        for (&key, &hash) in &model {
            assert_eq!(t.find(hash, |id| id == key), Some(key));
        }
        assert_eq!(t.len(), model.len());
    }

    #[test]
    fn a_rebuild_that_caps_grows_reseeds_once_and_leaves_the_rest_unindexed() {
        // Every id hashes to one of two homes whatever the salt: 64 live ids cannot all be indexed.
        let ids: Vec<u32> = (0..64).collect();
        let hash_of = |id: u32, _salt: u64| 0xAB00_0000_0000_0000_u64 | u64::from(id % 2);
        let mut t = ProbeTable::new();
        crate::storage::work::reset();
        let r = t.rebuild(&ids, 5, true, hash_of);
        assert!(r.builds <= 3, "{} builds", r.builds);
        assert_ne!(r.salt, 5, "the third build reseeds");
        let visits = crate::storage::work::take().probe_slots;
        assert!(visits <= 3 * 64 * 32, "{visits} slot visits");
        let found: Vec<u32> = ids
            .iter()
            .copied()
            .filter(|&id| t.find(hash_of(id, r.salt), |x| x == id).is_some())
            .collect();
        let mut both: Vec<u32> = found.iter().chain(&r.unindexed).copied().collect();
        both.sort_unstable();
        assert_eq!(
            both, ids,
            "every live id is found or counted unindexed, none twice"
        );
        assert!(!r.unindexed.is_empty());
    }

    #[test]
    fn capacity_starts_at_64_and_doubles_at_half_load() {
        let mut t = ProbeTable::new();
        assert_eq!(
            t.slots_len(),
            0,
            "nothing is allocated before the first fill"
        );
        put(&mut t, 7, 0);
        assert_eq!(t.slots_len(), 64);
        for key in 1..32_u32 {
            assert!(!t.wants_growth(), "{key} entries of 64 slots");
            put(&mut t, u64::from(key) << 40 | u64::from(key * 2), key);
        }
        assert!(!t.wants_growth(), "exactly half is not over half");
        put(&mut t, 0x77 << 40 | 1, 99);
        assert!(t.wants_growth());
    }

    #[test]
    fn the_first_probe_of_an_unallocated_table_matches_a_fresh_64_slot_one() {
        let lazy = ProbeTable::new();
        assert_eq!(lazy.slots_len(), 0);
        let eager = ProbeTable {
            slots: vec![Slot::default(); MIN_SLOTS],
            len: 0,
        };
        for hash in [0_u64, 1, 63, 64, 0xdead_beef_u64, u64::MAX] {
            assert_eq!(
                lazy.probe(hash, |_| true),
                eager.probe(hash, |_| true),
                "hash {hash:#x}"
            );
            assert_eq!(lazy.find(hash, |_| true), None);
        }
        let mut t = ProbeTable::new();
        let Probe::Vacant(slot) = t.probe(0x1234, |_| true) else {
            panic!("an empty table is vacant");
        };
        t.fill(slot, 0x1234, 9);
        assert_eq!(
            t.slots_len(),
            64,
            "the first fill allocates the minimum size"
        );
        assert_eq!(t.find(0x1234, |id| id == 9), Some(9));
        t.clear();
        assert_eq!(t.slots_len(), 0);
        assert_eq!(t.find(0x1234, |id| id == 9), None);
    }
}
