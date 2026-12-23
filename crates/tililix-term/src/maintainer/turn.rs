//! One lock turn and what follows it.
//!
//! Under the lock a turn only opens its source: an O(1) history snapshot, one bounded copy of
//! the unsealed tail and the notices since the last turn. The lock is released before anything
//! is read: lines are read, stored and matched from those owned views, so a turn never makes the
//! pane wait for a read. Sealing and compressing chunks, matching and posting run after it too.
//!
//! A turn does one kind of work on the copy: a clear, one cut back or chunk to re-read, or
//! growth (drop the pruned, cut the end, append, fill backwards). So every plan is made against
//! the copy as the turn before left it. A turn whose source went stale (a clear came in while it
//! read) stores nothing and clears the copy.

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tililix_core::search::schedule::{SLICE_MIN_ROWS, WORKER_TURN_BUDGET};
use tililix_core::search::store::{LineId, Rejected, CHUNK_TARGET};
use tililix_core::search::sync::{apply_step, plan, ClearWhy, Limits, LineEdit, Step};
use tililix_engine::storage::batch::MaintainBudget;
use tililix_engine::storage::{ReadLimits, ScreenKey, MAX_READ_BYTES};
use tililix_pty::sched::thread_cpu_time;

use super::reading::{LineJob, Pulled, SLICE_BYTES};
use super::run::Run;
use super::source::{alt_lines, map_notices, Mapped, Probe, Source};
use super::trim;
use crate::shared::{TermGuard, TerminalShared};

/// A read that fails this often gives its lines up.
const READ_TRIES: u32 = 5;

/// Most bytes the tail's read may write: 4,096 rows' worth of cells.
const TAIL_ROWS: usize = 4096;

/// Most bytes a backward-fill block may buffer before it is stored: with
/// huge lines the line-count target alone could hold hundreds of megabytes
/// ahead of the ceiling check.
const FILL_BLOCK_BYTES: usize = 4 * 1024 * 1024;

/// A tail line with more rows than this is left out until it ends.
const TAIL_LONG_LINE_ROWS: u64 = 512;

/// Most bytes of the unsealed tail one turn copies under the lock: small enough to fit the turn budget.
pub(super) const UNSEALED_COPY_BYTES: usize = 512 * 1024;

/// Longest a turn waits for the pane lock before it lets other work go first.
const LOCK_WAIT: Duration = Duration::from_millis(5);
/// How long a turn that found the pane busy waits before it asks again.
const LOCK_RETRY: Duration = Duration::from_millis(5);
/// Longest one lock turn spends sealing a backlog before it opens the source.
const SEAL_TIME: Duration = Duration::from_micros(400);
/// Lines past the last sealed one above which a turn seals some of them before it copies the rest.
const SEAL_BACKLOG_LINES: u64 = 4_096;

/// Most cut-backs queued before the copy is rebuilt instead.
const MAX_CUTS: usize = 64;

/// A cut-back reaches the end of the history whatever it is: far past any line id.
const TO_THE_END: u64 = 1 << 56;

/// The ceiling when the pane keeps no history budget: a quarter of the 1 GiB cap.
const DEFAULT_CEILING: usize = 256 * 1024 * 1024;

/// The block of lines being read for the backward fill.
#[derive(Debug, Default)]
pub(super) struct FillJob {
    /// The block is lines `lo..end`; it goes in front of line `end`.
    lo: LineId,
    end: LineId,
    job: LineJob,
    active: bool,
}

/// The edit (or re-read) whose new text is being read.
#[derive(Debug, Default)]
pub(super) struct EditJob {
    range: Option<Range<LineId>>,
    job: LineJob,
}

/// What made the tail's text current: it is read again when this changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TailKey {
    fed: u64,
    end_line: LineId,
    first_line: LineId,
    rows: usize,
    cols: usize,
    layout: u64,
    resize: u64,
}

/// What the read loops of a turn report beyond their result.
#[derive(Debug, Default)]
pub(super) struct ReadLog {
    /// Lines finished since the last time the count was taken.
    pub(super) lines_read: u64,
    /// The line whose read keeps failing, and how many times.
    failing: Option<(u64, u32)>,
    /// Lines replaced by blanks after their read failed too often.
    pub(super) skipped: u64,
    /// A line passed the byte cap since the copy was last cleared.
    pub(super) line_cut: bool,
}

/// How a read loop ended.
enum Pulling {
    Done,
    OutOfBudget,
    Failed,
    /// The job holds more bytes than the caller allows for its block.
    TooBig,
}

/// Which job a read loop pulls into.
#[derive(Clone, Copy)]
enum Slot {
    Edit,
    Append,
    Fill,
}

/// Work found under the lock, to be stored after it.
#[derive(Default)]
struct Gathered {
    clear: Option<ClearWhy>,
    edit: Option<EditWork>,
    grow: Option<GrowWork>,
    tail_read: bool,
    alt_read: bool,
    /// Work that needs a chain of turns whatever the store looks like.
    heavy: bool,
    feeder_waited: bool,
    read_failed: bool,
    /// The budget ended before the work did.
    cut_short: bool,
}

/// One edit (or chunk re-read) found under the lock.
struct EditWork {
    steps: Vec<Step>,
    /// A chunk re-read: the lines are the same, the set is untouched.
    reread: bool,
    /// The new text is whole in the job's buffer (or none is needed).
    ready: bool,
}

impl EditWork {
    /// The lines the edit's new text replaces, if the plan splices any.
    fn rewritten(&self) -> Option<Range<LineId>> {
        self.steps.iter().find_map(|s| match s {
            Step::Edit(range) => Some(range.clone()),
            _ => None,
        })
    }
}

#[derive(Default)]
/// The steps and finished reads of a growth turn.
struct GrowWork {
    steps: Vec<Step>,
    /// First line of the appended text, when a slice was read.
    appended_from: Option<LineId>,
    /// A finished block for the backward fill.
    prepend: Option<Range<LineId>>,
}

impl Run<'_> {
    /// One short lock turn that opens the source, then the reads and the work that need no lock.
    pub(super) fn turn(&mut self) {
        if !self.take_permit() {
            return;
        }
        let shared = Arc::clone(&self.ctx.shared);
        let Some(mut guard) = shared.lock_as_worker_for(LOCK_WAIT) else {
            // Busy: the scan and the answers need no lock, so they go on; the turn comes back.
            self.backoff_until = Some(Instant::now() + LOCK_RETRY);
            return;
        };
        let started = Instant::now();
        let cpu_before = thread_cpu_time();
        let mut gathered = Gathered::default();
        let src = self.open_source(&mut guard, &shared, &mut gathered);
        let held = started.elapsed();
        let cpu = thread_cpu_time().saturating_sub(cpu_before);
        guard.release();
        self.bump(|s| {
            s.turns += 1;
            s.longest_turn_us = s.longest_turn_us.max(held.as_micros() as u64);
            s.longest_turn_cpu_us = s.longest_turn_cpu_us.max(cpu.as_micros() as u64);
            s.overlong_turns += u64::from(cpu > WORKER_TURN_BUDGET * 3);
        });
        let gathered = self.read_from(&src, Instant::now(), gathered);
        let (feeder_waited, read_failed) = (gathered.feeder_waited, gathered.read_failed);
        let (more, heavy) = self.store_gathered(gathered);
        // After the copy dropped its own text, so one trim frees both.
        self.trim_after_drop();
        self.after_turn(feeder_waited, read_failed, more, heavy);
        #[cfg(feature = "test-hooks")]
        if let Some(hook) = self.ctx.cfg.after_turn.clone() {
            hook(self.ctx.status.stats.lock().turns);
        }
    }

    /// Trims the heap when the terminal's stored history dropped by more
    /// than the trimmer's threshold since the last probe (a clear, a reset or
    /// a big prune). Runs outside the terminal lock.
    fn trim_after_drop(&mut self) {
        let (before, now) = (self.stored_probed, self.stored_now);
        self.stored_probed = now;
        if before.saturating_sub(now) > trim::DROP_BYTES {
            trim::request_trim();
        }
    }

    /// A marks pass slice (it takes the short locks it needs itself), then the post if the
    /// pass is over.
    pub(super) fn marks_turn(&mut self) {
        if self.marks.is_none() {
            if self.awaiting_counts() {
                // The last pass used estimates and the scan is not done: ask again later.
                self.last_marks = Some(Instant::now());
                return;
            }
            self.begin_marks();
        }
        let shared = Arc::clone(&self.ctx.shared);
        let started = Instant::now();
        let budget = self.ctx.cfg.turn_budget;
        let done = {
            let mut keep = || started.elapsed() < budget;
            self.marks_slice(&shared, &mut keep)
        };
        if done {
            self.finish_marks();
        }
    }

    /// Under the lock, O(1) plus one bounded copy: the probe, the history snapshot, the unsealed
    /// tail, the notices, and the alternate screen's lines when a needle looks at them.
    fn open_source(
        &mut self,
        guard: &mut TermGuard<'_>,
        shared: &TerminalShared,
        g: &mut Gathered,
    ) -> Source {
        let e = guard.engine_mut();
        // Output the host has not sealed yet is copied under this lock, and a long run of it
        // would not fit the copy: seal a bounded part of it first (no compression, no scan).
        let sealing = Instant::now();
        let mut cut = self.copy_was_cut;
        while sealing.elapsed() < SEAL_TIME {
            let st = e.screens().get(ScreenKey::Primary).history_state();
            let backlog = st.frozen_end.get().saturating_sub(st.sealed_end.get());
            if !(cut || backlog > SEAL_BACKLOG_LINES) {
                break;
            }
            cut = false;
            let _ = e.maintain(MaintainBudget {
                fed_bytes: 0,
                compress_bytes: 0,
                width_scan_bytes: 0,
            });
        }
        let epoch = e.clear_epoch_handle();
        let src = Source::open(e.screens_mut(), epoch, UNSEALED_COPY_BYTES);
        self.copy_was_cut = src.copy_cut();
        self.count(|s| s.probes += 1);
        let mut notices = Vec::new();
        let flags = e
            .screens_mut()
            .get_mut(ScreenKey::Primary)
            .take_notices(&mut notices);
        for mapped in map_notices(&notices, flags.notices_overflowed) {
            match mapped {
                Mapped::CutBack(from) => self.queue_cut(from),
                Mapped::DropOld(_) => {} // the next plan drops what the probe's first line passed
                Mapped::Clear => self.erased = true,
            }
        }
        let size = e.size();
        let (cols, rows) = (size.cols, size.rows);
        if (cols, rows) != (self.cols, self.rows) && self.sized {
            self.resize_count += 1;
        }
        (self.cols, self.rows, self.sized) = (cols, rows, true);
        self.alt_screen = e.active_screen() == ScreenKey::Alternate;
        self.stored_now = usize::try_from(src.probe.stored_bytes).unwrap_or(usize::MAX);
        self.fed_open = shared.fed_count();
        if !self.ceiling_set {
            // The only bound on the copy's memory: a quarter of the pane's stored-history
            // budget for each pane, with no process-wide total. A pane's own line limit
            // usually keeps it far below.
            let ceiling = self.ctx.cfg.ceiling_bytes.unwrap_or_else(|| {
                e.screens()
                    .get(ScreenKey::Primary)
                    .history_budget()
                    .map_or(DEFAULT_CEILING, |b| {
                        usize::try_from(b.max_stored_bytes() / 4).unwrap_or(usize::MAX)
                    })
            });
            self.store = tililix_core::search::store::Store::new(ceiling);
            self.ceiling_set = true;
        }
        self.read_alt(e.screens(), g);
        src
    }

    /// Queues a cut-back of the copy to line `from`; lines the backward fill read from there on
    /// are stale too.
    fn queue_cut(&mut self, from: LineId) {
        self.count(|s| s.cut_backs += 1);
        if self.fill.active && from < self.fill.job.next {
            self.fill.active = false;
        }
        self.edits.push(LineEdit {
            seq: 0,
            first_line: from,
            lines: TO_THE_END,
        });
    }

    /// Reads from the source, no lock held: the tail and one kind of work.
    fn read_from(&mut self, src: &Source, started: Instant, mut g: Gathered) -> Gathered {
        let mut waited = false;
        let budget = self.ctx.cfg.turn_budget;
        let mut keep = |waited: &mut bool| keep_going(src, started, budget, waited);
        let probe = src.probe;
        self.end_line = probe.end_line;
        self.first_line = probe.first_line;
        let limits = Limits::for_cols(self.cols);

        // The tail comes first: it is what the screen shows.
        self.read_tail(src, &mut g);

        let clear = if self.erased || self.copy_epoch_moved(src) {
            Some(ClearWhy::Erased)
        } else if self.edits.len() > MAX_CUTS {
            Some(ClearWhy::TooManyEdits)
        } else if self.edit_too_big {
            Some(ClearWhy::EditTooBig)
        } else if self.force_clear {
            Some(ClearWhy::ChunkFailed)
        } else {
            None
        };
        if let Some(why) = clear {
            g.clear = Some(why);
            g.cut_short = true;
            g.heavy = true;
            g.feeder_waited = waited;
            return g;
        }

        // One cut-back, or one chunk to re-read, takes the whole turn.
        if let Some(mut work) = self.next_edit(&probe, &limits) {
            if let Some(range) = work.rewritten() {
                work.ready =
                    self.read_edit_text(src, &probe, &range, &mut keep, &mut waited, &mut g);
            }
            g.cut_short |= !work.ready;
            g.heavy |= !work.ready;
            g.edit = Some(work);
            g.feeder_waited = waited;
            return self.guard_stale(src, g);
        }

        // Growth: drop the pruned, cut the end, append, fill backwards.
        let mut steps = plan(
            &self.store.coverage(),
            probe.first_line,
            probe.end_line,
            None,
            &limits,
        );
        Self::align_flood_start(src, &mut steps);
        let mut grow = GrowWork::default();
        let mut open_gap = None;
        for step in &steps {
            match step {
                Step::OpenGap { gap, newest_from } => open_gap = Some((gap.clone(), *newest_from)),
                Step::Append(range) if !g.cut_short => {
                    self.read_append(src, range, &mut keep, &mut waited, &mut g);
                    grow.appended_from = Some(range.start);
                }
                _ => {}
            }
        }
        grow.steps = steps;
        if !g.cut_short {
            self.read_fill(
                src,
                &probe,
                open_gap,
                &mut keep,
                &mut waited,
                &mut g,
                &mut grow,
            );
        }
        g.cut_short |= waited;
        g.feeder_waited = waited;
        g.grow = Some(grow);
        self.guard_stale(src, g)
    }

    /// Moves a flood's newest part back to the start of the joined line it begins in: the plan
    /// picks `end - recent`, which may fall inside the pieces of one line, and a block cut
    /// there could never hold its lines whole.
    fn align_flood_start(src: &Source, steps: &mut [Step]) {
        let Some((gap, from)) = steps.iter().find_map(|s| match s {
            Step::OpenGap { gap, newest_from } => Some((gap.clone(), *newest_from)),
            _ => None,
        }) else {
            return;
        };
        let mut aligned = from;
        while aligned > gap.start && src.continues(aligned - 1).unwrap_or(false) {
            aligned -= 1;
        }
        if aligned == from {
            return;
        }
        for step in steps.iter_mut() {
            match step {
                Step::OpenGap { gap, newest_from } => {
                    gap.end = aligned;
                    *newest_from = aligned;
                }
                Step::Append(range) if range.start == from => range.start = aligned,
                _ => {}
            }
        }
    }

    /// Whether the history was cleared since the copy last matched it: the copy's text may be
    /// erased history.
    fn copy_epoch_moved(&mut self, src: &Source) -> bool {
        match self.epoch_seen {
            Some(seen) => seen != src.seen(),
            None => {
                self.epoch_seen = Some(src.seen());
                self.epoch = Some(src.epoch());
                false
            }
        }
    }

    /// What a turn gathered from a source that went stale while it read is erased history or
    /// unreliable: it is dropped, the copy is cleared and rebuilt, and nothing is stored.
    fn guard_stale(&mut self, src: &Source, g: Gathered) -> Gathered {
        if !src.stale() {
            return g;
        }
        Gathered {
            clear: Some(ClearWhy::Erased),
            heavy: true,
            cut_short: true,
            ..Gathered::default()
        }
    }

    /// The next cut-back or re-read that changes the copy, with its steps: a chunk to
    /// re-read first, then the queue's head. Cut-backs that leave the copy alone
    /// are dropped here.
    fn next_edit(&mut self, probe: &Probe, limits: &Limits) -> Option<EditWork> {
        let reread = self.store.pending_reread();
        if let Some(range) = &reread {
            if range.start < probe.first_line {
                self.force_clear = true; // partly pruned: cannot be read back
                return None;
            }
        }
        loop {
            let (edit, reread) = match &reread {
                Some(range) => {
                    let n = range.end - range.start;
                    let edit = LineEdit {
                        seq: 0,
                        first_line: range.start,
                        lines: n,
                    };
                    (edit, true)
                }
                None => (*self.edits.first()?, false),
            };
            let cov = self.store.coverage();
            let steps = plan(&cov, probe.first_line, cov.newest.end, Some(edit), limits);
            if !reread && steps.iter().all(|s| matches!(s, Step::DropOld(_))) {
                self.edits.remove(0);
                continue;
            }
            return Some(EditWork {
                steps,
                reread,
                ready: true,
            });
        }
    }

    /// While the alternate screen is up and a needle is set, reads its lines under the lock
    /// (screen-sized, no history) whenever its content or layout changed.
    fn read_alt(&mut self, set: &tililix_engine::storage::ScreenSet, g: &mut Gathered) {
        let wanted = self.alt_screen && self.search.as_ref().is_some_and(|s| s.scanner.is_some());
        if !wanted {
            self.alt_key = None;
            return;
        }
        let key = (
            self.fed_open,
            usize::from(self.rows),
            usize::from(self.cols),
            self.resize_count,
        );
        if self.alt_key == Some(key) {
            return;
        }
        match alt_lines(set, UNSEALED_COPY_BYTES, &mut self.cache) {
            Some(lines) => {
                self.alt = lines;
                self.alt_key = Some(key);
                g.alt_read = true;
            }
            None => {
                log::debug!("search alternate screen read failed");
                g.read_failed = true;
            }
        }
    }

    /// Reads the tail's text when the screen or the layout changed.
    fn read_tail(&mut self, src: &Source, g: &mut Gathered) {
        let fed = self.fed_open;
        let probe = src.probe;
        let key = TailKey {
            fed,
            end_line: probe.end_line,
            first_line: probe.first_line,
            rows: usize::from(self.rows),
            cols: usize::from(self.cols),
            layout: u64::from(self.cols),
            resize: self.resize_count,
        };
        if self.tail_key == Some(key) {
            return;
        }
        self.tail_text.clear();
        if src.tail_line_cells(probe.end_line).is_some_and(|cells| {
            u64::from(cells) > TAIL_LONG_LINE_ROWS * u64::from(self.cols.max(1))
        }) {
            // The line crossing into the active area is long: left out until it ends, since
            // reading it again each turn costs more the longer it grows.
            self.tail_key = Some(key);
            self.content = fed;
            g.tail_read = true;
            return;
        }
        let cap = (TAIL_ROWS * usize::from(self.cols).max(1)).clamp(64 * 1024, MAX_READ_BYTES);
        let limits = ReadLimits {
            max_lines: usize::MAX,
            max_bytes: cap,
            max_blocks_decoded: 1,
        };
        let mut text = String::new();
        let read = src.read(probe.end_line, None, &limits, &mut self.cache, &mut text);
        match read {
            Ok(read) => {
                self.count(|s| s.tail_bytes_read += read.bytes as u64);
                if !src.reached_end(&read) {
                    // Longer than the cap: left out until it ends.
                    text.clear();
                }
                self.tail_text = text.into_bytes();
                self.tail_text.make_ascii_lowercase();
                self.tail_key = Some(key);
                self.content = fed;
                g.tail_read = true;
            }
            Err(e) => {
                log::debug!("search tail read: {e:?}");
                self.tail_text.clear();
                g.read_failed = true;
            }
        }
    }

    /// Slices of `job`'s lines up to `until`, while the budget lasts and the
    /// job holds at most `max_held` bytes (plus a slice), and until a slice
    /// reaches a compressed page it has not decoded: that decode would run
    /// past the budget, so the next turn starts with it.
    #[allow(clippy::too_many_arguments)]
    fn pull_until(
        sizer: &mut super::reading::Sizer,
        job: &mut LineJob,
        src: &Source,
        cache: &mut tililix_engine::storage::BlockCache,
        until: LineId,
        cols: u16,
        max_held: usize,
        max_line: usize,
        keep: &mut dyn FnMut() -> bool,
        log: &mut ReadLog,
    ) -> Pulling {
        while job.next < until {
            if !keep() {
                return Pulling::OutOfBudget;
            }
            let rows = if job.decodes_next() {
                SLICE_MIN_ROWS as usize
            } else {
                sizer.lines(cols)
            };
            let began = Instant::now();
            let at = job.next;
            let pulled = job.pull(src, cache, until, rows, SLICE_BYTES, max_line);
            let slice = match pulled {
                Ok(p) if p.progressed => Ok(p),
                Ok(_) => Err(None),
                Err(e) => Err(Some(e)),
            };
            match slice {
                Ok(Pulled {
                    lines,
                    page_boundary,
                    cut,
                    ..
                }) => {
                    log.line_cut |= cut;
                    // A slice that ends at a page boundary says nothing of
                    // what a slice costs: it is cut short by the page.
                    if !page_boundary {
                        sizer.note(lines.max(1), began.elapsed());
                    }
                    log.lines_read += lines;
                    log.failing = None;
                    if job.next < until && job.buf.len() > max_held {
                        return Pulling::TooBig;
                    }
                    if page_boundary && job.next < until {
                        return Pulling::OutOfBudget;
                    }
                }
                Err(why) => {
                    if why.is_none() && at >= src.probe.sealed_end && src.copy_cut() {
                        // The unsealed copy stops short of this line: the next turn seals more.
                        return Pulling::OutOfBudget;
                    }
                    if let Some(e) = why {
                        log::debug!("search read: {e:?}");
                    }
                    let tries = match log.failing {
                        Some((line, n)) if line == at => n + 1,
                        _ => 1,
                    };
                    log.failing = Some((at, tries));
                    if tries < READ_TRIES {
                        return Pulling::Failed;
                    }
                    // Five failures: the lines become blanks so ids stay right.
                    let n = (until - at).min(rows as u64);
                    let whole = job.whole();
                    job.buf.truncate(whole);
                    job.buf.extend(std::iter::repeat_n(b'\n', n as usize));
                    job.next = at + n;
                    job.reset_resume();
                    log.skipped += n;
                    log.failing = None;
                }
            }
        }
        Pulling::Done
    }

    /// Pulls the next slices of `slot`'s job up to `until`, counts the lines
    /// read, and settles what every read loop does with the outcome: anything
    /// but `Done` cuts the turn short, a failure also asks for a backoff.
    #[allow(clippy::too_many_arguments)]
    fn pull(
        &mut self,
        slot: Slot,
        src: &Source,
        until: LineId,
        max_held: usize,
        keep: &mut dyn FnMut(&mut bool) -> bool,
        waited: &mut bool,
        g: &mut Gathered,
    ) -> Pulling {
        let job = match slot {
            Slot::Edit => &mut self.edit.job,
            Slot::Append => &mut self.append,
            Slot::Fill => &mut self.fill.job,
        };
        let mut k = || keep(waited);
        let end = Self::pull_until(
            &mut self.sizer,
            job,
            src,
            &mut self.cache,
            until,
            self.cols,
            max_held,
            self.ctx.cfg.max_line_bytes,
            &mut k,
            &mut self.readlog,
        );
        let read = std::mem::take(&mut self.readlog.lines_read);
        self.bump(|s| s.lines_read += read);
        match end {
            Pulling::Done => {}
            Pulling::Failed => {
                g.cut_short = true;
                g.read_failed = true;
            }
            _ => g.cut_short = true,
        }
        end
    }

    /// Reads an edit's new lines; true once they are all in the job's buffer.
    /// Text past `max_edit_bytes` (one slice over, at most) ends the read, or
    /// discards a finished one, and asks for a rebuild, so a splice and its
    /// scan are bounded by that size.
    fn read_edit_text(
        &mut self,
        src: &Source,
        probe: &Probe,
        range: &Range<LineId>,
        keep: &mut dyn FnMut(&mut bool) -> bool,
        waited: &mut bool,
        g: &mut Gathered,
    ) -> bool {
        if range.end > probe.end_line {
            self.force_clear = true; // the region reaches the tail: start over
            return false;
        }
        if self.edit.range.as_ref() != Some(range) {
            self.edit.range = Some(range.clone());
            self.edit.job.restart(range.start);
        }
        let max = self.ctx.cfg.max_edit_bytes;
        let end = self.pull(Slot::Edit, src, range.end, max, keep, waited, g);
        // The last slice may finish the range and pass the cap together, which
        // `pull_until` cannot tell from a range that fit: judge the size here,
        // so whether the copy is rebuilt never depends on the slice sizes the
        // read speed happened to pick.
        let over = self.edit.job.buf.len() > max;
        if over || matches!(end, Pulling::TooBig) {
            // Buffering it whole costs more than reading the copy again.
            self.edit_too_big = true;
        }
        !over && matches!(end, Pulling::Done)
    }

    /// Reads the next slices of an append range into the append job.
    fn read_append(
        &mut self,
        src: &Source,
        range: &Range<LineId>,
        keep: &mut dyn FnMut(&mut bool) -> bool,
        waited: &mut bool,
        g: &mut Gathered,
    ) {
        if self.append.start() != range.start {
            if self.in_line {
                self.force_clear = true; // the stored piece would be read twice
                g.cut_short = true;
                return;
            }
            self.append.restart(range.start);
        }
        self.pull(Slot::Append, src, range.end, usize::MAX, keep, waited, g);
    }

    /// Reads the next block of the backward fill, if there is one to read.
    #[allow(clippy::too_many_arguments)]
    fn read_fill(
        &mut self,
        src: &Source,
        probe: &Probe,
        open_gap: Option<(Range<LineId>, LineId)>,
        keep: &mut dyn FnMut(&mut bool) -> bool,
        waited: &mut bool,
        g: &mut Gathered,
        grow: &mut GrowWork,
    ) {
        let cov = self.store.coverage();
        let (end, lo_min) = match (&open_gap, self.store.gap()) {
            (Some((gap, newest_from)), _) => (*newest_from, gap.start.max(probe.first_line)),
            (None, Some(gap)) => (cov.newest.start, gap.start.max(probe.first_line)),
            (None, None) => {
                if cov.newest.is_empty() {
                    return;
                }
                (cov.newest.start, probe.first_line.max(self.store.floor()))
            }
        };
        if end <= lo_min {
            return;
        }
        if self.store.over_ceiling() {
            self.ceiling_stopped = true;
            self.below_floor_lines = end.saturating_sub(probe.first_line);
            return;
        }
        let avg = self.avg_line_bytes.max(1);
        let block = (CHUNK_TARGET as u64 / avg)
            .clamp(32, 8192)
            .min((FILL_BLOCK_BYTES as u64 / avg).max(1));
        if !self.fill.active || self.fill.end != end || self.fill.lo < lo_min {
            let lo0 = end.saturating_sub(block).max(lo_min);
            // A block starts on a line start. A start inside the pieces of one joined line moves
            // after them, so a block that was too big can shrink; when that leaves nothing
            // (the block lies inside one line), it moves before them and the line is read whole.
            let mut lo = lo0;
            if lo0 > lo_min {
                let mut after = lo0;
                while after < end && src.continues(after - 1).unwrap_or(false) {
                    after += 1;
                }
                if after < end {
                    lo = after;
                } else {
                    while lo > lo_min && src.continues(lo - 1).unwrap_or(false) {
                        lo -= 1;
                    }
                }
            }
            self.fill.lo = lo;
            self.fill.end = end;
            self.fill.active = true;
            self.fill.job.restart(self.fill.lo);
        }
        // A block of one line cannot shrink: it is read whole.
        let one_line = end - self.fill.lo <= 1 || self.is_one_joined_line(src, self.fill.lo, end);
        let max_held = if !one_line {
            FILL_BLOCK_BYTES
        } else {
            usize::MAX
        };
        let ended = self.pull(Slot::Fill, src, end, max_held, keep, waited, g);
        let held = self.fill.job.buf.len() as u64;
        self.count(|s| s.fill_block_peak = s.fill_block_peak.max(held));
        match ended {
            Pulling::Done => grow.prepend = Some(self.fill.lo..end),
            Pulling::TooBig => {
                // The lines are bigger than the estimate: learn their size
                // and start the block again, smaller.
                let lines = self.fill.job.next.saturating_sub(self.fill.lo).max(1);
                let sample = (self.fill.job.buf.len() as u64 / lines).max(1);
                self.avg_line_bytes = self.avg_line_bytes.max(sample);
                self.fill.active = false;
                self.fill.job.buf.clear();
            }
            _ => {}
        }
    }

    /// Applies what the lock turn gathered to the copy and the match set;
    /// true while more work remains.
    fn store_gathered(&mut self, g: Gathered) -> (bool, bool) {
        let floor_before = self.store.floor();
        if let Some(why) = g.clear {
            self.clear_copy(why);
        } else if let Some(work) = g.edit {
            self.store_edit(work);
        } else if let Some(grow) = g.grow {
            self.store_growth(grow);
        }
        if g.tail_read {
            self.store.set_tail(self.end_line, &self.tail_text);
            self.search_tail();
        }
        self.search_alt(g.alt_read);
        if self.store.floor() > floor_before {
            let floor = self.store.floor();
            self.search_dropped(floor);
        }
        self.note_evicted();
        self.sync_losses();
        self.refresh_coverage();
        self.post_if_due(false);
        // Pieces already read into the unfinished joined line are not unread.
        let read_to = if self.in_line {
            self.append.next.max(self.held_end())
        } else {
            self.held_end()
        };
        let unread = self.end_line.saturating_sub(read_to);
        // A backlog worth a chain of turns (and a permit): more than a
        // slice of lines unread, a fill, a gap, queued edits, a clear.
        // Anything smaller is one more turn on the poke's own schedule.
        let heavy = g.heavy
            || unread > Limits::for_cols(self.cols).recent
            || self.fill_pending()
            || (self.store.gap().is_some() && !self.ceiling_stopped)
            || !self.edits.is_empty()
            || self.force_clear
            || self.store.pending_reread().is_some();
        (g.cut_short || unread > 0 || heavy, heavy)
    }

    /// The line after the newest one the copy holds; lines from there to the
    /// tail are output the copy has not read yet.
    pub(super) fn held_end(&self) -> LineId {
        let cov = self.store.coverage();
        if cov.newest.is_empty() && self.store.gap().is_none() {
            self.first_line
        } else {
            cov.newest.end
        }
    }

    /// Output that pushed the copy past its ceiling evicted live lines: they
    /// are lost to the search as surely as lines the backward fill gave up.
    /// The floor only passes the first live line by eviction.
    fn note_evicted(&mut self) {
        let lost = self.store.floor().saturating_sub(self.first_line);
        if lost > 0 {
            self.ceiling_stopped = true;
            self.below_floor_lines = self.below_floor_lines.max(lost);
        }
    }

    /// Lines remain between the copy's front and the oldest live line, and
    /// the ceiling has not stopped the fill.
    fn fill_pending(&self) -> bool {
        let cov = self.store.coverage();
        if cov.newest.is_empty() && self.store.gap().is_none() {
            return false;
        }
        let front = cov.newest.start;
        front > self.first_line.max(self.store.floor()) && !self.ceiling_stopped
    }

    /// Whether the copy still matches the history's clear count; if a clear came in since, the
    /// copy is dropped (nothing may be answered from it) and this is false.
    pub(super) fn epoch_ok(&mut self) -> bool {
        let moved = matches!(
            (&self.epoch, self.epoch_seen),
            (Some(e), Some(seen)) if e.current() != seen
        );
        if moved {
            self.clear_copy(ClearWhy::Erased);
        }
        !moved
    }

    /// Drops the copy and everything derived from it; the next turns rebuild it.
    pub(super) fn clear_copy(&mut self, why: ClearWhy) {
        log::debug!("search copy cleared: {why:?}");
        self.count(|s| s.clears += 1);
        self.store.clear();
        self.tail_key = None; // the store lost the tail's text too
        self.edits.clear();
        self.erased = false;
        self.epoch_seen = None; // the next turn's source says what the copy now matches
        self.force_clear = false;
        self.edit_too_big = false;
        self.append.restart(0);
        self.fill = FillJob::default();
        self.edit = EditJob::default();
        self.ceiling_stopped = false;
        self.below_floor_lines = 0;
        self.readlog.skipped = 0;
        self.readlog.line_cut = false;
        self.scan_blocked = false;
        self.in_line = false;
        self.rescan_after_line = false;
        self.restart_scan();
    }

    /// Applies a step that only removes lines, in an edit or a growth turn;
    /// false for any other step.
    fn apply_trim(&mut self, step: &Step) -> bool {
        match step {
            Step::DropOld(first) => {
                let _ = apply_step(&mut self.store, step, b"", &mut self.codec);
                self.search_dropped(*first);
            }
            Step::CutEnd(end) => {
                let _ = apply_step(&mut self.store, step, b"", &mut self.codec);
                self.search_cut(*end);
            }
            _ => return false,
        }
        true
    }

    /// Splices or cuts for one edit, then drops it from the queue.
    fn store_edit(&mut self, work: EditWork) {
        if !work.ready {
            return;
        }
        if self.in_line {
            self.force_clear = true;
            return;
        }
        let text = std::mem::take(&mut self.edit.job.buf);
        for step in &work.steps {
            if self.apply_trim(step) {
                continue;
            }
            if let Step::Edit(range) = step {
                let whole = &text[..whole_len(&text)];
                if apply_step(&mut self.store, step, whole, &mut self.codec).is_err() {
                    self.force_clear = true;
                } else if work.reread {
                    self.count(|s| s.rereads += 1);
                    self.scan_blocked = false;
                } else {
                    self.search_edited(range, whole);
                }
            }
        }
        self.edit.job.buf = text;
        self.edit = EditJob::default();
        if !work.reread {
            self.edits.remove(0);
        }
    }

    /// Applies a growth turn's steps in order, then places a finished block.
    fn store_growth(&mut self, grow: GrowWork) {
        let reshapes = grow
            .steps
            .iter()
            .any(|s| matches!(s, Step::CutEnd(_) | Step::OpenGap { .. }));
        if self.in_line && reshapes {
            self.force_clear = true; // an unfinished stored line cannot be cut
            return;
        }
        for step in &grow.steps {
            if self.apply_trim(step) {
                continue;
            }
            match step {
                Step::OpenGap { gap, .. } => {
                    let _ = apply_step(&mut self.store, step, b"", &mut self.codec);
                    if let Some(s) = self.search.as_mut() {
                        if s.scanner.is_some() {
                            s.tracker.gap_open(gap.start, gap.end);
                        }
                    }
                }
                Step::Append(range) => {
                    let Some(from) = grow.appended_from else {
                        continue;
                    };
                    debug_assert_eq!(from, range.start);
                    let (whole, len) = (self.append.whole(), self.append.buf.len());
                    if len == 0 {
                        continue;
                    }
                    // The unfinished line goes in too: a huge line is stored
                    // piece by piece instead of waiting for its end.
                    let text = std::mem::take(&mut self.append.buf);
                    let added = text[..whole].iter().filter(|&&b| b == b'\n').count() as u64;
                    match apply_step(&mut self.store, step, &text, &mut self.codec) {
                        Ok(()) => {
                            self.note_line_size(whole as u64, added);
                            let unfinished = whole < len;
                            if self.in_line || unfinished {
                                // Matches across the pieces are found by a
                                // scan once the line is whole.
                                self.rescan_after_line = true;
                            } else {
                                self.search_appended(from, &text);
                            }
                            self.in_line = unfinished;
                            if !self.in_line && self.rescan_after_line {
                                self.rescan_after_line = false;
                                self.search_rescan();
                            }
                        }
                        Err(Rejected::NotContiguous) | Err(Rejected::PartialLine) => {
                            self.force_clear = true;
                        }
                        Err(_) => {}
                    }
                    self.append.buf = text;
                    self.append.consume(len);
                }
                _ => {}
            }
        }
        if let Some(block) = grow.prepend {
            self.store_block(block);
        }
        self.settle_pruned_backlog();
    }

    /// Places a finished block of the backward fill in front of the newest
    /// part, and closes the gap if it was the last piece.
    fn store_block(&mut self, block: Range<LineId>) {
        let text = std::mem::take(&mut self.fill.job.buf);
        let whole = whole_len(&text);
        let added = text[..whole].iter().filter(|&&b| b == b'\n').count() as u64;
        let lines = block.end.saturating_sub(block.start);
        if added != lines {
            // The block was cut inside a joined line: its lines and ids are out of step. A rebuild
            // normally cures it; the same block failing again and again is stored as blank
            // lines (the lines are lost to the search, which then says it is incomplete).
            let tries = match self.block_mismatch {
                Some((at, n)) if at == block.start => n + 1,
                _ => 1,
            };
            self.block_mismatch = Some((block.start, tries));
            if tries < READ_TRIES {
                self.force_clear = true;
                self.fill = FillJob::default();
                return;
            }
            self.block_mismatch = None;
            self.readlog.skipped += lines;
            let blanks = vec![b'\n'; usize::try_from(lines).unwrap_or(0)];
            match self
                .store
                .prepend_lines(block.end, &blanks, &mut self.codec)
            {
                Ok(()) => {
                    if self.store.close_gap() {
                        if let Some(s) = self.search.as_mut() {
                            s.tracker.gap_closed();
                        }
                    }
                }
                Err(_) => self.force_clear = true,
            }
            self.fill = FillJob::default();
            return;
        }
        self.block_mismatch = None;
        match self
            .store
            .prepend_lines(block.end, &text[..whole], &mut self.codec)
        {
            Ok(()) => {
                self.note_line_size(whole as u64, added);
                self.search_prepended(block.start, block.end, &text[..whole]);
                if self.store.close_gap() {
                    if let Some(s) = self.search.as_mut() {
                        s.tracker.gap_closed();
                    }
                }
            }
            Err(Rejected::Ceiling) => {
                self.ceiling_stopped = true;
                self.below_floor_lines = block.end.saturating_sub(self.first_line);
            }
            Err(_) => self.force_clear = true,
        }
        self.fill.job.buf = text;
        self.fill = FillJob::default();
    }

    /// Whether lines `lo..end` are the pieces of one joined line (and the empty lines that follow
    /// it): such a block cannot shrink, so it is read whole, bounded only by the line cap.
    fn is_one_joined_line(&self, src: &Source, lo: LineId, end: LineId) -> bool {
        (lo..end.saturating_sub(1)).all(|l| src.continues(l).unwrap_or(false))
    }

    /// Learns the bytes a line takes, to size the next block.
    fn note_line_size(&mut self, bytes: u64, lines: u64) {
        if let Some(sample) = bytes.checked_div(lines) {
            self.avg_line_bytes = (self.avg_line_bytes * 7 + sample.max(1) * 3) / 10;
        }
    }
}

/// Bytes of whole lines at the start of `text`.
fn whole_len(text: &[u8]) -> usize {
    memchr::memrchr(b'\n', text).map_or(0, |i| i + 1)
}

/// The turn may go on: its source is still good and the budget stands. Reads hold no lock, so
/// nobody waits for them.
fn keep_going(src: &Source, started: Instant, budget: Duration, _feeder_waited: &mut bool) -> bool {
    !src.stale() && started.elapsed() < budget
}
