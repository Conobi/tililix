//! Deadlines for requests the host answered late or never.
//!
//! A hostile or slow filesystem can stall a read for ever, and a pane
//! suspended on a request feeds nothing, so no per-pane timer can be trusted
//! to notice. [`Supervisor`] holds the deadlines as pure data over a clock
//! the caller passes in; [`Watchdog`] is the one process-wide thread that
//! polls every pane's supervisor, and sleeps whenever nothing is outstanding.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use tililix_engine::effects::RequestId;

use crate::medium_file::Progress;

/// A file read that makes no progress for this long is abandoned.
pub const FILE_IDLE: Duration = Duration::from_secs(2);
/// A file read is abandoned after this long whatever its progress.
pub const FILE_TOTAL: Duration = Duration::from_secs(20);
/// A decode is abandoned this long after its request, queue wait included.
pub const DECODE_TOTAL: Duration = Duration::from_secs(30);
/// How often the watchdog polls while a request is outstanding.
pub const WATCHDOG_PERIOD: Duration = Duration::from_millis(250);

/// Which deadline fired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expired {
    /// A file read: idle or overall.
    File,
    /// A decode.
    Decode,
}

struct Entry {
    kind: Expired,
    started: Instant,
    cancel: Arc<AtomicBool>,
    progress: Option<Arc<Progress>>,
    seen: u64,
    last_change: Instant,
}

/// The deadlines of one pane's outstanding requests.
#[derive(Default)]
pub struct Supervisor {
    entries: BTreeMap<RequestId, Entry>,
}

impl Supervisor {
    /// No deadlines.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts watching a file read requested at `started`: 2 s without
    /// progress, 20 s overall.
    pub fn watch_file(
        &mut self,
        id: RequestId,
        started: Instant,
        cancel: Arc<AtomicBool>,
        progress: Arc<Progress>,
    ) {
        let seen = progress.get();
        self.entries.insert(
            id,
            Entry {
                kind: Expired::File,
                started,
                cancel,
                progress: Some(progress),
                seen,
                last_change: started,
            },
        );
    }

    /// Starts watching a decode requested at `started` (not when a worker
    /// picked it up): 30 s overall.
    pub fn watch_decode(&mut self, id: RequestId, started: Instant, cancel: Arc<AtomicBool>) {
        self.entries.insert(
            id,
            Entry {
                kind: Expired::Decode,
                started,
                cancel,
                progress: None,
                seen: 0,
                last_change: started,
            },
        );
    }

    /// Forgets a finished or cancelled request.
    pub fn unwatch(&mut self, id: RequestId) {
        self.entries.remove(&id);
    }

    /// Requests still watched.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing is watched.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Expires every request past a deadline at `now`: its cancel flag is
    /// set (the worker stops) and it is forgotten. The caller answers each
    /// returned id `Failed`; the worker's own late answer is dropped by the
    /// engine.
    ///
    /// The idle clock restarts when progress is seen to have grown, so it is
    /// accurate to one poll period.
    pub fn poll(&mut self, now: Instant) -> Vec<(RequestId, Expired)> {
        let mut fired = Vec::new();
        for (id, e) in &mut self.entries {
            let overall = match e.kind {
                Expired::File => FILE_TOTAL,
                Expired::Decode => DECODE_TOTAL,
            };
            let mut dead = now.saturating_duration_since(e.started) > overall;
            if let (Expired::File, Some(p)) = (e.kind, &e.progress) {
                let bytes = p.get();
                if bytes != e.seen {
                    e.seen = bytes;
                    e.last_change = now;
                }
                dead |= now.saturating_duration_since(e.last_change) > FILE_IDLE;
            }
            if dead {
                e.cancel.store(true, Ordering::Relaxed);
                fired.push((*id, e.kind));
            }
        }
        for (id, _) in &fired {
            self.entries.remove(id);
        }
        fired
    }
}

/// What the watchdog polls: one pane's host.
pub trait Pollable: Send + Sync {
    /// Expires deadlines at `now` and answers what expired.
    fn poll(&self, now: Instant);
    /// Requests the host is waiting on; the watchdog sleeps when all are zero.
    ///
    /// Must not take a lock a caller of [`Watchdog::wake`] may hold (keep a
    /// counter in an atomic): the watchdog calls it while deciding to sleep.
    fn outstanding(&self) -> usize;
}

#[derive(Default)]
struct WatchState {
    hosts: Vec<Weak<dyn Pollable>>,
    /// The polling thread is alive (or, for a manual watchdog, never needed).
    running: bool,
    /// A host took on a request since the thread last looked. Set and cleared
    /// under the lock the thread waits on, so a wake is never lost between
    /// its check and its wait.
    pending: bool,
}

/// Clears `running` when the polling thread ends, even by a panic, so the
/// next registration starts a new one.
struct RunGuard(Weak<Watchdog>);

impl Drop for RunGuard {
    fn drop(&mut self) {
        if let Some(wd) = self.0.upgrade() {
            wd.lock().running = false;
        }
    }
}

/// The process-wide thread that polls every registered host.
///
/// It waits on a condition variable while no host has anything outstanding
/// (no idle wake-ups), and polls every [`WATCHDOG_PERIOD`] otherwise. A host
/// calls [`Watchdog::wake`] after it counts a new request.
pub struct Watchdog {
    state: Mutex<WatchState>,
    cv: Condvar,
    autostart: bool,
    fail_spawns: AtomicUsize,
    pause: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl Watchdog {
    fn build(autostart: bool) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(WatchState {
                running: !autostart,
                ..WatchState::default()
            }),
            cv: Condvar::new(),
            autostart,
            fail_spawns: AtomicUsize::new(0),
            pause: Mutex::new(None),
        })
    }

    /// A watchdog that starts its thread on the first registration.
    pub fn new() -> Arc<Self> {
        Self::build(true)
    }

    /// A watchdog with no thread, for tests that call [`Watchdog::poll_all`]
    /// with their own clock. It counts as running.
    pub fn manual() -> Arc<Self> {
        Self::build(false)
    }

    /// The process's watchdog; its thread starts on first registration.
    pub fn global() -> &'static Arc<Watchdog> {
        static GLOBAL: OnceLock<Arc<Watchdog>> = OnceLock::new();
        GLOBAL.get_or_init(Watchdog::new)
    }

    fn lock(&self) -> MutexGuard<'_, WatchState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether deadlines are being watched. A host must refuse (answer
    /// `Failed`) a request that needs a deadline while this is `false`:
    /// failing closed beats an unbounded read.
    pub fn is_running(&self) -> bool {
        self.lock().running
    }

    /// Adds a host, held weakly, and starts the thread if it is not running.
    /// Returns [`Watchdog::is_running`]: `false` when the thread could not be
    /// started (the next registration tries again).
    pub fn register(self: &Arc<Self>, host: Weak<dyn Pollable>) -> bool {
        self.lock().hosts.push(host);
        let running = self.ensure_running();
        self.wake();
        running
    }

    /// Starts the polling thread unless one runs. A failed spawn leaves
    /// `running` false, so the next call retries.
    pub fn ensure_running(self: &Arc<Self>) -> bool {
        let mut st = self.lock();
        if st.running || !self.autostart {
            return st.running;
        }
        let injected = self
            .fail_spawns
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .is_ok();
        let weak = Arc::downgrade(self);
        let spawned = if injected {
            Err(std::io::Error::other("injected spawn failure"))
        } else {
            std::thread::Builder::new()
                .name("kitty-watchdog".into())
                .spawn(move || Self::run(&weak))
        };
        match spawned {
            Ok(_) => st.running = true,
            Err(e) => log::error!("kitty watchdog thread did not start: {e}"),
        }
        st.running
    }

    /// Tells the thread a request was taken on. The caller must have counted
    /// the request in its `outstanding()` first.
    pub fn wake(&self) {
        self.lock().pending = true;
        self.cv.notify_all();
    }

    /// Polls every live host once and drops the dead ones. The thread's body,
    /// and what tests call with an injected clock.
    pub fn poll_all(&self, now: Instant) {
        let hosts = self.live_hosts();
        for h in hosts {
            h.poll(now);
        }
    }

    fn live_hosts(&self) -> Vec<Arc<dyn Pollable>> {
        let mut st = self.lock();
        st.hosts.retain(|h| h.strong_count() > 0);
        st.hosts.iter().filter_map(Weak::upgrade).collect()
    }

    /// Requests outstanding over all hosts.
    pub fn outstanding(&self) -> usize {
        self.live_hosts().iter().map(|h| h.outstanding()).sum()
    }

    /// Test seam: `hook` runs on the thread between its "anything
    /// outstanding?" check and its wait, the window a lost wake-up needs.
    #[doc(hidden)]
    pub fn pause_between_check_and_wait(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        *self.pause.lock().unwrap_or_else(|p| p.into_inner()) = Some(hook);
    }

    /// Test seam: forgets a wake that already landed, so a paused thread
    /// is in the "saw nothing, nothing pending" state the race needs.
    #[doc(hidden)]
    pub fn clear_pending(&self) {
        self.lock().pending = false;
    }

    /// Test seam: the next `n` thread spawns fail.
    #[doc(hidden)]
    pub fn fail_next_spawns(&self, n: usize) {
        self.fail_spawns.store(n, Ordering::Relaxed);
    }

    fn run(weak: &Weak<Watchdog>) {
        let _guard = RunGuard(weak.clone());
        loop {
            let Some(me) = weak.upgrade() else { return };
            // Look first, outside the lock (hosts' counters are atomics): a
            // request counted before its `wake` is seen here or by `pending`.
            me.lock().pending = false;
            let busy = me.outstanding() > 0;
            let hook = me.pause.lock().unwrap_or_else(|p| p.into_inner()).clone();
            if let Some(hook) = hook {
                hook();
            }
            {
                let st = me.lock();
                if !st.pending {
                    let nap = if busy {
                        WATCHDOG_PERIOD
                    } else {
                        Duration::from_secs(3600)
                    };
                    drop(me.cv.wait_timeout(st, nap));
                }
            }
            me.poll_all(Instant::now());
        }
    }
}
