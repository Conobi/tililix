//! The host side of Kitty graphics and clipboard requests for one pane.
//!
//! The engine suspends a pane's feed on a file read or a decode and hands the
//! request here. [`KittyHost`] runs it on a worker (never on the parse thread
//! and never under the terminal lock), watches its deadline, and answers
//! through a [`RequestPort`]. Two process-wide pools serve every pane: a
//! small one for file reads (so a stuck filesystem cannot starve decodes) and
//! a fair-queued one for decodes.

use std::collections::{HashMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use tililix_core::clipboard::ClipboardConfig;
use tililix_engine::clipboard::{ClipboardPolicy, ReadPolicy};
use tililix_engine::effects::{Answer, Request, RequestId};
use tililix_engine::graphics::budget::GraphicsPool;
use tililix_engine::graphics::decode::{self, DecodeAnswer, DecodeError, DecodeJob};
use tililix_engine::graphics::limits::{GraphicsLimits, LimitsError};
use tililix_engine::graphics::request::{FileAnswer, FileMediums, MediumRead};
use tililix_engine::graphics::store::GraphicsConfig;

use crate::fair_queue::{is_large, FairQueue, PaneId};
use crate::medium_file::{
    effective_uid, read_medium, FilePolicy, FileSource, Progress, StdFiles, TempRoots,
};
use crate::supervisor::{Expired, Pollable, Supervisor, Watchdog};

/// Bytes one screen may hold: Ghostty's default image storage.
pub const KITTY_IMAGE_STORAGE_BYTES: u64 = 320_000_000;
/// Bytes every pane together may hold.
pub const KITTY_POOL_BYTES: u64 = 1_000_000_000;

/// Threads that read files; separate from the decoders so four stuck reads
/// cannot starve a decode.
pub const FILE_WORKERS: usize = 4;
/// Most file workers one pane may occupy at once, counting reads whose
/// request already expired or was cancelled but whose thread is still stuck in
/// the filesystem: the rest stay free for other panes.
pub const FILE_WORKERS_PER_PANE: usize = 2;
/// Stack of a decode worker: the PNG decoder is bounded to fit.
pub const DECODE_STACK: usize = 128 * 1024;
/// Least time between two pool-full log lines.
pub const POOL_LOG_PERIOD: Duration = Duration::from_secs(10);

/// Engine policy for a profile's clipboard rules.
///
/// `Allow` and `Ask` both reach the host, whose dialog applies the rule; reads
/// never skip the dialog, so they are `Ask` unless denied outright.
pub fn engine_policy(cfg: &ClipboardConfig) -> ClipboardPolicy {
    ClipboardPolicy {
        write: !cfg.writes_denied(),
        read: if cfg.reads_denied() {
            ReadPolicy::Deny
        } else {
            ReadPolicy::Ask
        },
    }
}

/// The process-wide graphics pool, created on first use.
pub fn process_pool() -> Arc<GraphicsPool> {
    static POOL: OnceLock<Arc<GraphicsPool>> = OnceLock::new();
    Arc::clone(POOL.get_or_init(|| GraphicsPool::new(KITTY_POOL_BYTES)))
}

/// One pane's graphics config on the process pool (`TermConfig.graphics`).
///
/// # Errors
///
/// [`LimitsError`] if the constants disagree with the engine's ceilings.
pub fn graphics_config() -> Result<GraphicsConfig, LimitsError> {
    let limits = GraphicsLimits::default()
        .with_screen_bytes(KITTY_IMAGE_STORAGE_BYTES)
        .with_pool_bytes(KITTY_POOL_BYTES);
    GraphicsConfig::try_new(process_pool(), limits)
}

/// How a worker or the watchdog reaches the pane: the one seam, so no worker
/// ever holds a host lock while taking the terminal lock.
pub trait RequestPort: Send + Sync + 'static {
    /// Answers `id` under the pane lock, drains the effects the answer
    /// produced, flushes replies and wakes the UI. `false`: the id is gone
    /// (a late answer).
    fn answer(&self, id: RequestId, answer: Answer) -> bool;
    /// Cancels `id` the same way.
    fn cancel(&self, id: RequestId);
    /// Flushes queued replies to the PTY; `unlogged` keeps the bytes out of
    /// `TILILIX_PTY_LOG` (clipboard contents).
    fn flush_replies(&self, unlogged: bool);
}

/// Reads one file medium; the production reader is [`SourceReader`], tests
/// substitute their own.
pub trait FileReader: Send + Sync {
    /// Reads `job`, advancing `progress` as bytes arrive.
    fn read(&self, job: MediumRead, progress: &Progress) -> FileAnswer;
}

/// [`read_medium`] over a [`FileSource`] with the host's policy and user.
pub struct SourceReader<S> {
    src: S,
    policy: FilePolicy,
    euid: u32,
}

impl<S> SourceReader<S> {
    /// A reader over `src`.
    pub fn new(src: S, policy: FilePolicy, euid: u32) -> Self {
        Self { src, policy, euid }
    }
}

impl<S: FileSource + Send + Sync> FileReader for SourceReader<S> {
    fn read(&self, job: MediumRead, progress: &Progress) -> FileAnswer {
        read_medium(job, &self.policy, self.euid, &self.src, progress)
    }
}

/// The production reader: the real filesystem, `$TMPDIR` read now.
pub fn std_reader() -> Arc<dyn FileReader> {
    Arc::new(SourceReader::new(
        StdFiles,
        FilePolicy::new(TempRoots::from_env()),
        effective_uid(),
    ))
}

/// Runs a decode job; `decode::run` in production.
pub type Decoder = dyn Fn(DecodeJob) -> DecodeAnswer + Send + Sync;
/// Reads the mediums gate when a file request is served.
pub type Gate = dyn Fn() -> FileMediums + Send + Sync;

type Task = Box<dyn FnOnce() + Send>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

// ---------------------------------------------------------------------------
// Pools
// ---------------------------------------------------------------------------

struct FileTask {
    pane: PaneId,
    id: RequestId,
    run: Task,
}

#[derive(Default)]
struct FileState {
    queue: VecDeque<FileTask>,
    /// Workers each pane occupies, stuck ones included.
    running: HashMap<PaneId, usize>,
    closed: bool,
}

struct FileQueue {
    state: Mutex<FileState>,
    cv: Condvar,
}

/// Tasks for one thread that does no filesystem I/O.
struct LightQueue {
    state: Mutex<(VecDeque<Task>, bool)>,
    cv: Condvar,
}

struct DecodeState {
    queue: FairQueue,
    tasks: HashMap<PaneId, Task>,
    closed: bool,
}

struct DecodeShared {
    state: Mutex<DecodeState>,
    cv: Condvar,
}

/// A decode for this pane is already queued (the engine allows one).
#[derive(Debug, PartialEq, Eq)]
pub struct DecodeBusy;

/// The worker threads every pane shares: [`FILE_WORKERS`] file readers and a
/// fair-queued decode pool. Dropping it stops the threads once idle.
pub struct Pools {
    files: Arc<FileQueue>,
    light: Arc<LightQueue>,
    decodes: Arc<DecodeShared>,
}

impl Pools {
    /// Starts the threads: `decode_workers` decoders (at least one).
    pub fn new(decode_workers: usize) -> Arc<Self> {
        let files = Arc::new(FileQueue {
            state: Mutex::new(FileState::default()),
            cv: Condvar::new(),
        });
        for n in 0..FILE_WORKERS {
            let q = Arc::clone(&files);
            spawn_worker(format!("kitty-file-{n}"), None, move || file_worker(&q));
        }
        let light = Arc::new(LightQueue {
            state: Mutex::new((VecDeque::new(), false)),
            cv: Condvar::new(),
        });
        let l = Arc::clone(&light);
        spawn_worker("kitty-light".to_owned(), None, move || light_worker(&l));
        let workers = decode_workers.max(1);
        let decodes = Arc::new(DecodeShared {
            state: Mutex::new(DecodeState {
                queue: FairQueue::new(workers),
                tasks: HashMap::new(),
                closed: false,
            }),
            cv: Condvar::new(),
        });
        for n in 0..workers {
            let d = Arc::clone(&decodes);
            spawn_worker(format!("kitty-decode-{n}"), Some(DECODE_STACK), move || {
                decode_worker(&d)
            });
        }
        Arc::new(Self {
            files,
            light,
            decodes,
        })
    }

    /// The process's pools, sized `max(1, min(4, cores - 1))` for decoding.
    pub fn shared() -> &'static Arc<Pools> {
        static SHARED: OnceLock<Arc<Pools>> = OnceLock::new();
        SHARED.get_or_init(|| {
            let cores = std::thread::available_parallelism().map_or(1, usize::from);
            Pools::new(cores.saturating_sub(1).clamp(1, 4))
        })
    }

    /// Queues a file read, keyed so a cancel can withdraw it. `alive` is
    /// checked under the queue's lock: a request cancelled after the caller's
    /// last look is dropped here instead of being queued behind stuck reads
    /// holding its lease (a cancel takes its table entry before it asks the
    /// queue to forget the task, so one of the two always sees the other).
    fn run_file(&self, pane: PaneId, id: RequestId, run: Task, alive: impl FnOnce() -> bool) {
        let mut st = lock(&self.files.state);
        if !alive() {
            return;
        }
        st.queue.push_back(FileTask { pane, id, run });
        drop(st);
        self.files.cv.notify_one();
    }

    /// Withdraws a queued file read (dropping it releases its lease at once);
    /// `false` when it already runs or is gone.
    fn remove_file(&self, pane: PaneId, id: RequestId) -> bool {
        let mut st = lock(&self.files.state);
        let before = st.queue.len();
        st.queue.retain(|t| !(t.pane == pane && t.id == id));
        st.queue.len() != before
    }

    /// Runs `task` on the thread that does no filesystem I/O: gate checks and
    /// refusals, which must never wait behind a stuck read.
    fn run_light(&self, task: Task) {
        lock(&self.light.state).0.push_back(task);
        self.light.cv.notify_one();
    }

    fn submit_decode(&self, pane: PaneId, large: bool, task: Task) -> Result<(), DecodeBusy> {
        let mut st = lock(&self.decodes.state);
        st.queue.push(pane, large).map_err(|_| DecodeBusy)?;
        st.tasks.insert(pane, task);
        drop(st);
        self.decodes.cv.notify_one();
        Ok(())
    }

    fn remove_decode(&self, pane: PaneId) {
        let mut st = lock(&self.decodes.state);
        if st.queue.remove(pane) {
            st.tasks.remove(&pane);
        }
    }

    fn forget_pane(&self, pane: PaneId) {
        let mut st = lock(&self.decodes.state);
        st.queue.forget(pane);
        st.tasks.remove(&pane);
        drop(st);
        lock(&self.files.state).queue.retain(|t| t.pane != pane);
    }
}

impl Drop for Pools {
    fn drop(&mut self) {
        lock(&self.files.state).closed = true;
        self.files.cv.notify_all();
        lock(&self.light.state).1 = true;
        self.light.cv.notify_all();
        lock(&self.decodes.state).closed = true;
        self.decodes.cv.notify_all();
    }
}

fn spawn_worker(name: String, stack: Option<usize>, body: impl FnOnce() + Send + 'static) {
    let mut builder = std::thread::Builder::new().name(name.clone());
    if let Some(stack) = stack {
        builder = builder.stack_size(stack);
    }
    if let Err(e) = builder.spawn(body) {
        log::error!("kitty worker {name} did not start: {e}");
    }
}

fn file_worker(q: &FileQueue) {
    loop {
        let task = {
            let mut st = lock(&q.state);
            loop {
                // The oldest task whose pane has a worker to spare.
                let eligible = st.queue.iter().position(|t| {
                    st.running.get(&t.pane).copied().unwrap_or(0) < FILE_WORKERS_PER_PANE
                });
                if let Some(t) = eligible.and_then(|n| st.queue.remove(n)) {
                    *st.running.entry(t.pane).or_default() += 1;
                    break t;
                }
                if st.closed {
                    return;
                }
                st = q.cv.wait(st).unwrap_or_else(|p| p.into_inner());
            }
        };
        let pane = task.pane;
        (task.run)();
        let mut st = lock(&q.state);
        if let Some(n) = st.running.get_mut(&pane) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                st.running.remove(&pane);
            }
        }
        drop(st);
        // A freed slot may let another of the pane's tasks start.
        q.cv.notify_all();
    }
}

fn light_worker(q: &LightQueue) {
    loop {
        let task = {
            let mut st = lock(&q.state);
            loop {
                if let Some(t) = st.0.pop_front() {
                    break t;
                }
                if st.1 {
                    return;
                }
                st = q.cv.wait(st).unwrap_or_else(|p| p.into_inner());
            }
        };
        task();
    }
}

fn decode_worker(d: &DecodeShared) {
    if let Err(e) = tililix_pty::sched::lower_thread_priority() {
        log::debug!("kitty decode worker keeps its priority: {e}");
    }
    loop {
        let (picked, task) = {
            let mut st = lock(&d.state);
            loop {
                if st.closed {
                    return;
                }
                if let Some(p) = st.queue.pick() {
                    if let Some(t) = st.tasks.remove(&p.pane) {
                        break (p, t);
                    }
                    // A cancel removed the task but not the pick: give the slot back.
                    st.queue.finished(p.pane, Duration::ZERO, p.large);
                    continue;
                }
                st = d.cv.wait(st).unwrap_or_else(|p| p.into_inner());
            }
        };
        let start = tililix_pty::sched::thread_cpu_time();
        task();
        let cpu = tililix_pty::sched::thread_cpu_time().saturating_sub(start);
        lock(&d.state)
            .queue
            .finished(picked.pane, cpu, picked.large);
        // A freed large lane may let a waiting job start.
        d.cv.notify_all();
    }
}

// ---------------------------------------------------------------------------
// Pool log
// ---------------------------------------------------------------------------

/// Turns the pool's counters into at most one log line per period, and one
/// error line ever, however fast a program makes the pool refuse.
#[derive(Debug, Default)]
pub struct PoolLog {
    reported: u64,
    last: Option<Instant>,
    errored: bool,
}

impl PoolLog {
    /// A line when images were refused since the last one and the period has passed.
    pub fn note(&mut self, refusals: u64, now: Instant) -> Option<String> {
        let delta = refusals.checked_sub(self.reported).filter(|d| *d > 0)?;
        if let Some(last) = self.last {
            if now.saturating_duration_since(last) < POOL_LOG_PERIOD {
                return None;
            }
        }
        self.reported = refusals;
        self.last = Some(now);
        Some(format!("kitty pool full: {delta} images refused"))
    }

    /// The one-shot line for a nonzero accounting-error count.
    pub fn note_errors(&mut self, errors: u64) -> Option<String> {
        (errors > 0 && !std::mem::replace(&mut self.errored, true))
            .then(|| format!("kitty pool accounting error ({errors} so far); please report"))
    }
}

// ---------------------------------------------------------------------------
// The host
// ---------------------------------------------------------------------------

struct Job {
    kind: Expired,
    cancel: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Default)]
struct Table {
    jobs: HashMap<RequestId, Job>,
    deadlines: Supervisor,
}

/// Everything a [`KittyHost`] is made of; tests replace the parts.
pub struct HostParts {
    /// The pane.
    pub port: Arc<dyn RequestPort>,
    /// The mediums gate, read when a file request is served.
    pub gate: Arc<Gate>,
    /// Serves file reads.
    pub reader: Arc<dyn FileReader>,
    /// Serves decodes.
    pub decoder: Arc<Decoder>,
    /// The worker pools.
    pub pools: Arc<Pools>,
    /// Polls deadlines.
    pub watchdog: Arc<Watchdog>,
    /// The graphics pool whose refusals are logged.
    pub pool: Arc<GraphicsPool>,
}

struct Inner {
    pane: PaneId,
    port: Arc<dyn RequestPort>,
    gate: Arc<Gate>,
    reader: Arc<dyn FileReader>,
    decoder: Arc<Decoder>,
    pools: Arc<Pools>,
    watchdog: Arc<Watchdog>,
    pool: Arc<GraphicsPool>,
    table: Mutex<Table>,
    /// Mirror of the table's size, read by the watchdog without a lock.
    outstanding: AtomicUsize,
    log: Mutex<PoolLog>,
}

/// One pane's server of Kitty requests.
///
/// `dispatch` only queues: it runs on the parse thread under the terminal
/// lock and so must never answer synchronously. Lock order is the terminal
/// lock, then briefly this host's table; a worker answers with no host lock
/// held.
pub struct KittyHost {
    inner: Arc<Inner>,
}

fn next_pane_id() -> PaneId {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl KittyHost {
    /// A host on the process pools and watchdog, reading files from the real
    /// filesystem. `gate` is the pane's current mediums decision.
    pub fn new(port: Arc<dyn RequestPort>, gate: Arc<Gate>) -> Self {
        Self::from_parts(HostParts {
            port,
            gate,
            reader: std_reader(),
            decoder: Arc::new(decode::run),
            pools: Arc::clone(Pools::shared()),
            watchdog: Arc::clone(Watchdog::global()),
            pool: process_pool(),
        })
    }

    /// A host from explicit parts, registered with the parts' watchdog.
    pub fn from_parts(parts: HostParts) -> Self {
        let inner = Arc::new(Inner {
            pane: next_pane_id(),
            port: parts.port,
            gate: parts.gate,
            reader: parts.reader,
            decoder: parts.decoder,
            pools: parts.pools,
            watchdog: parts.watchdog,
            pool: parts.pool,
            table: Mutex::new(Table::default()),
            outstanding: AtomicUsize::new(0),
            log: Mutex::new(PoolLog::default()),
        });
        let weak: Weak<dyn Pollable> = Arc::downgrade(&(Arc::clone(&inner) as Arc<dyn Pollable>));
        inner.watchdog.register(weak);
        Self { inner }
    }

    /// Serves a suspending request: a file read goes to the file pool, a
    /// decode to the fair queue. A clipboard read is the dialog's, not this
    /// host's. Never answers on the calling thread.
    pub fn dispatch(&self, id: RequestId, request: Request) {
        self.inner.log_pool(Instant::now());
        match request {
            Request::ReadFile(job) => self.inner.dispatch_file(id, job),
            Request::Decode(job) => self.inner.dispatch_decode(id, job),
            Request::ClipboardRead { .. } => {
                log::warn!("a clipboard read reached the Kitty host: ignored");
            }
        }
    }

    /// The engine cancelled `id` (resize, reset): its worker's result is
    /// discarded and a queued decode is withdrawn.
    pub fn cancelled(&self, id: RequestId) {
        self.inner.cancelled(id);
    }

    /// Expires deadlines at `now` and answers what expired `Failed`. The
    /// watchdog calls it; tests call it with their own clock.
    pub fn poll(&self, now: Instant) {
        Pollable::poll(&*self.inner, now);
    }

    /// Requests being served.
    pub fn outstanding(&self) -> usize {
        self.inner.outstanding.load(Ordering::Relaxed)
    }
}

impl Drop for KittyHost {
    fn drop(&mut self) {
        // Workers still holding the host keep it alive, so empty the table
        // (jobs and deadlines) now rather than when the last of them ends.
        let table = std::mem::take(&mut *lock(&self.inner.table));
        for (_, job) in table.jobs {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.inner.outstanding.store(0, Ordering::Relaxed);
        self.inner.pools.forget_pane(self.inner.pane);
    }
}

fn failed_file() -> Answer {
    Answer::File(FileAnswer::Failed)
}

impl Inner {
    fn log_pool(&self, now: Instant) {
        let mut log = lock(&self.log);
        if let Some(line) = log.note(self.pool.refusals(), now) {
            log::warn!("{line}");
        }
        if let Some(line) = log.note_errors(self.pool.accounting_errors()) {
            log::error!("{line}");
        }
    }

    /// Starts watching `id`; the caller has checked the watchdog runs.
    fn register(&self, id: RequestId, job: Job, watch: impl FnOnce(&mut Supervisor, Instant)) {
        let mut t = lock(&self.table);
        watch(&mut t.deadlines, Instant::now());
        t.jobs.insert(id, job);
        drop(t);
        self.outstanding.fetch_add(1, Ordering::Relaxed);
        self.watchdog.wake();
    }

    /// Removes `id`; `false` when it was already cancelled or expired.
    fn take(&self, id: RequestId) -> Option<Job> {
        let mut t = lock(&self.table);
        let job = t.jobs.remove(&id)?;
        t.deadlines.unwatch(id);
        drop(t);
        self.outstanding.fetch_sub(1, Ordering::Relaxed);
        Some(job)
    }

    /// Answers `id` unless it was cancelled or expired meanwhile; the late
    /// answer is dropped here, which releases its leases.
    fn finish(&self, id: RequestId, answer: Answer) {
        if self.take(id).is_some() {
            self.port.answer(id, answer);
        }
    }

    /// Refuses a request from the light thread: never the caller's (which
    /// holds the terminal lock `answer` takes) and never a file worker (which
    /// may be stuck in the filesystem).
    fn refuse(self: &Arc<Self>, id: RequestId, answer: Answer) {
        let me = Arc::clone(self);
        self.pools.run_light(Box::new(move || {
            me.port.answer(id, answer);
        }));
    }

    fn dispatch_file(self: &Arc<Self>, id: RequestId, job: MediumRead) {
        if !self.watchdog.is_running() {
            // No deadline can be enforced: fail closed rather than read unbounded.
            drop(job);
            return self.refuse(id, failed_file());
        }
        let progress = Arc::new(Progress::new());
        let cancel = Arc::clone(&job.cancel);
        let (c, p) = (Arc::clone(&cancel), Arc::clone(&progress));
        self.register(
            id,
            Job {
                kind: Expired::File,
                cancel,
            },
            |sup, now| sup.watch_file(id, now, c, p),
        );
        let me = Arc::clone(self);
        // Step one runs on the light thread: the gate (a `/proc` scan) and the
        // cancel check, so a refusal never waits behind a stuck read.
        self.pools.run_light(Box::new(move || {
            if job.cancel.load(Ordering::Relaxed) {
                return;
            }
            // Read the gate now: the foreground may have turned remote since
            // the last change event.
            if (me.gate)() == FileMediums::Off {
                drop(job);
                return me.finish(id, Answer::File(FileAnswer::Failed));
            }
            let pane = me.pane;
            let next = Arc::clone(&me);
            let alive = Arc::clone(&me);
            me.pools.run_file(
                pane,
                id,
                Box::new(move || {
                    // Cancelled or expired while queued behind other reads.
                    if job.cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let reader = Arc::clone(&next.reader);
                    let answer = catch_unwind(AssertUnwindSafe(|| reader.read(job, &progress)))
                        .unwrap_or(FileAnswer::Failed);
                    next.finish(id, Answer::File(answer));
                }),
                move || lock(&alive.table).jobs.contains_key(&id),
            );
        }));
    }

    fn dispatch_decode(self: &Arc<Self>, id: RequestId, job: DecodeJob) {
        if !self.watchdog.is_running() {
            drop(job);
            return self.refuse(
                id,
                Answer::Decode(DecodeAnswer::Failed(DecodeError::Internal)),
            );
        }
        let large = is_large(job.output_lease.bytes());
        let cancel = Arc::clone(&job.cancel);
        let c = Arc::clone(&cancel);
        self.register(
            id,
            Job {
                kind: Expired::Decode,
                cancel,
            },
            |sup, now| {
                sup.watch_decode(id, now, c);
            },
        );
        let me = Arc::clone(self);
        let task: Task = Box::new(move || {
            let decoder = Arc::clone(&me.decoder);
            let answer = catch_unwind(AssertUnwindSafe(|| decoder(job)))
                .unwrap_or(DecodeAnswer::Failed(DecodeError::Internal));
            me.finish(id, Answer::Decode(answer));
        });
        if self.pools.submit_decode(self.pane, large, task).is_err() {
            // The engine allows one decode per pane; a second is a bug upstream.
            log::error!("a second Kitty decode for one pane: refused");
            if self.take(id).is_some() {
                self.refuse(
                    id,
                    Answer::Decode(DecodeAnswer::Failed(DecodeError::Internal)),
                );
            }
        }
    }

    fn cancelled(&self, id: RequestId) {
        if let Some(job) = self.take(id) {
            job.cancel.store(true, Ordering::Relaxed);
            match job.kind {
                Expired::Decode => self.pools.remove_decode(self.pane),
                Expired::File => {
                    self.pools.remove_file(self.pane, id);
                }
            }
        }
    }
}

impl Pollable for Inner {
    fn poll(&self, now: Instant) {
        let expired = lock(&self.table).deadlines.poll(now);
        for (id, kind) in expired {
            // The supervisor set the cancel flag; forget the job so the
            // worker's late result is dropped, then answer for it.
            let mut t = lock(&self.table);
            let was = t.jobs.remove(&id).is_some();
            drop(t);
            if !was {
                continue;
            }
            self.outstanding.fetch_sub(1, Ordering::Relaxed);
            match kind {
                Expired::Decode => self.pools.remove_decode(self.pane),
                Expired::File => {
                    self.pools.remove_file(self.pane, id);
                }
            }
            let answer = match kind {
                Expired::File => failed_file(),
                Expired::Decode => Answer::Decode(DecodeAnswer::Failed(DecodeError::Cancelled)),
            };
            self.port.answer(id, answer);
        }
        self.log_pool(now);
    }

    fn outstanding(&self) -> usize {
        self.outstanding.load(Ordering::Relaxed)
    }
}

// ---------------------------------------------------------------------------
// Test support
// ---------------------------------------------------------------------------

/// A [`RequestPort`] that records what reaches it. For this crate's tests
/// and for other crates' (feature `testing`).
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::Mutex;
    use std::time::Duration;

    use super::{Answer, RequestId, RequestPort};

    /// One call on the port.
    #[derive(Debug)]
    pub enum PortEvent {
        /// `answer`, with the name of the thread that made it.
        Answered {
            /// The request.
            id: RequestId,
            /// The answer.
            answer: Answer,
            /// The calling thread's name.
            thread: Option<String>,
        },
        /// `cancel`.
        Cancelled(RequestId),
        /// `flush_replies`.
        Flushed {
            /// The `unlogged` argument.
            unlogged: bool,
        },
    }

    /// Records every call; `answer` returns `true`.
    pub struct ScriptedPort {
        tx: Mutex<Sender<PortEvent>>,
        rx: Mutex<Receiver<PortEvent>>,
    }

    impl Default for ScriptedPort {
        fn default() -> Self {
            let (tx, rx) = channel();
            Self {
                tx: Mutex::new(tx),
                rx: Mutex::new(rx),
            }
        }
    }

    impl ScriptedPort {
        /// The next call, or `None` after `timeout`.
        pub fn next(&self, timeout: Duration) -> Option<PortEvent> {
            self.rx
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .recv_timeout(timeout)
                .ok()
        }

        fn send(&self, e: PortEvent) {
            let _ = self.tx.lock().unwrap_or_else(|p| p.into_inner()).send(e);
        }
    }

    impl RequestPort for ScriptedPort {
        fn answer(&self, id: RequestId, answer: Answer) -> bool {
            let thread = std::thread::current().name().map(str::to_owned);
            self.send(PortEvent::Answered { id, answer, thread });
            true
        }

        fn cancel(&self, id: RequestId) {
            self.send(PortEvent::Cancelled(id));
        }

        fn flush_replies(&self, unlogged: bool) {
            self.send(PortEvent::Flushed { unlogged });
        }
    }
}
