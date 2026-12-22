//! Which pane's decode runs next.
//!
//! Every pane may have at most one decode queued (the engine suspends a
//! pane's feed on its request). The next job is the queued pane that has
//! consumed the least CPU (start-time fair queuing; at equal CPU a small job
//! goes before a large one, so a single worker still serves a small job after
//! at most one large job); a pane coming back from
//! idle starts at the queue's current virtual time, so idleness is not
//! banked into a burst. Large jobs may hold at most `workers - 1` workers,
//! so a worker is always free for a small one. Pure data: no threads, no
//! clock; the pool tells it how long each job took.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

/// A pane's identity in the queue.
pub type PaneId = u64;

/// Output bytes above which a job is "large" and limited to `workers - 1`.
pub const LARGE_JOB_BYTES: u64 = 4 * 1024 * 1024;

/// Whether a job whose output is estimated at `bytes` is large.
pub fn is_large(bytes: u64) -> bool {
    bytes > LARGE_JOB_BYTES
}

/// The pane already has a job queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Busy;

/// The job to start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picked {
    /// Whose job.
    pub pane: PaneId,
    /// Whether it counts against the large-job cap; give it back to
    /// [`FairQueue::finished`].
    pub large: bool,
}

struct Queued {
    large: bool,
    seq: u64,
}

/// The queue; see the module docs.
pub struct FairQueue {
    workers: usize,
    running: usize,
    running_large: usize,
    /// CPU each pane has consumed, as a virtual time.
    vtime: HashMap<PaneId, Duration>,
    /// The queue's virtual time: the least time among the jobs served so far.
    floor: Duration,
    queued: BTreeMap<PaneId, Queued>,
    next_seq: u64,
}

impl FairQueue {
    /// A queue for `workers` worker threads (at least one).
    pub fn new(workers: usize) -> Self {
        Self {
            workers: workers.max(1),
            running: 0,
            running_large: 0,
            vtime: HashMap::new(),
            floor: Duration::ZERO,
            queued: BTreeMap::new(),
            next_seq: 0,
        }
    }

    /// Queues a job for `pane`. A pane has at most one: the engine suspends it
    /// until the answer, so a second push is a bug in the caller and is refused.
    pub fn push(&mut self, pane: PaneId, large: bool) -> Result<(), Busy> {
        if self.queued.contains_key(&pane) {
            return Err(Busy);
        }
        // A pane back from idle starts at the queue's time, never behind it.
        let t = self.vtime.entry(pane).or_default();
        *t = (*t).max(self.floor);
        self.queued.insert(
            pane,
            Queued {
                large,
                seq: self.next_seq,
            },
        );
        self.next_seq += 1;
        Ok(())
    }

    /// Removes a pane's queued job (a cancel); `false` when none was queued.
    pub fn remove(&mut self, pane: PaneId) -> bool {
        self.queued.remove(&pane).is_some()
    }

    /// The job a free worker should start, or `None` when every worker is
    /// busy or only large jobs wait and their cap is reached.
    pub fn pick(&mut self) -> Option<Picked> {
        if self.running >= self.workers {
            return None;
        }
        let large_full = self.workers >= 2 && self.running_large >= self.workers - 1;
        let (&pane, job) = self
            .queued
            .iter()
            .filter(|(_, q)| !(q.large && large_full))
            .min_by_key(|(pane, q)| {
                (
                    self.vtime.get(pane).copied().unwrap_or_default(),
                    q.large,
                    q.seq,
                )
            })?;
        let large = job.large;
        self.floor = self
            .floor
            .max(self.vtime.get(&pane).copied().unwrap_or_default());
        self.queued.remove(&pane);
        self.running += 1;
        if large {
            self.running_large += 1;
        }
        Some(Picked { pane, large })
    }

    /// Records that `pane`'s job ended after using `cpu`.
    pub fn finished(&mut self, pane: PaneId, cpu: Duration, large: bool) {
        self.running = self.running.saturating_sub(1);
        if large {
            self.running_large = self.running_large.saturating_sub(1);
        }
        // A forgotten pane's last job still ends; do not resurrect its entry.
        if let Some(t) = self.vtime.get_mut(&pane) {
            *t += cpu;
        }
    }

    /// Forgets a pane that is gone, so the table does not grow with panes.
    pub fn forget(&mut self, pane: PaneId) {
        self.queued.remove(&pane);
        self.vtime.remove(&pane);
    }

    /// Jobs waiting.
    pub fn queued(&self) -> usize {
        self.queued.len()
    }

    /// Jobs started and not yet finished.
    pub fn running(&self) -> usize {
        self.running
    }
}
