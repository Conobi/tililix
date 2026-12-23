//! The maintainer thread's state and loop: wait, fold commands, take a turn
//! when one is due, run a scan step, post.

use std::sync::atomic::Ordering;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use tililix_core::search::schedule::{FEEDER_BACKOFF, PERMIT_RETRY};

/// Feeds since the last turn from which output counts as flowing.
const FLOOD_FEEDS: u64 = 8;
/// Turns in a row, each soon after the last with output in between, that count as a flow too.
const FAST_TURNS: u32 = 4;
/// The spacing of turns while output flows.
const FLOOD_PERIOD: Duration = Duration::from_millis(50);
use tililix_core::search::store::{LineId, Store};
use tililix_core::search::sync::LineEdit;
use tililix_engine::storage::{BlockCache, ClearEpoch, MIN_CACHE_BYTES};

use super::reading::{LineJob, Sizer};
use super::search::{MarksJob, Search};
use super::turn::{EditJob, FillJob, ReadLog, TailKey};
use super::{Command, Ctx, Permit, Stats};
use crate::codec::ZstdCodec;

/// One life of the maintainer; a panic ends it and the supervisor builds
/// another with an empty copy.
pub(super) struct Run<'a> {
    pub(super) ctx: &'a Ctx,
    pub(super) store: Store,
    pub(super) codec: ZstdCodec,
    pub(super) scratch: Vec<u8>,
    pub(super) ceiling_set: bool,

    // What the terminal told us.
    /// Cut-backs queued by thaw notices, oldest first.
    pub(super) edits: Vec<LineEdit>,
    /// A notice said the copy may hold erased history (or the queue overflowed).
    pub(super) erased: bool,
    pub(super) force_clear: bool,
    /// An edit's text passed `max_edit_bytes`: the next turn rebuilds.
    pub(super) edit_too_big: bool,
    pub(super) cols: u16,
    pub(super) rows: u16,
    /// `cols` and `rows` hold a probe's values.
    pub(super) sized: bool,
    /// Times the size changed: with `cols` it keys the tail's and the alternate screen's text.
    pub(super) resize_count: u64,
    pub(super) alt_screen: bool,
    /// The alternate screen's lines as last read, while a needle is set.
    pub(super) alt: super::source::AltLines,
    pub(super) alt_key: Option<(u64, usize, usize, u64)>,
    /// The clear handle and the count the copy matches; a later count means erased history.
    pub(super) epoch: Option<ClearEpoch>,
    pub(super) epoch_seen: Option<u64>,
    /// The last source's unsealed copy stopped at its byte bound: the next turn seals first.
    pub(super) copy_was_cut: bool,
    /// Feeds the terminal had taken when the last source was opened.
    pub(super) fed_open: u64,
    /// The fill block whose lines did not match its ids, and how many times in a row.
    pub(super) block_mismatch: Option<(LineId, u32)>,
    /// Blocks decoded by the maintainer's reads.
    pub(super) cache: BlockCache,
    pub(super) content: u64,
    pub(super) end_line: u64,
    pub(super) first_line: u64,

    // Reading.
    pub(super) sizer: Sizer,
    pub(super) append: LineJob,
    pub(super) fill: FillJob,
    pub(super) edit: EditJob,
    pub(super) tail_text: Vec<u8>,
    pub(super) tail_key: Option<TailKey>,
    pub(super) avg_line_bytes: u64,
    /// The store holds the start of a line whose end is not read yet.
    pub(super) in_line: bool,
    /// Matches in that line are looked for once it is whole.
    pub(super) rescan_after_line: bool,
    pub(super) readlog: ReadLog,
    /// Lines below the copy that it will not hold: the ceiling's doing.
    pub(super) below_floor_lines: u64,
    pub(super) ceiling_stopped: bool,
    pub(super) chunks_logged: u64,

    // Scheduling.
    pub(super) poked: bool,
    pub(super) more_work: bool,
    first_turn_done: bool,
    /// Whether the last post said the copy was behind the terminal.
    pub(super) posted_behind: bool,
    /// Stored history bytes at the last probe, and at the one before.
    pub(super) stored_now: usize,
    pub(super) stored_probed: usize,
    /// Whether a drop of stored history armed a heap trim, and since when it has been quiet.
    pub(super) trim: super::trim::IdleTrim,
    pub(super) backoff_until: Option<Instant>,
    last_turn: Option<Instant>,
    /// Turns in a row that came within twice [`FLOOD_PERIOD`] of the one before.
    fast_turns: u32,
    /// `last_turn` on the test clock, when one is set.
    #[cfg(feature = "test-hooks")]
    last_turn_virtual: Option<u64>,
    /// Held while a chain of turns runs.
    permit: Option<Permit>,
    pub(super) last_post: Option<Instant>,

    // The needle.
    pub(super) search: Option<Search>,
    pub(super) scan_blocked: bool,
    pub(super) marks: Option<MarksJob>,
    pub(super) marks_done: Option<(u64, u64)>,
    /// `(version, width)` of the last pass whose rows were estimates: it runs again only once
    /// the width scan has finished, not on every interval.
    pub(super) marks_estimated: Option<(u64, u64)>,
    /// A marks pass whose row counts were not ready waits until then.
    pub(super) marks_retry: Option<Instant>,
    pub(super) last_marks: Option<Instant>,
}

impl<'a> Run<'a> {
    /// A fresh life with an empty copy.
    pub(super) fn new(ctx: &'a Ctx) -> Self {
        Run {
            ctx,
            store: Store::new(0),
            codec: ZstdCodec,
            scratch: Vec::new(),
            ceiling_set: false,
            edits: Vec::new(),
            erased: false,
            force_clear: false,
            edit_too_big: false,
            cols: 80,
            rows: 24,
            sized: false,
            resize_count: 0,
            alt_screen: false,
            alt: super::source::AltLines::default(),
            alt_key: None,
            epoch: None,
            epoch_seen: None,
            copy_was_cut: false,
            fed_open: 0,
            block_mismatch: None,
            cache: BlockCache::new(MIN_CACHE_BYTES),
            content: 0,
            end_line: 0,
            first_line: 0,
            sizer: Sizer::new(),
            append: LineJob::default(),
            fill: FillJob::default(),
            edit: EditJob::default(),
            tail_text: Vec::new(),
            tail_key: None,
            avg_line_bytes: 64,
            in_line: false,
            rescan_after_line: false,
            readlog: ReadLog::default(),
            below_floor_lines: 0,
            ceiling_stopped: false,
            chunks_logged: 0,
            poked: false,
            more_work: true,
            first_turn_done: false,
            posted_behind: true,
            stored_now: 0,
            stored_probed: 0,
            trim: Default::default(),
            backoff_until: None,
            last_turn: None,
            fast_turns: 0,
            #[cfg(feature = "test-hooks")]
            last_turn_virtual: None,
            permit: None,
            last_post: None,
            search: None,
            scan_blocked: false,
            marks: None,
            marks_done: None,
            marks_estimated: None,
            marks_retry: None,
            last_marks: None,
        }
    }

    /// The copy has not read what the terminal holds yet: a first read, new
    /// output or a read in slices that is not finished. A search over it is
    /// still building, whatever the lines it holds say.
    pub(super) fn behind(&self) -> bool {
        self.poked || self.more_work || !self.first_turn_done
    }

    /// The search waits on output the copy had not read when it began: see
    /// `Search::unread_hold`. Output that comes
    /// later does not count, or the search would never leave a flood.
    pub(super) fn holding(&self) -> bool {
        self.behind() && self.search.as_ref().is_some_and(|s| s.unread_hold)
    }

    /// Posts again when the search stops being, or starts being, held by
    /// unread output: the answer changes from "still building" to what it
    /// found.
    fn note_behind(&mut self) {
        if self.holding() != self.posted_behind {
            if let Some(s) = self.search.as_mut() {
                s.dirty();
            }
        }
    }

    /// Updates the counters the handle reads.
    pub(super) fn bump(&self, f: impl FnOnce(&mut Stats)) {
        f(&mut self.ctx.status.stats.lock());
    }

    /// [`Run::bump`] for the counters only tests read: compiled out without
    /// the test hooks, so production takes no lock for them.
    #[cfg(feature = "test-hooks")]
    pub(super) fn count(&self, f: impl FnOnce(&mut Stats)) {
        self.bump(f);
    }

    /// See the test-hooks form.
    #[cfg(not(feature = "test-hooks"))]
    pub(super) fn count(&self, _: impl FnOnce(&mut Stats)) {}

    /// The thread's loop; returns on stop.
    pub(super) fn serve(mut self) {
        // A restarted maintainer answers the needle it was given last.
        let last = self.ctx.last_needle.lock().clone();
        if let Some((generation, needle)) = last {
            self.begin_search(generation, &needle);
        }
        while self.gather() {
            if self.trim.due(Instant::now()) {
                super::trim::run_trim();
            }
            if self.turn_due() {
                self.turn();
            }
            if self.scan_pending() {
                self.scan_once();
            }
            if self.marks.is_some() || self.marks_due() {
                self.marks_turn();
            }
            self.note_behind();
            self.post_if_due(false);
            self.publish();
            self.ctx.acknowledge();
            super::changed();
        }
        self.finish();
    }

    /// Releases what the thread holds at the end of its life.
    fn finish(self) {
        self.ctx.status.busy.store(false, Ordering::Release);
        super::changed();
    }

    /// Mirrors scheduling state to the handle.
    fn publish(&mut self) {
        let status = &self.ctx.status;
        // Work that waits on a timer (a backoff, a throttled post) is still
        // work: the copy is not settled until it has run.
        let busy = self.work_wait().is_some() || self.scan_pending() || self.marks.is_some();
        status.busy.store(busy, Ordering::Release);
        let mut stats = status.stats.lock();
        stats.copy_bytes = self.store.bytes() as u64;
        stats.chunks = self.store.chunk_count() as u64;
        drop(stats);
        let chunks = self.store.chunk_count() as u64;
        if chunks / 1000 > self.chunks_logged / 1000 {
            let gap = self.store.gap().map(|g| g.end - g.start);
            log::debug!(
                "search copy: {chunks} chunks, {} stored bytes, gap {gap:?} lines",
                self.store.bytes()
            );
        }
        self.chunks_logged = chunks;
    }

    /// A lock turn is due: something is unread, or output came, and no
    /// backoff or hidden-pane spacing holds it back.
    fn turn_due(&self) -> bool {
        self.turn_wait().is_some_and(|w| w.is_zero())
    }

    /// How long until a turn is due, if one will be.
    fn turn_wait(&self) -> Option<Duration> {
        let chain = (self.more_work || self.scan_blocked) && self.first_turn_done;
        if !(self.poked || chain || !self.first_turn_done) {
            return None;
        }
        let now = Instant::now();
        let mut wait = self
            .backoff_until
            .map_or(Duration::ZERO, |t| t.saturating_duration_since(now));
        if !chain && self.first_turn_done {
            let visible = self.ctx.visible.load(Ordering::Acquire);
            let hidden = if visible {
                Duration::ZERO
            } else {
                let left = self
                    .ctx
                    .cfg
                    .hidden_period
                    .saturating_sub(self.since_last_turn());
                #[cfg(feature = "test-hooks")]
                if self.ctx.cfg.clock.is_some() && !left.is_zero() {
                    return None; // virtual time: a command wakes us after it moves
                }
                left
            };
            wait = wait.max(hidden);
        }
        // Output is flowing: a turn per feed would copy and compress a stream that is gone by the
        // next one. Turns come at a fixed low rate; the unread lines pile up, open a gap, and
        // only the newest part is read until the flow stops.
        let fed_since = self.ctx.shared.fed_count().saturating_sub(self.fed_open);
        if self.first_turn_done
            && (fed_since >= FLOOD_FEEDS || (self.fast_turns >= FAST_TURNS && fed_since >= 2))
        {
            let real = self.last_turn.map_or(Duration::MAX, |t| t.elapsed());
            wait = wait.max(FLOOD_PERIOD.saturating_sub(real));
        }
        Some(wait)
    }

    /// Time since the last turn, on the test clock if one is set.
    fn since_last_turn(&self) -> Duration {
        #[cfg(feature = "test-hooks")]
        if let Some(clock) = &self.ctx.cfg.clock {
            return self.last_turn_virtual.map_or(Duration::MAX, |at| {
                Duration::from_nanos(clock.load(Ordering::Acquire).saturating_sub(at))
            });
        }
        self.last_turn.map_or(Duration::MAX, |t| t.elapsed())
    }

    /// The soonest of everything that waits on a clock; `None`: block.
    fn work_wait(&self) -> Option<Duration> {
        let mut wait = self.turn_wait();
        for w in [self.post_wait(), self.marks_wait()].into_iter().flatten() {
            wait = Some(wait.map_or(w, |x| x.min(w)));
        }
        if self.marks.is_some() {
            let retry = self.marks_retry.map_or(Duration::ZERO, |t| {
                t.saturating_duration_since(Instant::now())
            });
            wait = Some(wait.map_or(retry, |w| w.min(retry)));
        }
        wait
    }

    /// Waits for work, then folds the queued commands in. False on stop.
    fn gather(&mut self) -> bool {
        let wait = if self.scan_pending() {
            Some(Duration::ZERO)
        } else {
            self.work_wait()
        };
        let wait = match (wait, self.trim.wait(Instant::now())) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let first = match wait {
            None => self.ctx.commands.recv().ok(),
            Some(timeout) if timeout.is_zero() => self.ctx.commands.try_recv().ok(),
            Some(timeout) => match self.ctx.commands.recv_timeout(timeout) {
                Ok(cmd) => Some(cmd),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return false,
            },
        };
        if first.is_none() && wait.is_none() {
            return false; // every sender is gone
        }
        let mut needle = None;
        for cmd in first.into_iter().chain(self.ctx.commands.try_iter()) {
            self.ctx.handled.fetch_add(1, Ordering::AcqRel);
            match cmd {
                Command::Needle {
                    generation,
                    needle: bytes,
                } => needle = Some((generation, bytes)),
                Command::Output => {
                    self.poked = true;
                    self.trim.output(Instant::now());
                }
                Command::CardClosed => {
                    *self.ctx.last_needle.lock() = None;
                    needle = None; // a needle queued before the close is moot
                    self.end_search();
                }
                Command::Stop => return false,
                #[cfg(feature = "test-hooks")]
                Command::Hook(hook) => self.hook(hook),
            }
        }
        if self.ctx.stop.load(Ordering::Acquire) {
            return false;
        }
        if let Some((generation, bytes)) = needle {
            *self.ctx.last_needle.lock() = Some((generation, bytes.clone()));
            self.begin_search(generation, &bytes);
            self.post_if_due(true);
        }
        true
    }

    /// Whether a poke is waiting and what the last turn left undone decide
    /// the next turn; called after each turn with its outcome.
    pub(super) fn after_turn(
        &mut self,
        feeder_waited: bool,
        read_failed: bool,
        more: bool,
        heavy: bool,
    ) {
        self.first_turn_done = true;
        self.poked = false;
        self.fast_turns = if self
            .last_turn
            .is_some_and(|t| t.elapsed() < FLOOD_PERIOD * 2)
        {
            self.fast_turns.saturating_add(1)
        } else {
            0
        };
        self.last_turn = Some(Instant::now());
        #[cfg(feature = "test-hooks")]
        if let Some(clock) = &self.ctx.cfg.clock {
            self.last_turn_virtual = Some(clock.load(Ordering::Acquire));
        }
        self.backoff_until =
            (feeder_waited || read_failed).then(|| Instant::now() + FEEDER_BACKOFF);
        self.more_work = heavy;
        if !more {
            // Everything the turn saw is read (what comes later is newer):
            // the backlog the search began over no longer waits on the copy.
            if let Some(s) = self.search.as_mut().filter(|s| s.unread_hold) {
                s.unread_hold = false;
                s.dirty();
            }
        }
        // Light leftovers wait for the next poke's turn, on its schedule.
        self.poked = more && !heavy;
        if !heavy {
            self.permit = None;
        }
    }

    /// The chain a heavy turn leaves behind runs on a catch-up permit; the
    /// permits bound background work, so a visible pane (someone is waiting
    /// on its answer) never needs one. A hidden pane that finds none free
    /// backs off and asks again: false means no turn now.
    pub(super) fn take_permit(&mut self) -> bool {
        if !(self.more_work && self.first_turn_done)
            || self.permit.is_some()
            || self.ctx.visible.load(Ordering::Acquire)
        {
            return true;
        }
        self.permit = self.ctx.cfg.permits.try_acquire();
        if self.permit.is_none() {
            self.backoff_until = Some(Instant::now() + PERMIT_RETRY);
        }
        self.permit.is_some()
    }

    #[cfg(feature = "test-hooks")]
    /// Runs a test hook between two iterations.
    fn hook(&mut self, hook: super::Hook) {
        use super::{CopyDump, Hook};
        match hook {
            Hook::Panic => panic!("search maintainer test hook"),
            Hook::CorruptChunk(i, reply) => {
                let ok = self.store.corrupt_frame(i);
                let _ = reply.send(ok);
                self.scan_blocked = false;
            }
            Hook::Dump(reply) => {
                let cov = self.store.coverage();
                let mut text = Vec::new();
                let range = cov.newest.clone();
                let _ = self.store.read_lines(range, &mut self.codec, &mut text);
                let _ = reply.send(CopyDump {
                    gap: self.store.gap(),
                    coverage: cov,
                    text,
                    tail_first_line: self.store.tail().first_line,
                    tail: self.store.tail().text.clone(),
                    chunks: self.store.chunk_count(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::sync::{mpsc, Arc};

    use parking_lot::Mutex;

    use super::*;
    use crate::maintainer::{Config, Status};
    use crate::shared::TerminalShared;
    use crate::term::{Term, TermConfig};

    /// A context whose command queue the test fills by hand.
    fn context() -> (Ctx, mpsc::Sender<Command>) {
        let (tx, commands) = mpsc::channel();
        let ctx = Ctx {
            shared: TerminalShared::new(Term::new(TermConfig::test(24, 80)).expect("term")),
            post: Box::new(|_| {}),
            commands,
            generation: Arc::new(AtomicU64::new(0)),
            stop: Arc::new(AtomicBool::new(false)),
            visible: Arc::new(AtomicBool::new(true)),
            status: Arc::new(Status::new()),
            cfg: Config::default(),
            handled: AtomicU64::new(0),
            last_needle: Mutex::new(None),
        };
        (ctx, tx)
    }

    /// Commands of one batch apply in order: the last state wins.
    #[test]
    fn a_needle_followed_by_the_card_closing_starts_no_search() {
        let (ctx, tx) = context();
        let mut run = Run::new(&ctx);
        for cmd in [
            Command::Needle {
                generation: 1,
                needle: b"abc".to_vec(),
            },
            Command::CardClosed,
        ] {
            tx.send(cmd).expect("queue");
        }
        assert!(run.gather());
        assert!(run.search.is_none(), "the card closed after the needle");
        assert!(ctx.last_needle.lock().is_none());
    }

    /// A needle after the card closed (the card reopened) is searched.
    #[test]
    fn a_needle_after_the_card_closing_is_searched() {
        let (ctx, tx) = context();
        let mut run = Run::new(&ctx);
        for cmd in [
            Command::CardClosed,
            Command::Needle {
                generation: 2,
                needle: b"abc".to_vec(),
            },
        ] {
            tx.send(cmd).expect("queue");
        }
        assert!(run.gather());
        assert!(run.search.is_some());
    }
}
