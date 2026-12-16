//! Raw sealed blocks waiting for compression, and the compression step.

use std::collections::VecDeque;

use super::store::Frozen;
use crate::storage::block::INLINE_COMPRESS_BYTES;
use crate::storage::history::Entry;
use crate::sync::Arc;

/// Raw sealed blocks `(first line id, payload bytes)`, oldest first. A block that does not shrink leaves the
/// ledger after one try; prune, retreat and clear forget the blocks they remove.
#[derive(Default, Debug)]
pub(crate) struct RawLedger {
    queue: VecDeque<(u64, u64)>,
    bytes: u64,
}

impl RawLedger {
    pub(crate) fn push(&mut self, start: u64, bytes: u64) {
        self.queue.push_back((start, bytes));
        self.bytes = self.bytes.saturating_add(bytes);
    }

    pub(crate) fn front(&self) -> Option<(u64, u64)> {
        self.queue.front().copied()
    }

    pub(crate) fn pop_front(&mut self) -> Option<(u64, u64)> {
        let e = self.queue.pop_front()?;
        self.bytes = self.bytes.saturating_sub(e.1);
        Some(e)
    }

    /// Drops every entry that starts before `start` (pruned blocks).
    pub(crate) fn forget_before(&mut self, start: u64) {
        while self.queue.front().is_some_and(|e| e.0 < start) {
            self.pop_front();
        }
    }

    /// Drops every entry that starts at or after `start` (retreated blocks).
    pub(crate) fn forget_from(&mut self, start: u64) {
        while let Some(&(s, b)) = self.queue.back() {
            if s < start {
                break;
            }
            self.queue.pop_back();
            self.bytes = self.bytes.saturating_sub(b);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.queue.clear();
        self.bytes = 0;
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &(u64, u64)> {
        self.queue.iter()
    }
}

/// What one compression pass did.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct RawStep {
    /// Blocks replaced by their packed twin.
    pub blocks: u64,
    /// Payload bytes of the blocks tried.
    pub bytes: u64,
}

impl Frozen {
    /// Raw sealed bytes still waiting for compression.
    pub fn raw_pending_bytes(&self) -> u64 {
        self.raw.bytes()
    }

    /// The raw cap in force: `min(limits.max_raw_sealed_bytes, max_stored / 4)`.
    pub(crate) fn raw_cap(&self) -> u64 {
        let ceiling = u64::try_from(self.tail.limits().max_raw_sealed_bytes).unwrap_or(u64::MAX);
        ceiling.min(self.stored_hint / 4)
    }

    /// Tells the store the stored cap the raw cap derives from.
    pub(crate) fn set_stored_hint(&mut self, max_stored_bytes: u64) {
        self.stored_hint = max_stored_bytes;
    }

    /// Compresses the oldest raw blocks while the bytes tried are below `budget` (always at least one block),
    /// stopping early once the ledger is at or under `cap` when one is given. Publishes once.
    pub fn compress_raw(&mut self, budget: usize, cap: Option<u64>) -> RawStep {
        let step = self.compress_raw_quiet(budget, cap);
        if step.blocks > 0 {
            self.publish();
        }
        step
    }

    /// As `compress_raw` without the publish (the caller publishes).
    pub(crate) fn compress_raw_quiet(&mut self, budget: usize, cap: Option<u64>) -> RawStep {
        let mut step = RawStep::default();
        let mut tried = 0_u64;
        let at = self.publisher.next_id();
        while let Some((start, bytes)) = self.raw.front() {
            if tried > 0 && usize::try_from(step.bytes).unwrap_or(usize::MAX) >= budget {
                break;
            }
            if cap.is_some_and(|c| self.raw.bytes() <= c) {
                break;
            }
            self.raw.pop_front();
            let Some(i) = self.blocks.find(start) else {
                continue;
            };
            let Some(old) = self.blocks.get(i).cloned() else {
                continue;
            };
            tried = tried.saturating_add(1);
            step.bytes = step.bytes.saturating_add(bytes);
            let Some(packed) = old.block.compressed(&*self.codec) else {
                continue;
            };
            let (was, now) = (old.block.resident_bytes(), packed.resident_bytes());
            self.publisher.held.left(old.born, at, was);
            let entry = Entry {
                block: Arc::new(packed),
                start: old.start,
                born: at,
            };
            if self.blocks.replace(i, entry) {
                self.stored = self.stored.saturating_sub(was).saturating_add(now);
                step.blocks = step.blocks.saturating_add(1);
            }
        }
        step
    }

    /// Compresses inline while raw bytes exceed the cap (called after every seal).
    pub(crate) fn enforce_raw_cap(&mut self) -> RawStep {
        let cap = self.raw_cap();
        if self.raw.bytes() <= cap {
            return RawStep::default();
        }
        self.compress_raw_quiet(INLINE_COMPRESS_BYTES, Some(cap))
    }

    /// Checks that the ledger names raw blocks only, in order, and that its byte sum is exact.
    pub(crate) fn check_ledger(&self) -> Result<(), &'static str> {
        let mut sum = 0_u64;
        let mut last = None;
        for &(start, bytes) in self.raw.iter() {
            if last.is_some_and(|l| l >= start) {
                return Err("ledger out of order");
            }
            last = Some(start);
            let Some(e) = self.blocks.find(start).and_then(|i| self.blocks.get(i)) else {
                return Err("ledger names a missing block");
            };
            if e.start != start || e.block.is_packed() {
                return Err("ledger names a packed or shifted block");
            }
            sum = sum.saturating_add(bytes);
        }
        if sum != self.raw.bytes() {
            return Err("ledger bytes drifted");
        }
        Ok(())
    }
}
