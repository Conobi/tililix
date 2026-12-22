//! Chunked, structurally shared storage for the three tables, and the account of chunks
//! that live snapshots keep pinned.

use std::any::Any;
use std::mem::size_of;

use crate::storage::kernels::SweepPlan;
use crate::sync::{Arc, Weak};

pub(crate) const CHUNK_SHIFT: u32 = 8;
const CHUNK_MASK: usize = 255;
const CHUNK_ENTRIES: usize = 256;
/// Entries the first chunk reserves: a pane that never styles, links or clusters keeps a few
/// hundred bytes per table instead of a full chunk (growth past it is the ordinary `Vec` one).
const FIRST_CHUNK_ENTRIES: usize = 8;

/// Splits an id into its chunk number and the offset inside the chunk.
pub(crate) fn split(id: u32) -> (usize, usize) {
    let i = id as usize;
    (i.wrapping_shr(CHUNK_SHIFT), i & CHUNK_MASK)
}

/// A write needed a clone the pin cap forbids, or an id did not fit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Refused;

/// Heap bytes an entry keeps alive beyond its own size (the shared text of a cluster or link).
pub(crate) trait Payload {
    /// Bytes of owned or shared heap data this entry points at.
    fn payload_bytes(&self) -> usize;
}

impl Payload for u32 {
    fn payload_bytes(&self) -> usize {
        0
    }
}

/// What a chunk keeps alive once a snapshot is its last holder: the entries and their payloads.
fn chunk_bytes<T: Payload>(chunk: &[T]) -> u64 {
    let payload = chunk.iter().fold(0_usize, |sum, entry| {
        sum.saturating_add(entry.payload_bytes())
    });
    u64::try_from(
        chunk
            .len()
            .saturating_mul(size_of::<T>())
            .saturating_add(payload),
    )
    .unwrap_or(u64::MAX)
}

/// The chunks that were replaced while a snapshot still held them, for all three tables.
pub(crate) struct Pins {
    entries: Vec<(Weak<dyn Any + Send + Sync>, u64)>,
    estimate: u64,
    /// Chunks cloned because a snapshot shared them.
    pub(crate) cloned: u64,
}

impl Pins {
    pub(crate) fn new() -> Pins {
        Pins {
            entries: Vec::new(),
            estimate: 0,
            cloned: 0,
        }
    }

    /// Bytes of replaced chunks some snapshot still holds.
    pub(crate) fn live_bytes(&self) -> u64 {
        self.entries
            .iter()
            .filter(|(chunk, _)| chunk.strong_count() > 0)
            .fold(0_u64, |sum, (_, bytes)| sum.saturating_add(*bytes))
    }

    /// Drops the entries whose chunk is gone and returns the exact live total.
    pub(crate) fn prune(&mut self) -> u64 {
        self.entries.retain(|(chunk, _)| chunk.strong_count() > 0);
        self.estimate = self
            .entries
            .iter()
            .fold(0_u64, |sum, (_, bytes)| sum.saturating_add(*bytes));
        self.estimate
    }

    fn has_room(&mut self, need: u64, cap: u64) -> bool {
        self.estimate.saturating_add(need) <= cap || self.prune().saturating_add(need) <= cap
    }

    fn add<T: Send + Sync + 'static>(&mut self, replaced: &Arc<Vec<T>>, bytes: u64) {
        let typed: Weak<Vec<T>> = Arc::downgrade(replaced);
        let weak: Weak<dyn Any + Send + Sync> = typed;
        self.entries.push((weak, bytes));
        self.estimate = self.estimate.saturating_add(bytes);
        self.cloned = self.cloned.saturating_add(1);
    }
}

/// Entries in chunks of 256 held as `Arc`s, with a liveness flag per id and an explicit LIFO free list.
///
/// Id 0 is a reserved entry that is never freed. A write to a chunk a snapshot shares clones just
/// that chunk, within the pin cap.
pub(crate) struct Slab<T> {
    chunks: Vec<Arc<Vec<T>>>,
    live: Vec<bool>,
    free: Vec<u32>,
    live_count: u32,
}

impl<T: Clone + Send + Sync + Payload + 'static> Slab<T> {
    /// A slab whose id 0 holds `first`.
    pub(crate) fn with_reserved(first: T) -> Slab<T> {
        let mut chunk = Vec::with_capacity(FIRST_CHUNK_ENTRIES);
        chunk.push(first);
        Slab {
            chunks: vec![Arc::new(chunk)],
            live: vec![true],
            free: Vec::new(),
            live_count: 1,
        }
    }

    /// Ids ever issued, live or free.
    #[cfg(test)]
    pub(crate) fn len(&self) -> u32 {
        u32::try_from(self.live.len()).unwrap_or(u32::MAX)
    }

    pub(crate) fn live_count(&self) -> u32 {
        self.live_count
    }

    pub(crate) fn is_live(&self, id: u32) -> bool {
        usize::try_from(id)
            .ok()
            .and_then(|i| self.live.get(i))
            .copied()
            .unwrap_or(false)
    }

    /// The entry of an issued id, live or freed (a freed id keeps its stale entry).
    pub(crate) fn get(&self, id: u32) -> Option<&T> {
        let (chunk, offset) = split(id);
        self.chunks.get(chunk)?.get(offset)
    }

    pub(crate) fn get_live(&self, id: u32) -> Option<&T> {
        if self.is_live(id) {
            self.get(id)
        } else {
            None
        }
    }

    /// Entries of every live id, the reserved one included.
    pub(crate) fn live_entries(&self) -> impl Iterator<Item = &T> + '_ {
        self.live
            .iter()
            .enumerate()
            .filter(|(_, live)| **live)
            .filter_map(|(i, _)| u32::try_from(i).ok().and_then(|id| self.get(id)))
    }

    /// Ids of every live entry but the reserved one.
    pub(crate) fn live_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.live
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, live)| **live)
            .filter_map(|(i, _)| u32::try_from(i).ok())
    }

    pub(crate) fn live_flags(&self) -> &[bool] {
        &self.live
    }

    pub(crate) fn free_list(&self) -> &[u32] {
        &self.free
    }

    /// The chunk list, cloned: what a snapshot holds.
    pub(crate) fn chunk_list(&self) -> Vec<Arc<Vec<T>>> {
        self.chunks.clone()
    }

    /// Stores `value` under a free id (the last freed first) or a new one.
    pub(crate) fn alloc(&mut self, value: T, pins: &mut Pins, cap: u64) -> Result<u32, Refused> {
        if let Some(&id) = self.free.last() {
            let (chunk, offset) = split(id);
            let entries = self.chunk_mut(chunk, pins, cap)?;
            *entries.get_mut(offset).ok_or(Refused)? = value;
            self.free.pop();
            if let Some(flag) = self.live.get_mut(id as usize) {
                *flag = true;
            }
            self.live_count = self.live_count.saturating_add(1);
            return Ok(id);
        }
        let id = u32::try_from(self.live.len()).map_err(|_| Refused)?;
        let (chunk, offset) = split(id);
        if offset == 0 {
            let mut entries = Vec::with_capacity(CHUNK_ENTRIES);
            entries.push(value);
            self.chunks.push(Arc::new(entries));
        } else {
            self.chunk_mut(chunk, pins, cap)?.push(value);
        }
        self.live.push(true);
        self.live_count = self.live_count.saturating_add(1);
        Ok(id)
    }

    /// Frees the ids of `plan` and installs its free list.
    pub(crate) fn apply_sweep(&mut self, plan: SweepPlan) {
        for &id in &plan.freed_ids {
            if let Some(flag) = self.live.get_mut(id as usize) {
                if *flag {
                    *flag = false;
                    self.live_count = self.live_count.saturating_sub(1);
                }
            }
        }
        self.free = plan.new_free;
    }

    fn chunk_mut(
        &mut self,
        chunk: usize,
        pins: &mut Pins,
        cap: u64,
    ) -> Result<&mut Vec<T>, Refused> {
        let slot = self.chunks.get_mut(chunk).ok_or(Refused)?;
        if Arc::get_mut(slot).is_none() {
            let need = chunk_bytes(slot.as_slice());
            if !pins.has_room(need, cap) {
                return Err(Refused);
            }
            let fresh = Arc::new((**slot).clone());
            let replaced = std::mem::replace(slot, fresh);
            pins.add(&replaced, need);
        }
        Arc::get_mut(slot).ok_or(Refused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::kernels::sweep_plan;
    use crate::sync::Arc;

    const BIG: u64 = u64::MAX;

    fn filled(count: u32) -> (Slab<u32>, Pins) {
        let mut slab = Slab::with_reserved(0_u32);
        let mut pins = Pins::new();
        for n in 1..count {
            assert_eq!(slab.alloc(n, &mut pins, BIG), Ok(n));
        }
        (slab, pins)
    }

    fn free_all(slab: &mut Slab<u32>) {
        let marks = vec![false; slab.live_flags().len()];
        let plan = sweep_plan(&marks, slab.free_list());
        slab.apply_sweep(plan);
    }

    #[test]
    fn ids_fill_chunks_of_256_and_read_back() {
        let (slab, pins) = filled(600);
        assert_eq!(slab.len(), 600);
        assert_eq!(slab.live_count(), 600);
        assert_eq!(slab.chunk_list().len(), 3);
        assert_eq!(slab.get(0), Some(&0));
        assert_eq!(slab.get(255), Some(&255));
        assert_eq!(slab.get(256), Some(&256));
        assert_eq!(slab.get(599), Some(&599));
        assert_eq!(slab.get(600), None);
        assert_eq!(pins.cloned, 0);
    }

    #[test]
    fn freed_ids_are_reused_last_freed_highest_first() {
        let (mut slab, mut pins) = filled(5);
        free_all(&mut slab);
        assert_eq!(slab.live_count(), 1);
        assert!(!slab.is_live(3) && slab.get_live(3).is_none() && slab.get(3).is_some());
        assert_eq!(slab.alloc(70, &mut pins, BIG), Ok(4));
        assert_eq!(slab.alloc(71, &mut pins, BIG), Ok(3));
        assert_eq!(slab.get_live(4), Some(&70));
    }

    #[test]
    fn unshared_chunks_are_written_in_place() {
        let (mut slab, mut pins) = filled(10);
        free_all(&mut slab);
        assert_eq!(slab.alloc(5, &mut pins, BIG), Ok(9));
        assert_eq!(pins.cloned, 0);
        assert_eq!(pins.live_bytes(), 0);
    }

    #[test]
    fn a_shared_chunk_is_cloned_once_and_the_old_one_stays_pinned_while_held() {
        let (mut slab, mut pins) = filled(10);
        let held = slab.chunk_list();
        free_all(&mut slab);
        assert_eq!(slab.alloc(5, &mut pins, BIG), Ok(9));
        assert_eq!(pins.cloned, 1);
        assert_eq!(pins.live_bytes(), 10 * std::mem::size_of::<u32>() as u64);
        assert_eq!(
            held[0].get(9),
            Some(&9),
            "the held chunk still has the old entry"
        );
        assert_eq!(slab.alloc(6, &mut pins, BIG), Ok(8));
        assert_eq!(
            pins.cloned, 1,
            "the fresh chunk is unshared, so no second clone"
        );
        drop(held);
        assert_eq!(pins.live_bytes(), 0);
        assert_eq!(pins.prune(), 0);
    }

    #[test]
    fn a_pin_cap_refuses_the_clone_and_changes_nothing() {
        let (mut slab, mut pins) = filled(10);
        let held = slab.chunk_list();
        free_all(&mut slab);
        assert_eq!(slab.alloc(5, &mut pins, 0), Err(Refused));
        assert_eq!(pins.cloned, 0);
        assert_eq!(slab.live_count(), 1, "nothing was allocated");
        assert_eq!(slab.free_list().len(), 9, "the free list is intact");
        assert!(
            Arc::ptr_eq(&held[0], &slab.chunk_list()[0]),
            "the chunk was not replaced"
        );
    }

    #[test]
    fn a_stale_estimate_is_pruned_before_a_clone_is_refused() {
        let (mut slab, mut pins) = filled(10);
        let one_clone = 10 * std::mem::size_of::<u32>() as u64;
        let first = slab.chunk_list();
        free_all(&mut slab);
        assert!(slab.alloc(1, &mut pins, one_clone).is_ok());
        drop(first);
        let second = slab.chunk_list();
        assert!(
            slab.alloc(2, &mut pins, one_clone).is_ok(),
            "the dead pin no longer counts"
        );
        assert_eq!(pins.cloned, 2);
        drop(second);
    }
}
