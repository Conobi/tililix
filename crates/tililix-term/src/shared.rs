//! The terminal behind its lock, shared by the UI thread and the thread that
//! feeds it. Every acquisition goes through [`TerminalShared::lock`], whose
//! guard marks the thread as inside the lock
//! ([`tililix_pty::lock_flag`]), so a nested acquisition is caught instead
//! of deadlocking.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use parking_lot::{Mutex, MutexGuard};
use tililix_core::bench::LockSite;
use tililix_pty::lock_flag::InsideTerminalLock;
use tililix_vt::Terminal;

/// A pane's terminal and the count of UI-thread callers waiting for it.
///
/// A feeding thread that releases the lock while `demand` is non-zero hands
/// it straight to the waiter ([`TermGuard::release`]).
pub struct TerminalShared {
    terminal: Mutex<Terminal>,
    demand: AtomicU32,
}

impl TerminalShared {
    /// Wraps `terminal`; the `Arc` is what the UI and the feeding thread share.
    pub fn new(terminal: Terminal) -> Arc<Self> {
        Arc::new(Self {
            terminal: Mutex::new(terminal),
            demand: AtomicU32::new(0),
        })
    }

    /// Both threads. Blocks until the terminal is free.
    ///
    /// A second acquisition on a thread that already holds one would
    /// deadlock: it panics in debug builds and, in release, logs an error and
    /// returns `None`. The flag is checked before the mutex is touched.
    pub fn lock(&self) -> Option<TermGuard<'_>> {
        let Some(inside) = InsideTerminalLock::enter() else {
            if cfg!(debug_assertions) {
                panic!("nested terminal lock on this thread");
            }
            log::error!("refused a nested terminal lock on this thread");
            return None;
        };
        Some(TermGuard {
            guard: self.terminal.lock(),
            shared: self,
            _inside: inside,
        })
    }

    /// UI thread only: raises `demand`, locks, runs `f`, unlocks, lowers
    /// `demand` (also when `f` panics).
    ///
    /// `f` returns plain data and does no GTK work. `site` tags the wait in
    /// the bench lock-wait histogram. `None` when the lock was refused.
    pub fn with_terminal<T>(
        &self,
        site: LockSite,
        f: impl FnOnce(&mut Terminal) -> T,
    ) -> Option<T> {
        let _demand = Demand::raise(&self.demand);
        #[cfg(feature = "bench")]
        let started = std::time::Instant::now();
        let mut guard = self.lock()?;
        #[cfg(feature = "bench")]
        record_wait(site, started.elapsed());
        #[cfg(not(feature = "bench"))]
        let _ = site;
        Some(f(&mut guard))
    }

    /// UI-thread callers currently waiting for or holding the lock.
    pub fn demand(&self) -> u32 {
        self.demand.load(Ordering::Acquire)
    }
}

/// Keeps `demand` raised for its lifetime, so an early return or a panic in
/// the caller's closure never leaves it raised.
struct Demand<'a>(&'a AtomicU32);

impl<'a> Demand<'a> {
    /// Adds one waiter to `counter` until the returned value drops.
    fn raise(counter: &'a AtomicU32) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self(counter)
    }
}

impl Drop for Demand<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Holds the terminal mutex and the thread's [`InsideTerminalLock`].
///
/// Fields drop in order: the mutex unlocks first, then the flag clears.
/// Dropping the guard is a plain unlock.
pub struct TermGuard<'a> {
    guard: MutexGuard<'a, Terminal>,
    shared: &'a TerminalShared,
    _inside: InsideTerminalLock,
}

impl std::ops::Deref for TermGuard<'_> {
    type Target = Terminal;

    fn deref(&self) -> &Terminal {
        &self.guard
    }
}

impl std::ops::DerefMut for TermGuard<'_> {
    fn deref_mut(&mut self) -> &mut Terminal {
        &mut self.guard
    }
}

impl TerminalShared {
    /// True while the UI thread waits or is about to: the feeder must then
    /// hand the lock over with `unlock_fair` instead of racing to relock.
    fn wants_fair_unlock(&self) -> bool {
        self.demand() > 0
    }
}

impl TermGuard<'_> {
    /// Feeding thread: unlocks with `unlock_fair` when `demand` is non-zero,
    /// so a waiting UI thread gets the terminal before this thread can relock
    /// it; a plain unlock otherwise. The inside flag clears after the unlock.
    pub fn release(self) {
        let TermGuard {
            guard,
            shared,
            _inside,
        } = self;
        if shared.wants_fair_unlock() {
            MutexGuard::unlock_fair(guard);
        } else {
            drop(guard);
        }
    }
}

#[cfg(feature = "bench")]
static LOCK_WAIT_RECORDER: std::sync::OnceLock<fn(LockSite, u64)> = std::sync::OnceLock::new();

/// Bench builds only: called with each main-thread wait in µs (default build has no timestamp).
///
/// The first call wins; later calls are ignored.
#[cfg(feature = "bench")]
pub fn set_lock_wait_recorder(record: fn(LockSite, u64)) {
    let _ = LOCK_WAIT_RECORDER.set(record);
}

/// Hands one UI-thread wait, measured from just before `lock()` to just
/// after it, to the recorder if one is set.
#[cfg(feature = "bench")]
fn record_wait(site: LockSite, waited: std::time::Duration) {
    if let Some(record) = LOCK_WAIT_RECORDER.get() {
        record(site, u64::try_from(waited.as_micros()).unwrap_or(u64::MAX));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `release` must hand over fairly exactly when the UI thread has announced demand.
    #[test]
    fn release_is_fair_only_under_demand() {
        let s = TerminalShared::new(Terminal::new(4, 10, 0).expect("terminal"));
        assert!(!s.wants_fair_unlock());
        s.demand.fetch_add(1, Ordering::AcqRel);
        assert!(s.wants_fair_unlock());
        s.demand.fetch_sub(1, Ordering::AcqRel);
        assert!(!s.wants_fair_unlock());
    }
}
