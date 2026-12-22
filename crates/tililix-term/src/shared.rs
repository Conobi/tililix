//! The terminal behind its lock, shared by the UI thread and the thread that
//! feeds it. Every acquisition goes through [`TerminalShared::lock`], whose
//! guard marks the thread as inside the lock
//! ([`tililix_pty::lock_flag`]), so a nested acquisition is caught instead
//! of deadlocking.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Mutex, MutexGuard};
use tililix_core::bench::LockSite;
use tililix_engine::readers::frame::{CaptureError, CaptureReport, Frame, Pending, ViewRequest};
use tililix_engine::storage::{ClearEpoch, HistorySnapshot, ViewTop};
use tililix_pty::lock_flag::InsideTerminalLock;

use crate::events::{EventBatch, PendingEvents, TerminalEvent};
use crate::hold::{HoldEdge, HoldMirror};
use crate::term::Term;

/// Longest one try-locked draw waits for the terminal; past it the pane shows its previous
/// snapshot and its next attempt blocks. Tunable.
pub const DRAW_LOCK_BUDGET: Duration = Duration::from_micros(500);

// A worker turn and a draw share the terminal: the worker keeps the lock no
// longer than a draw may wait for it, so a draw waits about one read slice.
const _: () = assert!(
    tililix_core::search::schedule::WORKER_TURN_BUDGET.as_nanos() == DRAW_LOCK_BUDGET.as_nanos()
);

/// Outcome of a bounded acquisition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TryLock<T> {
    /// `f` ran exactly once under the lock.
    Done(T),
    /// The budget passed (or, for `try_with_terminal_idle`, the terminal was busy): `f` did
    /// not run, the lock was never held, `demand` is back to its value before the call.
    TimedOut,
    /// Nested on this thread (a bug): nothing ran. Debug builds panic first, as `lock` does.
    Refused,
}

/// A history snapshot paired with the clear count it was taken at.
pub struct HistoryGuard {
    /// The sealed history as of the guard.
    pub snapshot: HistorySnapshot,
    /// Readable without the lock.
    pub epoch: ClearEpoch,
    /// `epoch.current()` when the snapshot was taken: a later value means a clear came in between.
    pub seen: u64,
}

/// A pane's terminal and the count of UI-thread callers waiting for it.
///
/// A feeding thread that releases the lock while `demand` is non-zero hands
/// it straight to the waiter ([`TermGuard::release`]).
pub struct TerminalShared {
    terminal: Mutex<Term>,
    demand: AtomicU32,
    /// Parse threads waiting in [`TerminalShared::lock_as_feeder`]; a worker
    /// turn that sees one ends and backs off.
    feeder_waiting: AtomicU32,
    /// Set by the parse thread, cleared by the main thread's wake callback;
    /// one posted wake per false→true flip.
    wake_pending: AtomicBool,
    /// Never locked while the terminal lock is held (lock order rule).
    events: Mutex<PendingEvents>,
    /// Feeds so far, bumped under the terminal lock, so a count read under
    /// the lock is exactly what that lock hold's snapshot contains.
    fed: AtomicU64,
    /// Bytes fed so far, bumped with `fed` under the terminal lock.
    bytes: AtomicU64,
    /// The last directory the shell reported, host dropped (empty: none or cleared), written
    /// by `merge_events` before the report's event is merged. Kept whole, not hashed, so the
    /// UI derives the hash and the route from one read. Never held with another lock.
    directory: Mutex<Vec<u8>>,
    /// Mode 2026 as of the last lock hold that could change it; read without the lock.
    hold: Arc<HoldMirror>,
}

impl TerminalShared {
    /// Wraps `terminal`; the `Arc` is what the UI and the feeding thread share.
    pub fn new(terminal: Term) -> Arc<Self> {
        Arc::new(Self {
            terminal: Mutex::new(terminal),
            demand: AtomicU32::new(0),
            feeder_waiting: AtomicU32::new(0),
            wake_pending: AtomicBool::new(false),
            events: Mutex::new(PendingEvents::default()),
            fed: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            directory: Mutex::new(Vec::new()),
            hold: Arc::new(HoldMirror::default()),
        })
    }

    /// Both threads. Blocks until the terminal is free.
    ///
    /// A second acquisition on a thread that already holds one would
    /// deadlock: it panics in debug builds and, in release, logs an error and
    /// returns `None`. The flag is checked before the mutex is touched.
    pub fn lock(&self) -> Option<TermGuard<'_>> {
        let inside = enter_once()?;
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
    pub fn with_terminal<T>(&self, site: LockSite, f: impl FnOnce(&mut Term) -> T) -> Option<T> {
        let _demand = Demand::raise(&self.demand);
        #[cfg(feature = "bench")]
        let started = std::time::Instant::now();
        let mut guard = self.lock()?;
        #[cfg(feature = "bench")]
        record_wait(site, started.elapsed());
        #[cfg(not(feature = "bench"))]
        let _ = site;
        let out = f(&mut guard);
        guard.publish_hold();
        Some(out)
    }

    /// UI thread: like `with_terminal`, but gives up after `budget`. Raises `demand` only while
    /// it waits or holds, so `release` hands over fairly only to a live waiter. Bench builds
    /// record the wait (a timeout as `budget`) under `site`.
    pub fn try_with_terminal_for<T>(
        &self,
        site: LockSite,
        budget: Duration,
        f: impl FnOnce(&mut Term) -> T,
    ) -> TryLock<T> {
        let Some(inside) = enter_once() else {
            return TryLock::Refused;
        };
        let _demand = Demand::raise(&self.demand);
        #[cfg(feature = "bench")]
        let started = std::time::Instant::now();
        let Some(raw) = self.terminal.try_lock_for(budget) else {
            #[cfg(feature = "bench")]
            record_wait(site, budget);
            return TryLock::TimedOut;
        };
        #[cfg(feature = "bench")]
        record_wait(site, started.elapsed());
        #[cfg(not(feature = "bench"))]
        let _ = site;
        let mut guard = TermGuard {
            guard: raw,
            shared: self,
            _inside: inside,
        };
        let out = f(&mut guard);
        guard.publish_hold();
        TryLock::Done(out)
    }

    /// UI thread, background work: runs `f` only if the terminal is free this instant. It never
    /// changes mode 2026 (maintenance only moves history), so it does not publish the hold.
    /// Never waits and never raises `demand`, so the feeding thread keeps the lock to
    /// itself; `TimedOut` here means busy, not that a budget passed.
    pub fn try_with_terminal_idle<T>(&self, f: impl FnOnce(&mut Term) -> T) -> TryLock<T> {
        let Some(inside) = enter_once() else {
            return TryLock::Refused;
        };
        let Some(raw) = self.terminal.try_lock() else {
            return TryLock::TimedOut;
        };
        let mut guard = TermGuard {
            guard: raw,
            shared: self,
            _inside: inside,
        };
        TryLock::Done(f(&mut guard))
    }

    /// The pane's synchronized-output mirror; read it without the terminal lock.
    pub fn hold(&self) -> &Arc<HoldMirror> {
        &self.hold
    }

    /// Feeds counted so far. Read it inside the lock that copies a snapshot
    /// to learn which feeds that snapshot holds.
    pub fn fed_count(&self) -> u64 {
        self.fed.load(Ordering::Acquire)
    }

    /// Bytes fed so far, for the output rate; never decreases.
    pub fn bytes_fed(&self) -> u64 {
        self.bytes.load(Ordering::Acquire)
    }

    /// The last directory the shell reported (OSC 7 / OSC 9;9, decoded, any host), empty
    /// before any or after an empty report. The wake that applies `PwdChanged` reads the new
    /// value.
    pub fn directory_path(&self) -> Vec<u8> {
        self.directory.lock().clone()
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

    /// Parse thread: [`TerminalShared::lock`], with `feeder_waiting` raised
    /// while it waits (lowered once the guard is returned).
    pub fn lock_as_feeder(&self) -> Option<TermGuard<'_>> {
        let _waiting = Demand::raise(&self.feeder_waiting);
        self.lock()
    }

    /// True while a parse thread waits for the terminal; the search maintainer
    /// reads it under the lock to end its turn.
    pub fn feeder_waiting(&self) -> bool {
        self.feeder_waiting.load(Ordering::Acquire) > 0
    }

    /// The search maintainer: [`TerminalShared::lock`] with no demand raised, so
    /// the parse thread's release stays plain unless a draw waits. Nested
    /// calls are refused like `lock`. Release with [`TermGuard::release`]:
    /// fair only under demand, so a waiting draw goes first. It never changes mode 2026, so it
    /// does not publish the hold.
    pub fn lock_as_worker(&self) -> Option<TermGuard<'_>> {
        self.lock()
    }

    /// [`TerminalShared::lock_as_worker`] giving up after `wait`: `None` means busy (or refused),
    /// so the worker can go on with work that needs no lock.
    pub fn lock_as_worker_for(&self, wait: Duration) -> Option<TermGuard<'_>> {
        let inside = enter_once()?;
        let raw = self.terminal.try_lock_for(wait)?;
        Some(TermGuard {
            guard: raw,
            shared: self,
            _inside: inside,
        })
    }

    /// An O(1) read-only copy of the sealed history, taken under a short worker lock hold;
    /// `None` when the lock was refused. Reading it needs no lock.
    pub fn history_snapshot(&self) -> Option<HistorySnapshot> {
        let mut g = self.lock_as_worker()?;
        Some(g.engine_mut().history_snapshot())
    }

    /// A snapshot with the clear handle and the count read in the same O(1) lock hold, so a
    /// later `epoch.current() != seen` proves a clear came in after the snapshot.
    pub fn history_guard(&self) -> Option<HistoryGuard> {
        let mut g = self.lock_as_worker()?;
        let e = g.engine_mut();
        let epoch = e.clear_epoch_handle();
        let seen = epoch.current();
        Some(HistoryGuard {
            snapshot: e.history_snapshot(),
            epoch,
            seen,
        })
    }

    /// The clear handle alone, from an O(1) lock hold; reading it afterwards needs no lock.
    pub fn clear_epoch(&self) -> Option<ClearEpoch> {
        let g = self.lock_as_worker()?;
        Some(g.engine().clear_epoch_handle())
    }

    /// Parse thread: merges events (never with the terminal lock held). A `PwdReported`
    /// first moves the directory path, then sets the flag.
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
        for event in events.iter() {
            if let TerminalEvent::PwdReported(raw) = event {
                self.note_directory(raw);
            }
        }
        let mut pending = self.events.lock();
        for event in events.drain(..) {
            pending.merge(event);
        }
    }

    /// Folds one directory report into the path: a path replaces it (host dropped), an empty
    /// report clears it, anything else leaves it.
    fn note_directory(&self, raw: &[u8]) {
        use tililix_core::osc7::{hashed_path, HashedPath};
        match hashed_path(raw) {
            HashedPath::Path(path) => *self.directory.lock() = path,
            HashedPath::Clear => self.directory.lock().clear(),
            HashedPath::Ignore => {}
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

/// Keeps a waiter count (`demand`, `feeder_waiting`) raised for its lifetime,
/// so an early return or a panic in the caller never leaves it raised.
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

/// Marks this thread as inside the terminal lock, or refuses a nested acquisition: a debug
/// panic, else an error log and `None`.
fn enter_once() -> Option<InsideTerminalLock> {
    let inside = InsideTerminalLock::enter();
    if inside.is_none() {
        if cfg!(debug_assertions) {
            panic!("nested terminal lock on this thread");
        }
        log::error!("refused a nested terminal lock on this thread");
    }
    inside
}

/// How the next draw of one pane takes the lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMode {
    /// Give up after this long; the draw then shows the kept snapshot.
    Try(Duration),
    /// Wait until the terminal is free.
    Block,
}

/// What a draw attempt did with the lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockOutcome {
    /// Any acquisition, try or blocking.
    Acquired,
    /// A try-lock ran out of budget; the draw showed the kept snapshot.
    TimedOut,
    /// Refused (nested) or never reached (hidden pane): the skip state is unchanged.
    NotAttempted,
}

/// Per pane: a try-locked draw may give up once; the attempt after a timeout blocks, so a pane
/// never skips two draws in a row. Kept until an acquisition, however many frames later.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DrawLockPolicy {
    skip_pending: bool,
}

impl DrawLockPolicy {
    /// `Block` after a timeout or without a usable kept snapshot; else `Try(DRAW_LOCK_BUDGET)`.
    pub fn mode(&self, usable_snapshot: bool) -> LockMode {
        if self.skip_pending || !usable_snapshot {
            LockMode::Block
        } else {
            LockMode::Try(DRAW_LOCK_BUDGET)
        }
    }

    /// Folds in what the last attempt did.
    pub fn record(&mut self, outcome: LockOutcome) {
        match outcome {
            LockOutcome::Acquired => self.skip_pending = false,
            LockOutcome::TimedOut => self.skip_pending = true,
            LockOutcome::NotAttempted => {}
        }
    }
}

/// What one capture read in its lock hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Captured {
    /// Feeds counted when the rows were copied: the rows hold exactly these.
    pub fed: u64,
    /// What the `pre` closure reported (a selection sync); `false` for `|_| false`.
    pub synced: bool,
    /// The hold the caller meant to end was already replaced by a fresh one: nothing was ended,
    /// run or captured, and the caller plans again.
    pub kept: bool,
    pub report: CaptureReport,
}

impl TerminalShared {
    /// UI thread: `Frame::begin` under the lock, the fed count read in the same hold, then
    /// `Pending::complete` with the lock released.
    ///
    /// `end_hold` is the start of the hold the refresh plan saw: it is ended under the lock only
    /// if the mirror still carries that start, so a fresh hold the parse thread began since is
    /// never cut short (that case returns [`Captured::kept`]); a hold already gone is not an error.
    /// `pre` runs under the lock after the hold ended and before the capture, and its result is
    /// returned as [`Captured::synced`]. `window_rows` is the widget's allocation; a frame that
    /// follows the live grid has the engine's size whatever it says. A refused or kept capture
    /// leaves `frame` untouched.
    #[allow(clippy::too_many_arguments)]
    pub fn capture_frame(
        &self,
        site: LockSite,
        mode: LockMode,
        frame: &mut Frame,
        window_rows: u16,
        end_hold: Option<Instant>,
        now_ms: u64,
        pre: impl FnOnce(&mut Term) -> bool,
    ) -> TryLock<Result<Captured, CaptureError>> {
        let begin = move |term: &mut Term| {
            if let Some(seen) = end_hold {
                match self.hold.held_since() {
                    Some(start) if start == seen => term.end_sync_hold(),
                    Some(_) => return Ok((self.fed_count(), false, None)),
                    None => {}
                }
            }
            let synced = pre(term);
            let fed = self.fed_count();
            let req = match term.engine().view_top() {
                ViewTop::At(anchor) => ViewRequest::at(anchor, window_rows),
                ViewTop::Follow => ViewRequest::follow(window_rows),
            };
            frame
                .begin(term.engine_mut().frame_inputs(now_ms), req)
                .map(|pending| (fed, synced, Some(pending)))
        };
        let attempt = match mode {
            LockMode::Try(budget) => self.try_with_terminal_for(site, budget, begin),
            LockMode::Block => self
                .with_terminal(site, begin)
                .map_or(TryLock::Refused, TryLock::Done),
        };
        match attempt {
            TryLock::Done(Ok((fed, synced, pending))) => TryLock::Done(Ok(Captured {
                fed,
                synced,
                kept: pending.is_none(),
                report: pending.map(Pending::complete).unwrap_or_default(),
            })),
            TryLock::Done(Err(e)) => TryLock::Done(Err(e)),
            TryLock::TimedOut => TryLock::TimedOut,
            TryLock::Refused => TryLock::Refused,
        }
    }

    /// Tests: the first half of [`TerminalShared::capture_frame`], so a test can look at the
    /// lock between `begin` and `complete`.
    #[doc(hidden)]
    pub fn begin_for_test<'f>(&self, frame: &'f mut Frame, window_rows: u16) -> Pending<'f> {
        self.with_terminal(LockSite::Other, |term| {
            frame
                .begin(
                    term.engine_mut().frame_inputs(0),
                    ViewRequest::follow(window_rows),
                )
                .expect("a test capture")
        })
        .expect("lock")
    }
}

/// Holds the terminal mutex and the thread's [`InsideTerminalLock`].
///
/// Fields drop in order: the mutex unlocks first, then the flag clears.
/// Dropping the guard is a plain unlock.
pub struct TermGuard<'a> {
    guard: MutexGuard<'a, Term>,
    shared: &'a TerminalShared,
    _inside: InsideTerminalLock,
}

impl std::ops::Deref for TermGuard<'_> {
    type Target = Term;

    fn deref(&self) -> &Term {
        &self.guard
    }
}

impl std::ops::DerefMut for TermGuard<'_> {
    fn deref_mut(&mut self) -> &mut Term {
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
    /// Someone waits for the terminal: a UI-thread caller (demand) or a parse
    /// thread. The worker ends its turn at the next slice boundary.
    pub fn contended(&self) -> bool {
        self.shared.demand() > 0 || self.shared.feeder_waiting()
    }

    /// Counts one feed of `bytes` bytes and publishes mode 2026; call after each `feed` under
    /// this same guard.
    pub fn note_fed(&self, bytes: usize) -> HoldEdge {
        self.shared.fed.fetch_add(1, Ordering::AcqRel);
        self.shared.bytes.fetch_add(bytes as u64, Ordering::AcqRel);
        self.publish_hold()
    }

    /// Copies the engine's mode 2026 into the mirror; call after anything that can feed, reset or
    /// resize. `with_terminal` and `try_with_terminal_for` do it after their closure, `note_fed`
    /// after a feed.
    pub fn publish_hold(&self) -> HoldEdge {
        self.shared
            .hold
            .observe(self.guard.sync_output(), Instant::now)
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
static LOCK_WAIT_RECORDER: std::sync::OnceLock<fn(LockSite, Duration)> = std::sync::OnceLock::new();

/// Bench builds only: called with each main-thread wait (a default build takes no timestamp).
///
/// The first call wins; later calls are ignored.
#[cfg(feature = "bench")]
pub fn set_lock_wait_recorder(record: fn(LockSite, Duration)) {
    let _ = LOCK_WAIT_RECORDER.set(record);
}

/// Hands one UI-thread wait, measured from just before the acquisition to just after it (a
/// timed-out try as its budget), to the recorder if one is set.
#[cfg(feature = "bench")]
fn record_wait(site: LockSite, waited: Duration) {
    if let Some(record) = LOCK_WAIT_RECORDER.get() {
        record(site, waited);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::TermConfig;

    #[test]
    fn worker_turn_budget_is_the_draw_lock_budget() {
        assert_eq!(
            tililix_core::search::schedule::WORKER_TURN_BUDGET,
            DRAW_LOCK_BUDGET
        );
    }

    /// `release` must hand over fairly exactly when the UI thread has announced demand.
    #[test]
    fn release_is_fair_only_under_demand() {
        let s = TerminalShared::new(
            Term::new(TermConfig {
                scrollback_lines: 0,
                ..TermConfig::test(4, 10)
            })
            .expect("term"),
        );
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
    use crate::events::TerminalEvent;
    use crate::term::{Term, TermConfig};

    fn shared() -> Arc<TerminalShared> {
        TerminalShared::new(Term::new(TermConfig::test(24, 80)).expect("term"))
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
        s.lock().expect("lock").note_fed(1);
        assert!(s.has_unpainted_output(0));
        let painted = s.fed_count();
        assert!(!s.has_unpainted_output(painted));
        s.lock().expect("lock").note_fed(1);
        assert!(s.has_unpainted_output(painted), "a feed after the snapshot");
    }

    #[test]
    fn bytes_fed_counts_every_fed_byte() {
        let s = shared();
        assert_eq!(s.bytes_fed(), 0);
        s.lock().expect("lock").note_fed(5);
        s.lock().expect("lock").note_fed(16 * 1024);
        assert_eq!(s.bytes_fed(), 5 + 16 * 1024);
        assert_eq!(s.fed_count(), 2, "feeds are still counted one by one");
    }

    #[test]
    fn directory_path_follows_reports_from_any_host() {
        let s = shared();
        assert_eq!(s.directory_path(), b"");
        s.merge_events(&mut vec![TerminalEvent::PwdReported(
            b"file://elsewhere/srv/caf%C3%A9".to_vec(),
        )]);
        assert_eq!(s.directory_path(), "/srv/café".as_bytes());
        s.merge_events(&mut vec![TerminalEvent::PwdReported(
            b"kitty-shell-cwd://h/srv/%41".to_vec(),
        )]);
        assert_eq!(s.directory_path(), b"/srv/%41", "kitty paths are raw");
    }

    #[test]
    fn directory_path_ignores_a_malformed_report_and_clears_on_an_empty_one() {
        let s = shared();
        s.merge_events(&mut vec![TerminalEvent::PwdReported(
            b"file:///srv/x".to_vec(),
        )]);
        s.merge_events(&mut vec![TerminalEvent::PwdReported(
            b"http://h/y".to_vec(),
        )]);
        assert_eq!(s.directory_path(), b"/srv/x");
        s.merge_events(&mut vec![TerminalEvent::PwdReported(Vec::new())]);
        assert_eq!(s.directory_path(), b"");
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

#[cfg(test)]
mod draw_lock_tests {
    use super::*;
    use crate::term::TermConfig;
    use proptest::prelude::*;
    use std::sync::mpsc;

    fn shared() -> Arc<TerminalShared> {
        TerminalShared::new(
            Term::new(TermConfig {
                scrollback_lines: 0,
                ..TermConfig::test(4, 10)
            })
            .expect("term"),
        )
    }

    /// Runs `body` while another thread holds `s`'s lock; the holder lets go once `body` returned,
    /// so a `body` that waited for the lock would never return: a try that comes back proves it
    /// did not wait, with no clock involved.
    fn while_held<T>(s: &Arc<TerminalShared>, body: impl FnOnce() -> T) -> T {
        let (locked_tx, locked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let holder = Arc::clone(s);
        let thread = std::thread::spawn(move || {
            let _guard = holder.lock().expect("lock");
            locked_tx.send(()).expect("the test waits");
            let _ = release_rx.recv();
        });
        locked_rx.recv().expect("the holder locked");
        let out = body();
        drop(release_tx);
        thread.join().expect("holder");
        out
    }

    /// A busy lock gives up at its budget, while still held, and never runs `f`.
    #[test]
    fn try_lock_times_out_and_never_runs_f() {
        let s = shared();
        let mut ran = false;
        let outcome = while_held(&s, || {
            s.try_with_terminal_for(LockSite::Draw, DRAW_LOCK_BUDGET, |_| ran = true)
        });
        assert_eq!(outcome, TryLock::TimedOut);
        assert!(!ran, "f ran without the lock");
    }

    /// A waiter that gave up no longer counts: the feeder would otherwise hand the lock to nobody.
    #[test]
    fn try_lock_restores_demand_after_a_timeout() {
        let s = shared();
        let outcome = while_held(&s, || {
            s.try_with_terminal_for(LockSite::Draw, DRAW_LOCK_BUDGET, |_| ())
        });
        assert_eq!(outcome, TryLock::TimedOut);
        assert_eq!(s.demand(), 0);
    }

    #[test]
    fn try_lock_runs_f_once_when_free() {
        let s = shared();
        let mut calls = 0;
        let outcome = s.try_with_terminal_for(LockSite::Draw, DRAW_LOCK_BUDGET, |t| {
            calls += 1;
            t.engine().size().rows
        });
        assert_eq!(outcome, TryLock::Done(4));
        assert_eq!(calls, 1);
        assert_eq!(s.demand(), 0);
    }

    /// A busy terminal is skipped at once: no wait, `f` never runs, no demand raised.
    #[test]
    fn the_idle_try_skips_a_busy_terminal_without_waiting() {
        let s = shared();
        let mut ran = false;
        let outcome = while_held(&s, || s.try_with_terminal_idle(|_| ran = true));
        assert_eq!(outcome, TryLock::TimedOut);
        assert!(!ran, "f ran without the lock");
        assert_eq!(s.demand(), 0);
    }

    /// Background work must not ask the feeder to hand the lock over.
    #[test]
    fn the_idle_try_runs_f_once_and_never_raises_demand() {
        let s = shared();
        let mut calls = 0;
        let outcome = s.try_with_terminal_idle(|t| {
            calls += 1;
            assert_eq!(s.demand(), 0, "the idle try raised demand");
            t.engine().size().rows
        });
        assert_eq!(outcome, TryLock::Done(4));
        assert_eq!(calls, 1);
        assert_eq!(s.demand(), 0);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "nested terminal lock")]
    fn try_lock_nested_panics_in_debug() {
        let s = shared();
        let _guard = s.lock().expect("first lock");
        let _ = s.try_with_terminal_for(LockSite::Draw, DRAW_LOCK_BUDGET, |_| ());
    }

    /// Bench builds count a timed-out wait as the whole budget.
    #[cfg(feature = "bench")]
    #[test]
    fn try_lock_records_a_timeout_as_the_budget() {
        static WAITS: std::sync::Mutex<Vec<(LockSite, Duration)>> =
            std::sync::Mutex::new(Vec::new());
        fn record(site: LockSite, wait: Duration) {
            WAITS.lock().expect("waits").push((site, wait));
        }
        set_lock_wait_recorder(record);
        let s = shared();
        let budget = Duration::from_micros(700);
        let outcome = while_held(&s, || {
            s.try_with_terminal_for(LockSite::Draw, budget, |_| ())
        });
        assert_eq!(outcome, TryLock::TimedOut);
        assert!(WAITS
            .lock()
            .expect("waits")
            .contains(&(LockSite::Draw, budget)));
    }

    #[test]
    fn draw_lock_policy_tries_by_default() {
        assert_eq!(
            DrawLockPolicy::default().mode(true),
            LockMode::Try(DRAW_LOCK_BUDGET)
        );
    }

    #[test]
    fn draw_lock_policy_blocks_without_a_usable_snapshot() {
        assert_eq!(DrawLockPolicy::default().mode(false), LockMode::Block);
    }

    #[test]
    fn draw_lock_policy_blocks_after_a_timeout() {
        let mut policy = DrawLockPolicy::default();
        policy.record(LockOutcome::TimedOut);
        assert_eq!(policy.mode(true), LockMode::Block);
    }

    #[test]
    fn draw_lock_policy_acquired_clears_the_skip() {
        let mut policy = DrawLockPolicy::default();
        policy.record(LockOutcome::TimedOut);
        policy.record(LockOutcome::Acquired);
        assert_eq!(policy.mode(true), LockMode::Try(DRAW_LOCK_BUDGET));
    }

    /// A pane deferred or hidden for many frames still blocks on its next real attempt.
    #[test]
    fn draw_lock_policy_not_attempted_keeps_the_skip() {
        let mut policy = DrawLockPolicy::default();
        policy.record(LockOutcome::TimedOut);
        for _ in 0..10 {
            policy.record(LockOutcome::NotAttempted);
        }
        assert_eq!(policy.mode(true), LockMode::Block);
    }

    /// What the lock does to one draw attempt in the model below.
    #[derive(Debug, Clone, Copy)]
    enum Lock {
        Free,
        Contended,
        Unreached,
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// Whatever the contention and snapshot history, a timeout is followed by an
        /// acquisition before the next timeout: a pane never skips two draws in a row.
        #[test]
        fn draw_lock_policy_never_skips_twice(
            steps in proptest::collection::vec(
                (any::<bool>(), prop_oneof![Just(Lock::Free), Just(Lock::Contended), Just(Lock::Unreached)]),
                0..200,
            )
        ) {
            let mut policy = DrawLockPolicy::default();
            let mut skipped_since_acquired = false;
            for (usable, lock) in steps {
                let outcome = match (lock, policy.mode(usable)) {
                    (Lock::Unreached, _) => LockOutcome::NotAttempted,
                    (Lock::Contended, LockMode::Try(_)) => LockOutcome::TimedOut,
                    (Lock::Contended, LockMode::Block) | (Lock::Free, _) => LockOutcome::Acquired,
                };
                match outcome {
                    LockOutcome::TimedOut => {
                        prop_assert!(!skipped_since_acquired, "two skips with no acquisition between them");
                        skipped_since_acquired = true;
                    }
                    LockOutcome::Acquired => skipped_since_acquired = false,
                    LockOutcome::NotAttempted => {}
                }
                policy.record(outcome);
            }
        }
    }
}
