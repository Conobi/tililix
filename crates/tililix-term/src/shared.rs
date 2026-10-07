//! The terminal behind its lock, shared by the UI thread and the thread that
//! feeds it. Every acquisition goes through [`TerminalShared::lock`], whose
//! guard marks the thread as inside the lock
//! ([`tililix_pty::lock_flag`]), so a nested acquisition is caught instead
//! of deadlocking.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use parking_lot::{Mutex, MutexGuard};
use tililix_core::bench::LockSite;
use tililix_pty::lock_flag::InsideTerminalLock;
use tililix_vt::{Terminal, TerminalEvent};

use crate::events::{EventBatch, PendingEvents};

/// A pane's terminal and the count of UI-thread callers waiting for it.
///
/// A feeding thread that releases the lock while `demand` is non-zero hands
/// it straight to the waiter ([`TermGuard::release`]).
pub struct TerminalShared {
    terminal: Mutex<Terminal>,
    demand: AtomicU32,
    /// Set by the parse thread, cleared by the main thread's wake callback;
    /// one posted wake per false→true flip.
    wake_pending: AtomicBool,
    /// Never locked while the terminal lock is held (lock order rule).
    events: Mutex<PendingEvents>,
    /// Feeds so far, bumped under the terminal lock, so a count read under
    /// the lock is exactly what that lock hold's snapshot contains.
    fed: AtomicU64,
}

impl TerminalShared {
    /// Wraps `terminal`; the `Arc` is what the UI and the feeding thread share.
    pub fn new(terminal: Terminal) -> Arc<Self> {
        Arc::new(Self {
            terminal: Mutex::new(terminal),
            demand: AtomicU32::new(0),
            wake_pending: AtomicBool::new(false),
            events: Mutex::new(PendingEvents::default()),
            fed: AtomicU64::new(0),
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

    /// Feeds counted so far. Read it inside the lock that copies a snapshot
    /// to learn which feeds that snapshot holds.
    pub fn fed_count(&self) -> u64 {
        self.fed.load(Ordering::Acquire)
    }

    /// True when a feed landed after the snapshot that counted `painted`.
    ///
    /// The wake callback draws only then: a frame already in flight when the
    /// wake arrives has usually copied the same output, and a second frame
    /// would only repeat it (and, under CPU load, delay the next key).
    pub fn has_unpainted_output(&self, painted: u64) -> bool {
        self.fed_count() != painted
    }

    /// UI-thread callers currently waiting for or holding the lock.
    pub fn demand(&self) -> u32 {
        self.demand.load(Ordering::Acquire)
    }

    /// Parse thread: merges events (never with the terminal lock held).
    /// PwdReported only sets the flag.
    ///
    /// Leaves `events` empty with its capacity, ready for the next slice.
    pub fn merge_events(&self, events: &mut Vec<TerminalEvent>) {
        debug_assert!(
            !tililix_pty::lock_flag::inside_terminal_lock(),
            "events are merged after the terminal lock is released"
        );
        if events.is_empty() {
            return;
        }
        let mut pending = self.events.lock();
        for event in events.drain(..) {
            pending.merge(event);
        }
    }

    /// Parse thread, once, after its last merge: the next batch ends with `exited`.
    pub fn mark_exited(&self) {
        self.events.lock().mark_exited();
    }

    /// Parse thread: sets wake_pending; true when it was clear, so the caller
    /// must post one wake.
    pub fn request_wake(&self) -> bool {
        !self.wake_pending.swap(true, Ordering::AcqRel)
    }

    /// Main thread wake callback: clears wake_pending first, then takes the batch.
    ///
    /// In that order, an event merged after the take finds the flag clear and
    /// posts a new wake. The events mutex orders the flag with the merge.
    pub fn begin_wake_apply(&self) -> EventBatch {
        debug_assert!(
            !tililix_pty::lock_flag::inside_terminal_lock(),
            "the wake is applied outside the terminal lock"
        );
        self.wake_pending.store(false, Ordering::Release);
        self.events.lock().take()
    }

    /// Lifetime high-water mark and drop counts of the event merge.
    pub fn event_stats(&self) -> EventStats {
        self.events.lock().stats()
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
    /// Counts one feed; call after each `feed` under this same guard.
    pub fn note_fed(&self) {
        self.shared.fed.fetch_add(1, Ordering::AcqRel);
    }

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

/// Lifetime counters of a pane's event merge, for the bench's event-queue line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EventStats {
    /// Largest `PendingEvents::approx_bytes` seen.
    pub high_water_bytes: usize,
    pub notifications_dropped: u64,
    /// Bells merged away: a wake rings once however many arrived.
    pub bells_coalesced: u64,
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

#[cfg(test)]
mod wake_tests {
    use super::*;
    use tililix_vt::{Terminal, TerminalEvent};

    fn shared() -> Arc<TerminalShared> {
        TerminalShared::new(Terminal::new(24, 80, 100).expect("terminal"))
    }

    #[test]
    fn shared_state_crosses_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<TerminalShared>();
    }

    #[test]
    fn one_wake_until_the_owner_applies() {
        let s = shared();
        assert!(s.request_wake());
        assert!(!s.request_wake(), "a pending wake is not posted twice");
        let _ = s.begin_wake_apply();
        assert!(s.request_wake(), "applying re-arms the wake");
    }

    #[test]
    fn events_merged_after_a_take_wait_for_the_next_wake() {
        let s = shared();
        s.merge_events(&mut vec![TerminalEvent::Bell]);
        assert!(s.request_wake());
        assert!(s.begin_wake_apply().bell);
        s.merge_events(&mut vec![TerminalEvent::TitleChanged("late".into())]);
        assert!(s.request_wake(), "the late event needs its own wake");
        assert_eq!(s.begin_wake_apply().title.as_deref(), Some("late"));
    }

    #[test]
    fn merging_empties_the_callers_buffer_and_keeps_its_capacity() {
        let s = shared();
        let mut events = vec![TerminalEvent::Bell, TerminalEvent::Bell];
        s.merge_events(&mut events);
        assert!(events.is_empty());
        assert!(events.capacity() >= 2);
    }

    #[test]
    fn exited_comes_after_what_was_merged_before_it() {
        let s = shared();
        s.merge_events(&mut vec![TerminalEvent::TitleChanged("last".into())]);
        s.mark_exited();
        let order: Vec<_> = s.begin_wake_apply().into_ordered().collect();
        assert_eq!(
            order,
            [
                crate::events::AppliedEvent::Title("last".into()),
                crate::events::AppliedEvent::Exited
            ]
        );
    }

    #[test]
    fn output_is_unpainted_until_a_snapshot_has_every_feed() {
        let s = shared();
        assert!(!s.has_unpainted_output(0), "nothing fed yet");
        s.lock().expect("lock").note_fed();
        assert!(s.has_unpainted_output(0));
        let painted = s.fed_count();
        assert!(!s.has_unpainted_output(painted));
        s.lock().expect("lock").note_fed();
        assert!(s.has_unpainted_output(painted), "a feed after the snapshot");
    }

    #[test]
    fn stats_count_coalesced_bells() {
        let s = shared();
        s.merge_events(&mut vec![TerminalEvent::Bell; 3]);
        let _ = s.begin_wake_apply();
        assert_eq!(s.event_stats().bells_coalesced, 2);
        assert!(s.event_stats().high_water_bytes > 0);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "terminal lock")]
    fn merging_under_the_terminal_lock_panics_in_debug() {
        let s = shared();
        let _guard = s.lock().expect("first lock");
        s.merge_events(&mut vec![TerminalEvent::Bell]);
    }
}
