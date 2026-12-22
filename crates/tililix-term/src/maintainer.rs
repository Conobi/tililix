//! The per-pane search maintainer: one thread, alive as long as the pane,
//! that keeps a compressed copy of the pane's text as logical lines and
//! answers needles from it.
//!
//! The thread blocks on its command channel while idle. A *turn* takes the
//! terminal lock for at most [`WORKER_TURN_BUDGET`], reads what the copy is
//! missing in slices, and releases it; sealing, compressing, matching and
//! posting happen with no lock held. A scan of the copy runs in steps of a
//! couple of milliseconds, and a due turn runs between two steps, so a long
//! scan never starves the copy. Events go to the caller's `post` closure on
//! the maintainer thread, never under the terminal lock. Neither the needle
//! nor the text is ever logged.
//!
//! A panic restarts the maintainer once with an empty copy; a second one
//! disables search for the pane ([`Why::MaintainerDisabled`]).

mod permits;
mod reading;
mod run;
mod search;
mod source;
mod trim;
mod turn;

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use parking_lot::Mutex;
use tililix_core::search::matcher::STEP_BYTES;
use tililix_core::search::matches::MatchSet;
use tililix_core::search::progress::{Progress, Why};
use tililix_core::search::schedule::REFRESH_PERIOD;

pub use permits::{Permit, Permits};
use run::Run;

/// What the main thread tells the maintainer. Its `Debug` never shows a
/// needle.
pub enum Command {
    /// New output arrived. Cheap: pokes merge, and a hidden pane's are
    /// spaced by the maintainer itself.
    Output,
    /// A new needle (lowercase, normalised; empty means no search) and the
    /// generation [`Maintainer::set_needle`] gave it.
    Needle { generation: u64, needle: Vec<u8> },
    /// The find card closed: the match set is dropped, the copy is not.
    CardClosed,
    /// Stop and exit.
    Stop,
    /// Tests: reach into the thread.
    #[cfg(feature = "test-hooks")]
    Hook(Hook),
}

impl std::fmt::Debug for Command {
    /// Shows a needle's length only: it is the user's query.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Output => f.write_str("Output"),
            Self::Needle { generation, needle } => write!(
                f,
                "Needle {{ generation: {generation}, needle: {} bytes }}",
                needle.len()
            ),
            Self::CardClosed => f.write_str("CardClosed"),
            Self::Stop => f.write_str("Stop"),
            #[cfg(feature = "test-hooks")]
            Self::Hook(_) => f.write_str("Hook"),
        }
    }
}

/// Test-only reach into the maintainer thread.
#[cfg(feature = "test-hooks")]
pub enum Hook {
    /// Panics the thread.
    Panic,
    /// Breaks the compressed frame of sealed chunk `i` (see
    /// `Store::corrupt_frame`); the reply says whether it existed.
    CorruptChunk(usize, Sender<bool>),
    /// Sends what the copy holds, as of between two turns.
    Dump(Sender<CopyDump>),
}

/// What the copy holds, for tests.
#[cfg(feature = "test-hooks")]
#[derive(Debug, Clone)]
pub struct CopyDump {
    pub coverage: tililix_core::search::store::Coverage,
    pub gap: Option<std::ops::Range<u64>>,
    /// The text of the newest part's lines (lowercase, a `\n` after each).
    pub text: Vec<u8>,
    pub tail_first_line: u64,
    pub tail: Vec<u8>,
    pub chunks: usize,
}

/// One answer to the pane: plain data, `Send`, newest of each kind wins.
#[derive(Debug, Clone)]
pub enum Event {
    /// The matches, at most every [`REFRESH_PERIOD`].
    Matches(MatchesUpdate),
    /// Scrollbar mark rows, once the search is complete and still.
    Marks(MarksUpdate),
    /// Where the build of the answer stands (the spinner).
    Progress(ProgressUpdate),
}

/// The match set of the needle with the given generation.
#[derive(Debug, Clone)]
pub struct MatchesUpdate {
    /// The needle answered (0 before any needle).
    pub generation: u64,
    /// Immutable: line ids and byte offsets only, so a resize leaves it valid.
    pub matches: Arc<MatchSet>,
    /// Feeds the terminal had taken when the tail's text was read: the tail
    /// matches describe the screen only while a snapshot has this count.
    pub content: u64,
    /// The screen `matches` belongs to: the primary screen's copy, or, while
    /// the alternate screen is up, the match set of its rows. Keys of the
    /// alternate screen are `line`: first screen row of the logical line
    /// (soft-wrapped rows joined), `byte`: offset in that joined text.
    pub screen: tililix_engine::storage::ScreenKey,
}

/// Absolute rows of the lines holding a match, ascending.
#[derive(Debug, Clone)]
pub struct MarksUpdate {
    pub generation: u64,
    pub rows: Arc<[u64]>,
    /// Matches the rows were computed for.
    pub matches: usize,
    /// The pane width the rows were counted at: a different width means the rows may have
    /// moved; a prune does not move them (rows are absolute).
    pub layout_generation: u64,
    /// The first line of the history snapshot the rows count from: rows of another base
    /// belong to a history that was pruned since.
    pub base: u64,
}

/// What the spinner says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProgressUpdate {
    pub generation: u64,
    pub state: Progress,
}

/// Counters for tests and measurements. Without the `test-hooks` feature
/// only `turns`, `lines_read`, `overlong_turns`, `longest_turn_us`,
/// `copy_bytes`, `chunks` and `panics` are kept; the rest stay zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Lock turns taken (terminal-lock holds of the maintainer).
    pub turns: u64,
    /// History probes, one per turn.
    pub probes: u64,
    /// Lines read from the terminal for the copy (re-reads included).
    pub lines_read: u64,
    /// Turns that used more than 3x the budget of CPU under the lock. CPU
    /// time of the maintainer thread, so run-queue wait on a loaded machine
    /// is not counted.
    pub overlong_turns: u64,
    /// Longest lock hold in wall-clock microseconds, run-queue wait included.
    pub longest_turn_us: u64,
    /// Longest CPU time under the lock, in microseconds.
    pub longest_turn_cpu_us: u64,
    /// Bytes the tail's reads wrote (what they cost under the lock).
    pub tail_bytes_read: u64,
    /// Most bytes the backward fill held in one block before storing it.
    pub fill_block_peak: u64,
    pub scan_steps: u64,
    pub scans_started: u64,
    /// Chunks re-read from the terminal after a decode failure.
    pub rereads: u64,
    /// Cut-backs of the copy that thaw notices asked for.
    pub cut_backs: u64,
    pub clears: u64,
    /// Bytes the copy counts against its ceiling.
    pub copy_bytes: u64,
    pub chunks: u64,
    /// Times the thread panicked and was restarted or disabled.
    pub panics: u64,
}

/// Tunables; the defaults are the production values. Tests shorten the
/// timers and slow the scan down.
#[derive(Clone)]
pub struct Config {
    /// The copy's ceiling; `None` is a quarter of the terminal's history cap.
    pub ceiling_bytes: Option<usize>,
    /// Least time between two posts of matches.
    pub post_period: Duration,
    /// How long the match count must hold still before marks are computed.
    pub marks_stable: Duration,
    /// Least time between two marks passes.
    pub marks_interval: Duration,
    /// Least time between two turns of a hidden pane's pokes.
    pub hidden_period: Duration,
    /// Wall-clock time a lock turn may run before it stops and leaves the
    /// rest to a follow-up turn. Tests raise it so a loaded machine cannot
    /// cut a turn short and add one.
    pub turn_budget: Duration,
    /// Most bytes one line keeps; a longer line is cut and the search cannot
    /// complete. Tests lower it.
    pub max_line_bytes: usize,
    /// Decoded bytes one scan step covers.
    pub scan_step_bytes: usize,
    /// Most bytes of new text an edit may splice in; a bigger rewrite
    /// rebuilds the copy. Tests lower it.
    pub max_edit_bytes: usize,
    /// The permits catch-ups draw on; the process-wide ones by default.
    pub permits: Arc<Permits>,
    /// Tests: runs on the maintainer thread after each lock turn, with the
    /// lock released and the number of turns taken so far.
    #[cfg(feature = "test-hooks")]
    pub after_turn: Option<TurnHook>,
    /// Tests: runs on the maintainer thread after each scan step, with the
    /// counters so far; a test acts inside a scan by blocking here.
    #[cfg(feature = "test-hooks")]
    pub after_step: Option<StepHook>,
    /// Tests: virtual nanoseconds that stand in for the wall clock when the
    /// maintainer spaces a hidden pane's turns. A turn held back by the
    /// period waits for a command after the clock moved, not for real time.
    #[cfg(feature = "test-hooks")]
    pub clock: Option<Arc<AtomicU64>>,
}

/// A test callback run between two scan steps.
#[cfg(feature = "test-hooks")]
pub type StepHook = Arc<dyn Fn(Stats) + Send + Sync>;

/// A test callback run between two lock turns.
#[cfg(feature = "test-hooks")]
pub type TurnHook = Arc<dyn Fn(u64) + Send + Sync>;

impl Default for Config {
    fn default() -> Self {
        Config {
            ceiling_bytes: None,
            post_period: REFRESH_PERIOD,
            marks_stable: tililix_core::search::schedule::MARKS_STABLE,
            marks_interval: tililix_core::search::schedule::MARKS_INTERVAL,
            hidden_period: tililix_core::search::schedule::HIDDEN_POKE_PERIOD,
            turn_budget: tililix_core::search::schedule::WORKER_TURN_BUDGET,
            max_line_bytes: reading::MAX_LINE_BYTES,
            scan_step_bytes: STEP_BYTES,
            max_edit_bytes: reading::MAX_EDIT_BYTES,
            permits: Permits::shared(),
            #[cfg(feature = "test-hooks")]
            after_turn: None,
            #[cfg(feature = "test-hooks")]
            after_step: None,
            #[cfg(feature = "test-hooks")]
            clock: None,
        }
    }
}

/// The handle a pane keeps. Dropping it stops and joins the thread.
pub struct Maintainer {
    thread: Option<JoinHandle<()>>,
    commands: Sender<Command>,
    generation: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    visible: Arc<AtomicBool>,
    status: Arc<Status>,
}

/// What the thread shares with its handle.
pub(crate) struct Status {
    /// Commands sent and not yet handled.
    pending: AtomicU64,
    /// Work is due or running: a turn, a scan, a post, a marks pass.
    busy: AtomicBool,
    disabled: AtomicBool,
    stats: Mutex<Stats>,
}

impl Status {
    fn new() -> Self {
        Status {
            pending: AtomicU64::new(0),
            busy: AtomicBool::new(true),
            disabled: AtomicBool::new(false),
            stats: Mutex::new(Stats::default()),
        }
    }
}

/// Everything the thread owns that survives a restart.
pub(crate) struct Ctx {
    shared: Arc<crate::shared::TerminalShared>,
    post: Box<dyn Fn(Event) + Send>,
    commands: Receiver<Command>,
    generation: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    visible: Arc<AtomicBool>,
    status: Arc<Status>,
    cfg: Config,
    /// Commands folded in by the current iteration; subtracted from
    /// `Status::pending` once its effects are published, so `settled` never
    /// sees a gap between a command and its work.
    handled: AtomicU64,
    /// The newest needle, kept so a restarted maintainer answers it again.
    last_needle: Mutex<Option<(u64, Vec<u8>)>>,
}

impl Maintainer {
    /// Spawns the thread with the default [`Config`]. `post` runs on the
    /// maintainer thread, never with the terminal lock held.
    pub fn spawn(
        shared: Arc<crate::shared::TerminalShared>,
        post: Box<dyn Fn(Event) + Send>,
    ) -> std::io::Result<Self> {
        Self::spawn_with(shared, post, Config::default())
    }

    /// [`Maintainer::spawn`] with explicit tunables.
    pub fn spawn_with(
        shared: Arc<crate::shared::TerminalShared>,
        post: Box<dyn Fn(Event) + Send>,
        cfg: Config,
    ) -> std::io::Result<Self> {
        let (commands, rx) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let visible = Arc::new(AtomicBool::new(true));
        let status = Arc::new(Status::new());
        let ctx = Ctx {
            shared,
            post,
            commands: rx,
            generation: generation.clone(),
            stop: stop.clone(),
            visible: visible.clone(),
            status: status.clone(),
            cfg,
            handled: AtomicU64::new(0),
            last_needle: Mutex::new(None),
        };
        let thread = std::thread::Builder::new()
            .name("search-maintainer".into())
            .stack_size(256 * 1024)
            .spawn(move || supervise(ctx))?;
        Ok(Self {
            thread: Some(thread),
            commands,
            generation,
            stop,
            visible,
            status,
        })
    }

    /// Queues `cmd`; a maintainer that already exited ignores it.
    pub fn send(&self, cmd: Command) {
        self.status.pending.fetch_add(1, Ordering::AcqRel);
        if self.commands.send(cmd).is_err() {
            self.status.pending.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// New output arrived; see [`Command::Output`].
    pub fn poke(&self) {
        self.send(Command::Output);
    }

    /// Whether the pane is on screen: a hidden pane's pokes are spaced out.
    pub fn set_visible(&self, visible: bool) {
        self.visible.store(visible, Ordering::Release);
    }

    /// What the pane last said with [`Maintainer::set_visible`].
    pub fn is_visible(&self) -> bool {
        self.visible.load(Ordering::Acquire)
    }

    /// Bumps the generation first, so a running scan stops within one step,
    /// then sends the needle; returns its generation.
    pub fn set_needle(&self, needle: Vec<u8>) -> u64 {
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.send(Command::Needle { generation, needle });
        generation
    }

    /// The newest generation handed out.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Counters so far.
    pub fn stats(&self) -> Stats {
        *self.status.stats.lock()
    }

    /// No command waits and no work is due: the copy is current and every
    /// event is posted. A flood in flight is not settled.
    pub fn settled(&self) -> bool {
        self.status.pending.load(Ordering::Acquire) == 0
            && !self.status.busy.load(Ordering::Acquire)
    }

    /// Search was disabled by a second panic.
    pub fn disabled(&self) -> bool {
        self.status.disabled.load(Ordering::Acquire)
    }

    /// Sets stop, sends Stop, joins: at most one lock slice or scan step plus
    /// a parse slice of lock wait. Never call inside a terminal lock hold.
    pub fn stop(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Maintainer {
    fn drop(&mut self) {
        self.halt();
    }
}

impl Ctx {
    /// The commands folded in so far are fully answered.
    pub(crate) fn acknowledge(&self) {
        let handled = self.handled.swap(0, Ordering::AcqRel);
        if handled > 0 {
            self.status.pending.fetch_sub(handled, Ordering::AcqRel);
        }
    }
}

/// Wakes [`wait_until`]: something a test can observe may have changed. A
/// no-op outside the test hooks.
pub(crate) fn changed() {
    #[cfg(feature = "test-hooks")]
    {
        let _ordered = CHANGED.0.lock();
        CHANGED.1.notify_all();
    }
}

#[cfg(feature = "test-hooks")]
static CHANGED: (Mutex<()>, parking_lot::Condvar) = (Mutex::new(()), parking_lot::Condvar::new());

/// Tests: blocks until `cond` holds, sleeping between the maintainers' steps
/// instead of spinning; panics naming `what` after `limit`.
///
/// `cond` runs with a lock held that every maintainer takes to announce a
/// step: it must not wait for one.
#[cfg(feature = "test-hooks")]
pub fn wait_until(what: &str, limit: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + limit;
    let mut held = CHANGED.0.lock();
    while !cond() {
        assert!(
            !CHANGED.1.wait_until(&mut held, deadline).timed_out() || cond(),
            "timed out waiting until {what}"
        );
    }
}

/// The thread body: runs the maintainer, restarts it once after a panic and
/// disables search after a second.
fn supervise(ctx: Ctx) {
    let mut panics = 0u32;
    loop {
        let ended = std::panic::catch_unwind(AssertUnwindSafe(|| Run::new(&ctx).serve()));
        if ended.is_ok() {
            break;
        }
        panics += 1;
        ctx.status.stats.lock().panics += 1;
        ctx.acknowledge();
        changed();
        log::error!("the search maintainer panicked ({panics})");
        if ctx.stop.load(Ordering::Acquire) {
            break;
        }
        if panics >= 2 {
            disabled(&ctx);
            break;
        }
    }
    changed();
}

/// After the second panic: answers every needle and card with "cannot
/// complete" until stopped.
fn disabled(ctx: &Ctx) {
    ctx.status.disabled.store(true, Ordering::Release);
    ctx.status.busy.store(false, Ordering::Release);
    changed();
    let say = |generation: u64| {
        (ctx.post)(Event::Progress(ProgressUpdate {
            generation,
            state: Progress::CannotComplete(Why::MaintainerDisabled),
        }));
        changed();
    };
    let mut generation = ctx.last_needle.lock().as_ref().map_or(0, |(g, _)| *g);
    say(generation);
    while let Ok(cmd) = ctx.commands.recv() {
        ctx.status.pending.fetch_sub(1, Ordering::AcqRel);
        match cmd {
            Command::Stop => break,
            Command::Needle { generation: g, .. } => {
                generation = g;
                say(generation);
            }
            _ => {}
        }
    }
}
