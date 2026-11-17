//! The process-wide bound on catch-up chains: reading a large history into
//! the copy takes many lock turns, and a hundred panes doing it at once would
//! take the machine's time. At most [`CATCH_UP_PERMITS`] chains run; a pane
//! that finds none free asks again after [`PERMIT_RETRY`].

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use tililix_core::search::schedule::CATCH_UP_PERMITS;

/// A counting semaphore that never blocks: the maintainer thread must keep
/// answering commands while it waits.
pub struct Permits {
    free: AtomicUsize,
    #[cfg(feature = "test-hooks")]
    total: usize,
    #[cfg(feature = "test-hooks")]
    peak: AtomicUsize,
}

/// One chain's claim; dropping it, on a panic too, gives the slot back.
pub struct Permit(Arc<Permits>);

impl Permits {
    /// A semaphore of `permits` slots (tests use their own).
    pub fn new(permits: usize) -> Arc<Self> {
        Arc::new(Permits {
            free: AtomicUsize::new(permits),
            #[cfg(feature = "test-hooks")]
            total: permits,
            #[cfg(feature = "test-hooks")]
            peak: AtomicUsize::new(0),
        })
    }

    /// The semaphore of the whole process.
    pub fn shared() -> Arc<Self> {
        static SHARED: OnceLock<Arc<Permits>> = OnceLock::new();
        SHARED
            .get_or_init(|| Permits::new(CATCH_UP_PERMITS))
            .clone()
    }

    /// A slot if one is free; `None` means ask again later.
    pub fn try_acquire(self: &Arc<Self>) -> Option<Permit> {
        let _before = self
            .free
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
            .ok()?;
        #[cfg(feature = "test-hooks")]
        self.peak
            .fetch_max(self.total - _before + 1, Ordering::AcqRel);
        Some(Permit(self.clone()))
    }

    /// Tests: the most slots ever held at once.
    #[cfg(feature = "test-hooks")]
    pub fn peak(&self) -> usize {
        self.peak.load(Ordering::Acquire)
    }

    /// Tests: slots held now.
    #[cfg(feature = "test-hooks")]
    pub fn held(&self) -> usize {
        self.total - self.free.load(Ordering::Acquire)
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.free.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(all(test, feature = "test-hooks"))]
mod tests {
    use super::*;

    #[test]
    fn a_freed_slot_goes_to_the_next_asker() {
        let permits = Permits::new(2);
        let first = permits.try_acquire().expect("one free");
        let second = permits.try_acquire().expect("two free");
        assert!(permits.try_acquire().is_none(), "a third finds none");
        drop(first);
        let third = permits.try_acquire().expect("the freed slot");
        assert!(permits.try_acquire().is_none());
        drop((second, third));
        assert_eq!((permits.held(), permits.peak()), (0, 2));
    }
}
