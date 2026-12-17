//! The registry of live snapshots and the memory only they keep alive.

use std::collections::VecDeque;

use super::view::SnapshotShared;
use crate::sync::{Arc, Weak};

/// Live snapshots tracked at most; registering one more revokes the oldest. Dropped and
/// revoked snapshots do not count.
pub const MAX_LIVE_SNAPSHOTS: usize = 4096;
/// Default cap on bytes only snapshots hold, per pane.
pub const DEFAULT_MAX_HELD_BYTES: u64 = 64 << 20;

struct Left {
    at: u64,
    bytes: u64,
}

/// Snapshots oldest first (weak, so a dropped snapshot costs nothing) and the blocks that left
/// the list while one of them could still hold them.
pub(crate) struct Held {
    live: VecDeque<Weak<SnapshotShared>>,
    removed: VecDeque<Left>,
    total: u64,
    cap: u64,
    revoked: u64,
}

impl Default for Held {
    fn default() -> Held {
        Held {
            live: VecDeque::new(),
            removed: VecDeque::new(),
            total: 0,
            cap: DEFAULT_MAX_HELD_BYTES,
            revoked: 0,
        }
    }
}

impl Held {
    pub(crate) fn held_bytes(&self) -> u64 {
        self.total
    }

    pub(crate) fn revoked(&self) -> u64 {
        self.revoked
    }

    pub(crate) fn set_cap(&mut self, cap: u64) {
        self.cap = cap;
        self.settle();
    }

    /// Tracks a new snapshot; past the count cap the dead entries go first, and only if that is
    /// not enough is the oldest live one revoked, never `s`.
    pub(crate) fn register(&mut self, s: &Arc<SnapshotShared>) {
        self.live.push_back(Arc::downgrade(s));
        if self.live.len() > MAX_LIVE_SNAPSHOTS {
            self.live
                .retain(|w| w.upgrade().is_some_and(|s| !s.is_revoked()));
        }
        while self.live.len() > MAX_LIVE_SNAPSHOTS {
            if let Some(victim) = self.live.pop_front().and_then(|w| w.upgrade()) {
                victim.revoke();
                self.revoked = self.revoked.saturating_add(1);
            }
        }
    }

    fn drop_dead_front(&mut self) {
        while let Some(front) = self.live.front() {
            match front.upgrade() {
                Some(s) if !s.is_revoked() => break,
                _ => {
                    self.live.pop_front();
                }
            }
        }
    }

    /// Taken-at of the newest live snapshot. Dead entries at the back are popped on the way, so
    /// the scan is amortised O(1) per snapshot, not O(4096) per block that leaves.
    fn newest_taken_at(&mut self) -> Option<u64> {
        while let Some(back) = self.live.back() {
            match back.upgrade() {
                Some(s) if !s.is_revoked() => return Some(s.taken_at),
                _ => {
                    self.live.pop_back();
                }
            }
        }
        None
    }

    /// A block born in view `born` left the list; the next publish (`left_at`) no longer holds
    /// it. Recorded only if some live snapshot could still hold it.
    pub(crate) fn left(&mut self, born: u64, left_at: u64, bytes: u64) {
        if self.newest_taken_at().is_some_and(|t| t >= born) {
            self.removed.push_back(Left { at: left_at, bytes });
            self.total = self.total.saturating_add(bytes);
        }
    }

    /// Forgets what no snapshot can hold any more and revokes the oldest snapshots while the
    /// rest is over the cap. Amortised O(1) per block that left.
    pub(crate) fn settle(&mut self) {
        loop {
            self.drop_dead_front();
            let Some(oldest) = self
                .live
                .front()
                .and_then(Weak::upgrade)
                .map(|s| s.taken_at)
            else {
                self.removed.clear();
                self.total = 0;
                return;
            };
            while let Some(f) = self.removed.front() {
                if f.at > oldest {
                    break;
                }
                self.total = self.total.saturating_sub(f.bytes);
                self.removed.pop_front();
            }
            if self.total <= self.cap {
                return;
            }
            if let Some(victim) = self.live.pop_front().and_then(|w| w.upgrade()) {
                victim.revoke();
                self.revoked = self.revoked.saturating_add(1);
            }
        }
    }

    /// Revokes every snapshot (ED3, RIS) and forgets the held blocks.
    pub(crate) fn revoke_all(&mut self) {
        for w in self.live.drain(..) {
            if let Some(s) = w.upgrade() {
                s.revoke();
                self.revoked = self.revoked.saturating_add(1);
            }
        }
        self.removed.clear();
        self.total = 0;
    }
}
