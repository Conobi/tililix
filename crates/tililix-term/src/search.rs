//! The per-pane search worker: one thread per open find card. It reads the
//! pane's text in short lock turns, matches it with no lock held and hands
//! plain-data results to a callback. The needle and the copy are never logged.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tililix_core::search::index::Index;
use tililix_core::search::matcher::{scan_all, scan_update, Needle, Scan};
use tililix_core::search::matches::{MatchSet, Restart};
use tililix_core::search::schedule::{
    post_wait, FEEDER_BACKOFF, PROGRESS_POST, SLICE_CELLS, WORKER_TURN_BUDGET,
};
use tililix_core::search::sync::{Mirror, Probe, Source, Turn};
use tililix_core::search::HISTORY_CAP;
use tililix_pty::sched::thread_cpu_time;
use tililix_vt::reader::{AnchorMark, RowText};
use tililix_vt::snapshot::ScreenKey;

use crate::shared::{TermGuard, TerminalShared};

/// What the main thread tells a worker. Its `Debug` never shows a needle.
pub enum Command {
    /// A new needle (normalised query bytes; empty = no search) and the
    /// generation [`Worker::set_needle`] gave it.
    Needle { generation: u64, needle: Vec<u8> },
    /// New output arrived (visible panes only).
    Output,
    /// Stop: clear the anchor and exit.
    Stop,
}

impl std::fmt::Debug for Command {
    /// Shows a needle's length only: it is the user's query.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Needle { generation, needle } => {
                write!(
                    f,
                    "Needle {{ generation: {generation}, needle: {} bytes }}",
                    needle.len()
                )
            }
            Self::Output => f.write_str("Output"),
            Self::Stop => f.write_str("Stop"),
        }
    }
}

/// Counters for tests and measurements. Turn times are CPU time of the
/// worker thread while it held the lock.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkerStats {
    pub turns: u64,
    pub rows_read: u64,
    pub longest_turn: Duration,
    pub turn_cpu: Duration,
    /// Turns by CPU time, 100 µs buckets; the last holds ≥ 1.5 ms.
    pub turn_histogram: [u32; 16],
    pub rebuilds: u64,
    pub scans: u64,
    pub largest_chunk: usize,
    /// Bytes the copies hold now (`Index::bytes`, both screens): the
    /// memory bound's witness while the card is open.
    pub copy_bytes: usize,
}

impl WorkerStats {
    fn note_turn(&mut self, cpu: Duration, rows: u64, rebuilt: bool) {
        self.turns += 1;
        self.rows_read += rows;
        self.turn_cpu += cpu;
        self.longest_turn = self.longest_turn.max(cpu);
        let bucket = usize::try_from(cpu.as_micros() / 100)
            .unwrap_or(usize::MAX)
            .min(15);
        self.turn_histogram[bucket] += 1;
        self.rebuilds += u64::from(rebuilt);
    }
}

/// One post to the main thread: plain data, `Send`, newest wins.
#[derive(Debug, Clone)]
pub struct SearchUpdate {
    /// The needle answered (0 before any needle).
    pub generation: u64,
    /// The active screen's matches, an immutable snapshot.
    pub matches: Arc<MatchSet>,
    pub screen: ScreenKey,
    /// The strongest restart of `screen`'s copy since that screen's previous post.
    pub restarted: Option<Restart>,
    pub stats: WorkerStats,
}

/// The worker thread panicked; its results are gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerPanicked;

impl std::fmt::Display for WorkerPanicked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the search worker panicked")
    }
}

impl std::error::Error for WorkerPanicked {}

/// A pane's search thread, alive while its card is open. Dropping it stops
/// and joins it.
pub struct Worker {
    thread: Option<JoinHandle<()>>,
    commands: Sender<Command>,
    generation: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl Worker {
    /// Spawns the thread. `post` is called on the worker thread, never with
    /// the terminal lock held.
    pub fn spawn(
        shared: Arc<TerminalShared>,
        post: Box<dyn Fn(SearchUpdate) + Send>,
    ) -> std::io::Result<Self> {
        let (commands, rx) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let run = Run::new(shared, post, rx, generation.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("tililix-search".into())
            .spawn(move || {
                let _logs = PanicLog;
                run.serve();
            })?;
        Ok(Self {
            thread: Some(thread),
            commands,
            generation,
            stop,
        })
    }

    /// Queues `cmd`; a worker that already exited ignores it.
    pub fn send(&self, cmd: Command) {
        let _ = self.commands.send(cmd);
    }

    /// Bumps the generation first, so a running scan stops within one
    /// window, then sends the needle; returns its generation.
    pub fn set_needle(&self, needle: Vec<u8>) -> u64 {
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.send(Command::Needle { generation, needle });
        generation
    }

    /// The newest generation handed out.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Sets stop, sends Stop, joins: at most one slice or scan window plus a
    /// parse slice of lock wait. Never call inside a terminal lock hold.
    pub fn stop(mut self) -> Result<(), WorkerPanicked> {
        self.halt()
    }

    fn halt(&mut self) -> Result<(), WorkerPanicked> {
        self.stop.store(true, Ordering::Release);
        let _ = self.commands.send(Command::Stop);
        match self.thread.take().map(JoinHandle::join) {
            Some(Err(_)) => Err(WorkerPanicked),
            _ => Ok(()),
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.halt();
    }
}

/// Lives on the worker thread's stack: dropped while unwinding, it logs the
/// panic when it happens rather than at a join that may come much later.
struct PanicLog;

impl Drop for PanicLog {
    fn drop(&mut self) {
        if std::thread::panicking() {
            log::error!("the search worker panicked");
            #[cfg(test)]
            PANICS_LOGGED.fetch_add(1, Ordering::AcqRel);
        }
    }
}

/// Worker panics logged as they happened (tests).
#[cfg(test)]
static PANICS_LOGGED: AtomicU32 = AtomicU32::new(0);

/// A process-unique epoch for a new copy, so a stopping worker never
/// clears another worker's anchor.
fn next_epoch() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The worker's [`Source`]: the locked terminal, the turn's start, and why
/// the turn ended.
struct TermSource<'a> {
    guard: TermGuard<'a>,
    shared: &'a TerminalShared,
    started: Instant,
    feeder_waited: bool,
    /// Tests: every read fails.
    #[cfg(test)]
    fail_reads: bool,
}

impl Source for TermSource<'_> {
    fn probe(&mut self) -> Probe {
        let t = &*self.guard;
        Probe {
            screen: t.active_screen(),
            cols: u16::try_from(t.cols()).unwrap_or(u16::MAX),
            rows: u16::try_from(t.rows()).unwrap_or(u16::MAX),
            scrollback_rows: t.scrollback_rows(),
            anchor: t.row_anchor(),
        }
    }

    fn read(&mut self, rows: Range<u64>, out: &mut RowText) -> Option<Duration> {
        #[cfg(test)]
        if self.fail_reads {
            return None;
        }
        let at = Instant::now();
        match self.guard.read_rows(rows, out) {
            Ok(()) => Some(at.elapsed()),
            Err(e) => {
                log::debug!("search read: {e}");
                None
            }
        }
    }

    fn set_anchor(&mut self, y: u64, mark: AnchorMark) {
        if let Err(e) = self.guard.set_row_anchor(y, mark) {
            log::debug!("search anchor: {e}");
        }
    }

    fn keep_going(&mut self) -> bool {
        if self.guard.contended() {
            self.feeder_waited = self.shared.feeder_waiting();
            return false;
        }
        self.started.elapsed() < WORKER_TURN_BUDGET
    }
}

/// The worker thread's state. Locks only the terminal, and nothing while
/// holding it; `post` runs after the release.
struct Run {
    shared: Arc<TerminalShared>,
    post: Box<dyn Fn(SearchUpdate) + Send>,
    commands: Receiver<Command>,
    generation: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    mirror: Mirror,
    needle: Option<Needle>,
    /// The generation the sets answer.
    answered: u64,
    primary: MatchSet,
    alt: MatchSet,
    screen: ScreenKey,
    /// The strongest restart since each screen's last post, by
    /// [`screen_slot`]: a restart held by the throttle stays with its screen.
    restart: [Option<Restart>; 2],
    stats: WorkerStats,
    /// Output, or a turn that stopped early, waits for a turn.
    poked: bool,
    fill_pending: bool,
    /// A lock turn has run since spawn (on either screen). Until then a
    /// turn is due without a poke; after it, never without one or a fill.
    first_turn_done: bool,
    backoff_until: Option<Instant>,
    /// A failed read was logged; later failures stay quiet.
    read_failure_logged: bool,
    /// Tests: every read fails.
    #[cfg(test)]
    fail_reads: bool,
    last_post: Option<Instant>,
    unposted: bool,
}

impl Run {
    fn new(
        shared: Arc<TerminalShared>,
        post: Box<dyn Fn(SearchUpdate) + Send>,
        commands: Receiver<Command>,
        generation: Arc<AtomicU64>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            shared,
            post,
            commands,
            generation,
            stop,
            mirror: Mirror::new(SLICE_CELLS),
            needle: None,
            answered: 0,
            primary: MatchSet::new(0),
            alt: MatchSet::new(0),
            screen: ScreenKey::Primary,
            restart: [None; 2],
            stats: WorkerStats::default(),
            poked: false,
            fill_pending: false,
            first_turn_done: false,
            backoff_until: None,
            read_failure_logged: false,
            #[cfg(test)]
            fail_reads: false,
            last_post: None,
            unposted: false,
        }
    }

    /// The thread's loop: wait, fold commands, take a turn when one is due,
    /// post when the throttle allows; then clean up.
    fn serve(mut self) {
        while self.gather() {
            if self.turn_due() {
                self.turn();
            }
            self.post_if_due();
        }
        self.finish();
    }

    /// Tests: the loop of [`Run::serve`] for `run`, without the clean-up;
    /// the turns it took.
    #[cfg(test)]
    fn serve_for(mut self, run: Duration) -> u64 {
        let end = Instant::now() + run;
        while Instant::now() < end && self.gather() {
            if self.turn_due() {
                self.turn();
            }
            self.post_if_due();
        }
        self.stats.turns
    }

    /// A lock turn is due: output came, the fill is incomplete, or no turn
    /// ran yet; and no feeder backoff runs. "No turn yet" is a flag, not
    /// "no primary copy": a worker spawned on the alternate screen never
    /// reads the primary screen, and must still go idle after its turn.
    fn turn_due(&self) -> bool {
        (self.poked || self.fill_pending || !self.first_turn_done)
            && self.backoff_until.is_none_or(|t| Instant::now() >= t)
    }

    /// How long to wait for a command: forever when nothing is due.
    fn wait(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut wait = None;
        if self.poked || self.fill_pending || !self.first_turn_done {
            wait = Some(
                self.backoff_until
                    .map_or(Duration::ZERO, |t| t.saturating_duration_since(now)),
            );
        }
        if self.unposted {
            let post = post_wait(self.last_post.map(|t| now - t));
            wait = Some(wait.map_or(post, |w: Duration| w.min(post)));
        }
        wait
    }

    /// Waits for work and folds the queued commands in: the newest needle
    /// wins (and is answered at once), output pokes merge. False on stop.
    fn gather(&mut self) -> bool {
        let first = match self.wait() {
            None => self.commands.recv().ok(),
            Some(timeout) => match self.commands.recv_timeout(timeout) {
                Ok(cmd) => Some(cmd),
                Err(RecvTimeoutError::Timeout) => return !self.stop.load(Ordering::Acquire),
                Err(RecvTimeoutError::Disconnected) => None,
            },
        };
        let Some(first) = first else {
            return false;
        };
        let mut needle = None;
        for cmd in std::iter::once(first).chain(self.commands.try_iter()) {
            match cmd {
                Command::Needle {
                    generation,
                    needle: bytes,
                } => needle = Some((generation, bytes)),
                Command::Output => self.poked = true,
                Command::Stop => return false,
            }
        }
        if self.stop.load(Ordering::Acquire) {
            return false;
        }
        if let Some((generation, bytes)) = needle {
            self.answer(generation, &bytes);
        }
        true
    }

    /// A new needle: matches both copies with no lock (stopping within a
    /// window when a newer generation arrives) and posts at once.
    fn answer(&mut self, generation: u64, bytes: &[u8]) {
        self.answered = generation;
        self.needle = std::str::from_utf8(bytes).ok().and_then(Needle::new);
        self.stats.scans += 1;
        for screen in [ScreenKey::Primary, ScreenKey::Alternate] {
            let Some(index) = self.mirror.index(screen) else {
                continue;
            };
            let set = match screen {
                ScreenKey::Primary => &mut self.primary,
                ScreenKey::Alternate => &mut self.alt,
            };
            let Some(needle) = &self.needle else {
                *set = MatchSet::new(index.epoch());
                continue;
            };
            let live_screen = self.screen;
            let (post, gen_now, stop, stats) =
                (&self.post, &self.generation, &self.stop, self.stats);
            let mut last = Instant::now();
            let mut live = |partial: &MatchSet| {
                if gen_now.load(Ordering::Acquire) != generation || stop.load(Ordering::Acquire) {
                    return false;
                }
                if screen == live_screen && last.elapsed() >= PROGRESS_POST {
                    last = Instant::now();
                    post(SearchUpdate {
                        generation,
                        matches: Arc::new(partial.clone()),
                        screen,
                        restarted: None,
                        stats,
                    });
                }
                true
            };
            if scan_all(index, needle, HISTORY_CAP, &mut live, set) == Scan::Cancelled {
                return;
            }
            set.settle(index, reaches_top(index));
        }
        // Post once the active screen has a copy (the alternate screen's
        // counts too); before the first turn there is nothing to answer from.
        if self.mirror.index(self.screen).is_some() && self.needle.is_some() {
            self.post_now();
        }
    }

    /// One lock turn, then matching with no lock.
    fn turn(&mut self) {
        let cpu = thread_cpu_time();
        let shared = Arc::clone(&self.shared);
        let Some(guard) = shared.lock_as_worker() else {
            log::error!("search worker: the terminal lock was refused");
            self.stop.store(true, Ordering::Release);
            return;
        };
        let mut src = TermSource {
            guard,
            shared: &shared,
            started: Instant::now(),
            feeder_waited: false,
            #[cfg(test)]
            fail_reads: self.fail_reads,
        };
        let turn = self.mirror.turn(&mut src, &mut next_epoch);
        let TermSource {
            guard,
            feeder_waited,
            ..
        } = src;
        guard.release();
        self.first_turn_done = true;
        self.stats.note_turn(
            thread_cpu_time().saturating_sub(cpu),
            turn.rows_read,
            turn.restart.is_some(),
        );
        // A failed read would fail again at once: wait as after a waiting
        // feeder, so an unreadable terminal never spins the worker.
        if turn.read_failed && !self.read_failure_logged {
            log::warn!("search worker: a terminal read failed; retrying every {FEEDER_BACKOFF:?}");
            self.read_failure_logged = true;
        }
        self.backoff_until =
            (feeder_waited || turn.read_failed).then(|| Instant::now() + FEEDER_BACKOFF);
        self.poked = turn.cut_short;
        self.fill_pending = turn.fill_pending;
        self.apply(&turn);
    }

    /// Matches what the turn changed and queues a post.
    fn apply(&mut self, turn: &Turn) {
        self.screen = turn.screen;
        if let Some(r) = turn.restart {
            let held = &mut self.restart[screen_slot(turn.screen)];
            *held = Some(held.map_or(r, |old| old.max(r)));
        }
        let Some(index) = self.mirror.index(turn.screen) else {
            return;
        };
        self.stats.largest_chunk = self.stats.largest_chunk.max(index.largest_chunk());
        self.stats.copy_bytes = [ScreenKey::Primary, ScreenKey::Alternate]
            .into_iter()
            .filter_map(|screen| self.mirror.index(screen))
            .map(Index::bytes)
            .sum();
        let set = match turn.screen {
            ScreenKey::Primary => &mut self.primary,
            ScreenKey::Alternate => &mut self.alt,
        };
        if turn.restart.is_some() || set.epoch() != index.epoch() {
            *set = MatchSet::new(index.epoch());
        }
        if let Some(needle) = &self.needle {
            scan_update(index, needle, HISTORY_CAP, &turn.change, set);
            set.settle(index, reaches_top(index));
            self.unposted = true;
        }
    }

    /// Posts when a result waits and the throttle allows (the first post
    /// after a quiet period goes at once).
    fn post_if_due(&mut self) {
        if self.unposted && post_wait(self.last_post.map(|t| t.elapsed())) == Duration::ZERO {
            self.post_now();
        }
    }

    fn post_now(&mut self) {
        let set = match self.screen {
            ScreenKey::Primary => &self.primary,
            ScreenKey::Alternate => &self.alt,
        };
        (self.post)(SearchUpdate {
            generation: self.answered,
            matches: Arc::new(set.clone()),
            screen: self.screen,
            restarted: self.restart[screen_slot(self.screen)].take(),
            stats: self.stats,
        });
        self.last_post = Some(Instant::now());
        self.unposted = false;
    }

    /// Clears the anchor unless another copy's epoch owns it, then drops
    /// the copy and the sets with `self`.
    fn finish(self) {
        let ours = self.mirror.index(ScreenKey::Primary).map(Index::epoch);
        if let Some(mut guard) = self.shared.lock_as_worker() {
            if guard
                .row_anchor()
                .is_none_or(|at| Some(at.mark.epoch) == ours)
            {
                guard.clear_row_anchor();
            }
            guard.release();
        }
    }
}

/// A screen's index in per-screen arrays.
fn screen_slot(screen: ScreenKey) -> usize {
    match screen {
        ScreenKey::Primary => 0,
        ScreenKey::Alternate => 1,
    }
}

/// The copy holds the terminal's oldest row.
fn reaches_top(index: &Index) -> bool {
    index.history_rows().start == index.base()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Receiver;
    use tililix_core::bench::LockSite;
    use tililix_vt::Terminal;

    /// A terminal filled by `fill`, then a worker on it: the card opens on
    /// history that is already there, as in the app. Output fed after the
    /// spawn is read only after a `Command::Output` poke (the worker's first
    /// turn may already have run), so tests poke after feeding.
    pub(crate) fn start(
        rows: usize,
        cols: usize,
        scrollback: usize,
        fill: impl FnOnce(&TerminalShared),
    ) -> (Arc<TerminalShared>, Worker, Receiver<SearchUpdate>) {
        let shared = TerminalShared::new(Terminal::new(rows, cols, scrollback).expect("terminal"));
        fill(&shared);
        let (tx, rx) = mpsc::channel();
        let worker = Worker::spawn(
            shared.clone(),
            Box::new(move |u| {
                let _ = tx.send(u);
            }),
        )
        .expect("worker");
        (shared, worker, rx)
    }

    pub(crate) fn feed(shared: &TerminalShared, text: &str) {
        shared
            .with_terminal(LockSite::Other, |t| t.feed(text.as_bytes()))
            .expect("lock");
    }

    /// `n` lines "line <i>"; every `every`th one also says "needle".
    pub(crate) fn lines(shared: &TerminalShared, from: usize, n: usize, every: usize) {
        let mut text = String::new();
        for i in from..from + n {
            if i % every == 0 {
                text.push_str(&format!("line {i} needle\r\n"))
            } else {
                text.push_str(&format!("line {i}\r\n"))
            }
            if text.len() > 32 * 1024 {
                feed(shared, &text);
                text.clear();
            }
        }
        feed(shared, &text);
    }

    /// The first update `pred` accepts within 10 s.
    pub(crate) fn wait_for(
        rx: &Receiver<SearchUpdate>,
        what: &str,
        pred: impl Fn(&SearchUpdate) -> bool,
    ) -> SearchUpdate {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(update) if pred(&update) => return update,
                Ok(_) => {}
                Err(_) => panic!("no update {what} within 10 s"),
            }
        }
    }

    #[test]
    fn the_worker_counts_matches_and_completes() {
        let (_shared, worker, rx) = start(24, 80, 10_000, |s| lines(s, 0, 200, 10));
        let generation = worker.set_needle(b"needle".to_vec());
        let done = wait_for(&rx, "complete", |u| {
            u.generation == generation && u.matches.complete()
        });
        assert_eq!(done.matches.len(), 20);
        assert_eq!(done.screen, ScreenKey::Primary);
        assert!(!done.matches.capped());
        worker.stop().expect("clean stop");
    }

    #[test]
    fn the_first_post_holds_the_newest_matches_before_the_fill_completes() {
        let (_shared, worker, rx) = start(24, 80, 200_000, |s| lines(s, 0, 60_000, 1));
        let generation = worker.set_needle(b"needle".to_vec());
        let first = wait_for(&rx, "first", |u| u.generation == generation);
        assert!(!first.matches.is_empty(), "matches in the first post");
        assert!(!first.matches.complete(), "while the fill goes on");
        assert!(
            first.matches.covered_from() > 0,
            "the oldest rows are not read yet"
        );
        assert!(
            first
                .matches
                .iter()
                .all(|m| m.start.0 >= first.matches.covered_from()),
            "what it has is the newest part"
        );
        let done = wait_for(&rx, "complete", |u| u.matches.complete());
        assert!(done.matches.capped(), "60 000 matches pass the cap");
        worker.stop().expect("clean stop");
    }

    #[test]
    fn a_new_query_is_matched_without_taking_the_lock() {
        let (_shared, worker, rx) = start(24, 80, 10_000, |s| lines(s, 0, 300, 7));
        let g = worker.set_needle(b"needle".to_vec());
        let done = wait_for(&rx, "complete", |u| {
            u.generation == g && u.matches.complete()
        });
        let g2 = worker.set_needle(b"line 1".to_vec());
        let again = wait_for(&rx, "the new query", |u| {
            u.generation == g2 && u.matches.complete()
        });
        assert_eq!(
            again.stats.turns, done.stats.turns,
            "matched on the kept copy"
        );
        assert!(again.matches.len() > 100);
        worker.stop().expect("clean stop");
    }

    #[test]
    fn a_query_change_cancels_the_running_scan() {
        let (_shared, worker, rx) = start(24, 80, 200_000, |s| lines(s, 0, 100_000, 3));
        let first = worker.set_needle(b"needle".to_vec());
        let _ = wait_for(&rx, "complete", |u| {
            u.generation == first && u.matches.complete()
        });
        let mut last = 0;
        for i in 0..50 {
            last = worker.set_needle(format!("line {i}").into_bytes());
        }
        let done = wait_for(&rx, "the last query", |u| {
            u.generation == last && u.matches.complete()
        });
        assert!(!done.matches.is_empty());
        // Nothing older arrives after the newest generation's answer.
        while let Ok(late) = rx.recv_timeout(Duration::from_millis(200)) {
            assert_eq!(
                late.generation, last,
                "a post went back to an older generation"
            );
        }
        worker.stop().expect("clean stop");
    }

    /// A worker on a filled pane, its needle answered completely.
    fn searching(
        rows: usize,
        cols: usize,
        scrollback: usize,
        n: usize,
        every: usize,
    ) -> (
        Arc<TerminalShared>,
        Worker,
        Receiver<SearchUpdate>,
        SearchUpdate,
    ) {
        let (shared, worker, rx) = start(rows, cols, scrollback, |s| lines(s, 0, n, every));
        let g = worker.set_needle(b"needle".to_vec());
        let done = wait_for(&rx, "complete", |u| {
            u.generation == g && u.matches.complete()
        });
        (shared, worker, rx, done)
    }

    #[test]
    fn new_output_reads_only_the_new_rows() {
        let (shared, worker, rx, done) = searching(24, 80, 10_000, 500, 10);
        lines(&shared, 500, 30, 10);
        worker.send(Command::Output);
        let after = wait_for(&rx, "the output", |u| {
            u.matches.len() == done.matches.len() + 3
        });
        let read = after.stats.rows_read - done.stats.rows_read;
        assert!(
            read <= 30 + 24 + 1,
            "new rows, the screen rows and the anchor row: {read}"
        );
        assert_eq!(after.restarted, None);
        worker.stop().expect("clean stop");
    }

    #[test]
    fn pruned_rows_leave_the_count() {
        let (shared, worker, rx, done) = searching(5, 80, 2000, 1000, 10);
        assert_eq!(done.matches.len(), 100);
        lines(&shared, 1000, 6000, 1_000_000);
        worker.send(Command::Output);
        let after = wait_for(&rx, "the prune", |u| {
            u.matches.complete() && u.matches.len() < 100
        });
        assert!(after.matches.len() < done.matches.len());
        worker.stop().expect("clean stop");
    }

    #[test]
    fn clear_scrollback_rebuilds_and_drops_history_matches() {
        let (shared, worker, rx, done) = searching(24, 80, 10_000, 300, 10);
        assert!(done.matches.history_len() > 0);
        feed(&shared, "\x1b[3J");
        worker.send(Command::Output);
        let after = wait_for(&rx, "the rebuild", |u| {
            u.restarted.is_some() && u.matches.complete()
        });
        assert_eq!(after.restarted, Some(Restart::Lost));
        assert_eq!(after.matches.history_len(), 0);
        assert_ne!(after.matches.epoch(), done.matches.epoch());
        worker.stop().expect("clean stop");
    }

    #[test]
    fn a_reset_drops_all_matches() {
        let (shared, worker, rx, _) = searching(24, 80, 10_000, 300, 10);
        feed(&shared, "\x1bc");
        worker.send(Command::Output);
        let after = wait_for(&rx, "the reset", |u| {
            u.matches.complete() && u.matches.is_empty()
        });
        assert!(after.restarted.is_some());
        worker.stop().expect("clean stop");
    }

    #[test]
    fn a_resize_rebuilds_with_a_new_epoch() {
        let (shared, worker, rx, done) = searching(24, 80, 10_000, 300, 10);
        shared
            .with_terminal(LockSite::Other, |t| t.resize(24, 60))
            .expect("lock")
            .expect("resize");
        worker.send(Command::Output);
        let after = wait_for(&rx, "the rebuild", |u| {
            u.restarted == Some(Restart::Grid) && u.matches.complete()
        });
        assert_ne!(after.matches.epoch(), done.matches.epoch());
        assert_eq!(after.matches.len(), 30);
        worker.stop().expect("clean stop");
    }

    #[test]
    fn the_alternate_screen_is_searched_and_the_primary_comes_back() {
        let (shared, worker, rx, done) = searching(24, 80, 10_000, 300, 10);
        feed(&shared, "\x1b[?1049hneedle on alt\r\nand needle again\r\n");
        worker.send(Command::Output);
        let alt = wait_for(&rx, "the alternate screen", |u| {
            u.screen == ScreenKey::Alternate
        });
        assert_eq!(alt.matches.len(), 2);
        assert_eq!(alt.matches.screen_rows().start, 0, "numbered from 0");
        feed(&shared, "\x1b[?1049l");
        worker.send(Command::Output);
        let back = wait_for(&rx, "the primary screen", |u| {
            u.screen == ScreenKey::Primary
        });
        assert_eq!(back.matches.len(), done.matches.len());
        assert_eq!(
            back.matches.epoch(),
            done.matches.epoch(),
            "the primary copy was kept"
        );
        worker.stop().expect("clean stop");
    }

    #[test]
    fn no_poke_means_no_turn() {
        let (shared, worker, rx, done) = searching(24, 80, 10_000, 300, 10);
        lines(&shared, 300, 10, 10);
        assert!(
            rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "output without a poke is not read"
        );
        worker.send(Command::Output);
        let after = wait_for(&rx, "the poke", |u| {
            u.matches.len() == done.matches.len() + 1
        });
        assert_eq!(after.stats.turns, done.stats.turns + 1);
        worker.stop().expect("clean stop");
    }

    #[test]
    fn stop_joins_promptly_and_clears_the_anchor() {
        let (shared, worker, _rx, _) = searching(24, 80, 10_000, 300, 10);
        assert!(shared
            .with_terminal(LockSite::Other, |t| t.row_anchor())
            .expect("lock")
            .is_some());
        let at = Instant::now();
        worker.stop().expect("clean stop");
        assert!(
            at.elapsed() < Duration::from_millis(500),
            "joined in {:?}",
            at.elapsed()
        );
        assert_eq!(
            shared
                .with_terminal(LockSite::Other, |t| t.row_anchor())
                .expect("lock"),
            None
        );
    }

    #[test]
    fn a_capped_query_does_not_stop_the_fill() {
        // 60 000 lines with an "a" each, every 1000th also "needle".
        let (_shared, worker, rx) = start(24, 80, 200_000, |s| {
            let mut text = String::new();
            for i in 0..60_000 {
                if i % 1000 == 0 {
                    text.push_str(&format!("a {i} needle\r\n"))
                } else {
                    text.push_str(&format!("a {i}\r\n"))
                }
                if text.len() > 32 * 1024 {
                    feed(s, &text);
                    text.clear();
                }
            }
            feed(s, &text);
        });
        let g = worker.set_needle(b"a".to_vec());
        let capped = wait_for(&rx, "the capped answer", |u| {
            u.generation == g && u.matches.complete()
        });
        assert!(
            capped.matches.capped(),
            "60 000 matches pass the cap, long before the fill ends"
        );
        // The fill goes on with no poke while the needle is capped.
        let _ = wait_for(&rx, "a turn after the cap", |u| {
            u.generation == g && u.stats.turns > capped.stats.turns
        });
        let g2 = worker.set_needle(b"needle".to_vec());
        let done = wait_for(&rx, "the second query", |u| {
            u.generation == g2 && u.matches.complete()
        });
        assert_eq!(
            done.matches.len(),
            60,
            "the copy kept filling after the first query capped"
        );
        assert!(!done.matches.capped());
        worker.stop().expect("clean stop");
    }

    #[test]
    fn a_worker_on_the_alternate_screen_idles_without_a_poke() {
        let (_shared, worker, rx) = start(24, 80, 10_000, |s| {
            lines(s, 0, 100, 10);
            feed(s, "\x1b[?1049hneedle on alt\r\n");
        });
        let g = worker.set_needle(b"needle".to_vec());
        let done = wait_for(&rx, "the alternate screen's answer", |u| {
            u.generation == g && u.screen == ScreenKey::Alternate && u.matches.complete()
        });
        assert_eq!(done.matches.len(), 1);
        assert!(
            rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "no post without a poke"
        );
        let g2 = worker.set_needle(b"alt".to_vec());
        let again = wait_for(&rx, "the next query", |u| u.generation == g2);
        assert_eq!(
            again.stats.turns, done.stats.turns,
            "no lock turn in 200 ms without a poke"
        );
        worker.stop().expect("clean stop");
    }

    #[test]
    fn the_copy_holds_the_text_and_four_bytes_a_row() {
        let n = 20_000;
        let (_shared, worker, _rx, done) = searching(24, 80, 100_000, n, 10);
        // The text as the copy holds it: each line and its `\n` (the blank
        // rows under the cursor add a few bytes at most).
        let text: usize = (0..n)
            .map(|i| {
                if i % 10 == 0 {
                    format!("line {i} needle")
                } else {
                    format!("line {i}")
                }
                .len()
                    + 1
            })
            .sum();
        let rows = n + 24;
        let bytes = done.stats.copy_bytes;
        assert!(
            bytes >= text + 4 * n,
            "the text and a row start per row: {bytes} < {}",
            text + 4 * n
        );
        // The memory bound: the plain text plus 4 bytes of row start a row;
        // 4 KiB of slack covers the extra end entry of each chunk and the
        // screen's blank rows.
        assert!(
            bytes <= text + 4 * rows + 4096,
            "{bytes} bytes for {text} bytes of text in {rows} rows"
        );
        worker.stop().expect("clean stop");
    }

    #[test]
    fn a_panicking_worker_is_reported_by_stop() {
        let shared = TerminalShared::new(Terminal::new(24, 80, 1000).expect("terminal"));
        lines(&shared, 0, 50, 5);
        let worker =
            Worker::spawn(shared.clone(), Box::new(|_| panic!("post failed"))).expect("worker");
        let logged = PANICS_LOGGED.load(Ordering::Acquire);
        let _ = worker.set_needle(b"needle".to_vec());
        // The first post panics the thread; stop joins it either way.
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            PANICS_LOGGED.load(Ordering::Acquire) > logged,
            "logged when it panicked, before any join"
        );
        assert_eq!(worker.stop(), Err(WorkerPanicked));
        assert!(
            shared.lock().is_some(),
            "the lock is usable after the panic"
        );
    }

    /// A bare `Run` posting into a channel, for driving `apply` and
    /// `post_now` by hand.
    fn bare_run() -> (Run, Receiver<SearchUpdate>) {
        let shared = TerminalShared::new(Terminal::new(4, 10, 100).expect("terminal"));
        let (tx, rx) = mpsc::channel();
        let (_commands, commands) = mpsc::channel();
        let run = Run::new(
            shared,
            Box::new(move |u| {
                let _ = tx.send(u);
            }),
            commands,
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        (run, rx)
    }

    fn turn_on(screen: ScreenKey, restart: Option<Restart>) -> Turn {
        Turn {
            screen,
            restart,
            change: Default::default(),
            rows_read: 0,
            fill_pending: false,
            cut_short: false,
            read_failed: false,
        }
    }

    #[test]
    fn a_held_restart_stays_with_its_screen() {
        let (mut run, rx) = bare_run();
        // The primary copy restarted (ED3), its post held by the throttle,
        // then the alternate screen showed before the post went out.
        run.apply(&turn_on(ScreenKey::Primary, Some(Restart::Lost)));
        run.apply(&turn_on(ScreenKey::Alternate, Some(Restart::Open)));
        run.post_now();
        let alt = rx.try_recv().expect("the alternate post");
        assert_eq!(
            (alt.screen, alt.restarted),
            (ScreenKey::Alternate, Some(Restart::Open))
        );
        run.apply(&turn_on(ScreenKey::Primary, None));
        run.post_now();
        let back = rx.try_recv().expect("the primary post");
        assert_eq!(
            (back.screen, back.restarted),
            (ScreenKey::Primary, Some(Restart::Lost))
        );
        run.post_now();
        assert_eq!(
            rx.try_recv().expect("a later post").restarted,
            None,
            "reported once"
        );
    }

    #[test]
    fn a_read_that_keeps_failing_backs_off() {
        let shared = TerminalShared::new(Terminal::new(24, 80, 1000).expect("terminal"));
        lines(&shared, 0, 100, 10);
        let (tx, rx) = mpsc::channel();
        let (_commands, commands) = mpsc::channel();
        let mut run = Run::new(
            shared,
            Box::new(move |u| {
                let _ = tx.send(u);
            }),
            commands,
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        run.fail_reads = true;
        let worker = std::thread::spawn(move || run.serve_for(Duration::from_millis(300)));
        let turns = worker.join().expect("worker");
        drop(rx);
        // Without a backoff a failing read is retried at once, thousands of
        // times; with one, at most one turn per FEEDER_BACKOFF.
        let most = 300 / FEEDER_BACKOFF.as_millis() as u64 + 2;
        assert!(
            turns <= most,
            "{turns} turns in 300 ms, at most {most} expected"
        );
    }

    #[test]
    fn a_needle_command_never_shows_the_needle() {
        let shown = format!(
            "{:?}",
            Command::Needle {
                generation: 3,
                needle: b"secret".to_vec()
            }
        );
        assert_eq!(shown, "Needle { generation: 3, needle: 6 bytes }");
        assert_eq!(format!("{:?}", Command::Output), "Output");
    }
}
