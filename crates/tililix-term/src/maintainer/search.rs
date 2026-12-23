//! The needle's side of the maintainer: the match set, the scan that fills
//! it, how each change to the copy reaches it, and the scrollbar marks.
//!
//! The scan walks the copy newest first in steps. Text the copy gains while
//! (or after) the scan runs is matched on its own exactly when the scan will
//! not see it: text added at the end once the scan started, a block of older
//! lines placed behind the scan's cursor, a re-read region once the scan is
//! done. A re-read region the scan has not finished restarts it instead.

use std::ops::Range;
use std::time::{Duration, Instant};

use tililix_core::bench::LockSite;
use tililix_core::search::matcher::{
    scan_chunk, scan_step, scan_tail, ChunkBase, Key, ScanBudget, ScanCursor, Scanner, Step,
};
use tililix_core::search::matches::MatchSet;
use tililix_core::search::progress::{Progress, Tracker};
use tililix_core::search::schedule::SLICE_TARGET;
use tililix_core::search::store::{DecodeError, LineId, ROW_PRUNED};
use tililix_core::search::HISTORY_CAP;
use tililix_engine::storage::{Pos, ReadError, RowSpan, ScreenKey, SealedRows};

use super::run::Run;
use super::source::eid;
use super::turn::UNSEALED_COPY_BYTES;
use super::{Event, MarksUpdate, MatchesUpdate, ProgressUpdate};
use crate::shared::{HistoryGuard, TerminalShared};

/// Time before a marks pass whose row counts were not ready asks again.
const MARKS_RETRY: Duration = Duration::from_millis(50);

/// The state of the current needle.
pub(super) struct Search {
    pub(super) generation: u64,
    /// `None` for an empty or unsearchable needle: nothing matches.
    pub(super) scanner: Option<Scanner>,
    pub(super) cursor: ScanCursor,
    pub(super) budget: ScanBudget,
    pub(super) set: MatchSet,
    /// Matches in the alternate screen's rows (empty unless it is up).
    pub(super) alt_set: MatchSet,
    /// The screen the last post was for.
    posted_screen: ScreenKey,
    pub(super) tracker: Tracker,
    /// Lines already told to the tracker as given up or below the floor.
    pub(super) given_up_told: u64,
    pub(super) below_told: u64,
    /// Bumped when the keys change for a reason other than pruning.
    pub(super) version: u64,
    pub(super) changed_at: Instant,
    pub(super) matches_unposted: bool,
    pub(super) progress_unposted: bool,
    last_progress: Option<Progress>,
    /// The epoch opened over output the copy had not read: that output is
    /// part of its backlog, so the search is "still building" until a turn
    /// has read it. Output arriving later is scanned as it comes and never
    /// holds this up.
    pub(super) unread_hold: bool,
}

impl Search {
    /// A search with an empty set that has scanned nothing.
    fn new(generation: u64, needle: &[u8]) -> Self {
        Search {
            generation,
            scanner: Scanner::new(needle),
            cursor: ScanCursor::new(),
            budget: ScanBudget::new(HISTORY_CAP),
            set: MatchSet::new(),
            alt_set: MatchSet::new(),
            posted_screen: ScreenKey::Primary,
            tracker: Tracker::default(),
            given_up_told: 0,
            below_told: 0,
            version: 0,
            changed_at: Instant::now(),
            matches_unposted: true,
            progress_unposted: true,
            last_progress: None,
            unread_hold: false,
        }
    }

    /// The next post carries both the matches and the progress.
    pub(super) fn dirty(&mut self) {
        self.matches_unposted = true;
        self.progress_unposted = true;
    }

    /// Notes that the keys changed: the next post carries them.
    fn touch(&mut self) {
        self.version += 1;
        self.changed_at = Instant::now();
        self.matches_unposted = true;
    }

    /// Keys of the matches in whole-line `text` whose first line has id `first`.
    /// `text` is at most an edit's byte cap (a bigger edit rebuilds the copy
    /// instead), so the scan is bounded; the budget also keeps only the newest
    /// [`HISTORY_CAP`] keys, so the result is too.
    fn keys_of(&self, text: &[u8], first: LineId) -> Vec<Key> {
        let mut keys = Vec::new();
        if let Some(s) = &self.scanner {
            let base = ChunkBase {
                first_line: first,
                skip: 0,
                continues: false,
            };
            scan_chunk(
                s,
                text,
                base,
                None,
                &mut ScanBudget::new(HISTORY_CAP),
                &mut keys,
            );
        }
        keys
    }
}

/// Marks being computed in slices.
pub(super) struct MarksJob {
    lines: Vec<u64>,
    rows: Vec<u64>,
    at: usize,
    /// The pane width the rows are counted at.
    pub(super) layout_generation: u64,
    /// The first line of the snapshot the rows count from.
    base: u64,
    version: u64,
    matches: usize,
    slice: usize,
    /// Some rows are lower bounds: the width scan has not finished.
    estimated: bool,
}

impl Run<'_> {
    /// A new needle (or none): restarts the search over the copy.
    pub(super) fn begin_search(&mut self, generation: u64, needle: &[u8]) {
        self.search = Some(Search::new(generation, &needle.to_ascii_lowercase()));
        self.marks = None;
        self.marks_done = None;
        self.marks_estimated = None;
        self.alt_key = None;
        self.poked = true; // a turn reads the alternate screen, if it is up
        self.restart_scan();
    }

    /// Forgets the needle and its matches; the copy stays.
    pub(super) fn end_search(&mut self) {
        self.search = None;
        self.marks = None;
        self.marks_done = None;
        self.marks_estimated = None;
    }

    /// Scans again from the newest chunk: a new epoch of the same needle.
    pub(super) fn restart_scan(&mut self) {
        let cov = self.store.coverage();
        let gap = self.store.gap();
        let behind = self.behind();
        let Some(s) = self.search.as_mut() else {
            return;
        };
        s.unread_hold = behind;
        s.cursor = ScanCursor::new();
        s.budget = ScanBudget::new(HISTORY_CAP);
        s.set = MatchSet::new();
        let mut keys = Vec::new();
        if let Some(scanner) = &s.scanner {
            scan_tail(scanner, self.store.tail(), &mut keys);
        }
        s.set.replace_tail(&keys);
        let backlog = if s.scanner.is_some() {
            (cov.older.end - cov.older.start) + (cov.newest.end - cov.newest.start)
        } else {
            0
        };
        s.tracker.new_epoch(backlog);
        if s.scanner.is_some() {
            if let Some(g) = gap {
                s.tracker.gap_open(g.start, g.end);
            }
        }
        s.given_up_told = 0;
        s.below_told = 0;
        s.touch();
        #[cfg(feature = "test-hooks")]
        {
            self.ctx.status.stats.lock().scans_started += 1;
        }
        self.sync_losses();
        self.refresh_coverage();
    }

    /// Tells the tracker about lines given up or left below the floor since
    /// it was last told.
    pub(super) fn sync_losses(&mut self) {
        let given_up = self.store.given_up_lines() + self.readlog.skipped;
        let below = self.below_floor_lines;
        let line_cut = self.readlog.line_cut;
        let Some(s) = self.search.as_mut() else {
            return;
        };
        if s.scanner.is_none() {
            return;
        }
        if given_up > s.given_up_told {
            s.tracker.given_up(given_up - s.given_up_told);
            s.given_up_told = given_up;
        }
        if line_cut {
            s.tracker.line_cut();
        }
        if below > s.below_told {
            s.tracker.below_floor(below - s.below_told);
            s.below_told = below;
        }
        s.progress_unposted = true;
    }

    /// Recomputes what the set claims to know, and whether it is complete.
    pub(super) fn refresh_coverage(&mut self) {
        let cov = self.store.coverage();
        let gap = self.store.gap();
        let tail_first = self.store.tail().first_line;
        let Some(s) = self.search.as_mut() else {
            return;
        };
        let start = if cov.older.is_empty() {
            cov.newest.start
        } else {
            cov.older.start
        };
        let covered_from = if !s.cursor.started() {
            tail_first
        } else if s.cursor.is_done() {
            gap.map_or(start, |g| g.end)
        } else {
            s.cursor.reached().map_or(tail_first, |(line, _)| line)
        };
        let complete = s.budget.capped() || s.tracker.state() == Progress::Complete;
        s.set.set_coverage(covered_from, complete);
        s.dirty();
    }

    /// Counts as scanned what a finished scan can no longer reach: with no
    /// gap left, the backlog lines still unscanned were pruned away (a flood
    /// outran the history limit before the fill got to them), so they leave
    /// the count instead of holding it below complete for good.
    pub(super) fn settle_pruned_backlog(&mut self) {
        let no_gap = self.store.gap().is_none();
        if let Some(s) = self.search.as_mut() {
            if no_gap && s.scanner.is_some() && s.cursor.is_done() {
                let left = s.tracker.remaining();
                if left > 0 {
                    s.tracker.scanned(left);
                    self.refresh_coverage();
                }
            }
        }
    }

    /// Lines below `first` are gone.
    pub(super) fn search_dropped(&mut self, first: LineId) {
        if let Some(s) = self.search.as_mut() {
            s.set.drop_below(first);
            s.matches_unposted = true;
        }
    }

    /// The copy's end moved back to `end`.
    pub(super) fn search_cut(&mut self, end: LineId) {
        if let Some(s) = self.search.as_mut() {
            s.set.cut_from(end);
            s.touch();
        }
    }

    /// Whole-line `text` was added at the end, starting at line `first`.
    pub(super) fn search_appended(&mut self, first: LineId, text: &[u8]) {
        let Some(s) = self.search.as_mut() else {
            return;
        };
        if !s.cursor.started() {
            return; // the scan will find it
        }
        let keys = s.keys_of(text, first);
        s.set.push_newer(&keys, HISTORY_CAP);
        if !keys.is_empty() {
            s.touch();
        }
    }

    /// A line was stored in pieces and is whole now: scans again if the
    /// scan has already seen part of it.
    pub(super) fn search_rescan(&mut self) {
        if self.search.as_ref().is_some_and(|s| s.cursor.started()) {
            self.restart_scan();
        }
    }

    /// Whole-line `text` of lines `first..` was placed in front of the newest
    /// part.
    pub(super) fn search_prepended(&mut self, first: LineId, end: LineId, text: &[u8]) {
        let Some(s) = self.search.as_mut() else {
            return;
        };
        let behind = s.cursor.started()
            && (s.cursor.is_done() || s.cursor.reached().is_some_and(|(l, _)| l < end));
        if s.scanner.is_none() || !behind {
            return; // the scan has yet to reach it
        }
        let keys = s.keys_of(text, first);
        s.set.insert_sorted(&keys, HISTORY_CAP);
        s.tracker.scanned(end - first);
        if !keys.is_empty() {
            s.touch();
        }
    }

    /// The lines `range` were rewritten; `text` is their new text (empty for
    /// a re-read, which changes nothing the set knows).
    pub(super) fn search_edited(&mut self, range: &Range<LineId>, text: &[u8]) {
        let Some(s) = self.search.as_mut() else {
            return;
        };
        if s.scanner.is_none() {
            return;
        }
        if s.cursor.started() && !s.cursor.is_done() {
            // An edit under a scan still running restarts it.
            self.restart_scan();
            return;
        }
        s.set.remove_lines(range.clone());
        let keys = s.keys_of(text, range.start);
        s.set.insert_sorted(&keys, HISTORY_CAP);
        s.touch();
    }

    /// The tail's text changed: matches in it are found again.
    pub(super) fn search_tail(&mut self) {
        let Some(s) = self.search.as_mut() else {
            return;
        };
        let mut keys = Vec::new();
        if let Some(scanner) = &s.scanner {
            scan_tail(scanner, self.store.tail(), &mut keys);
        }
        s.set.replace_tail(&keys);
        s.touch();
    }

    /// Matches in the alternate screen's rows, found again when they were
    /// read this turn; dropped when the screen is not up. Soft-wrapped rows
    /// are joined into one line named by its first row.
    pub(super) fn search_alt(&mut self, read: bool) {
        let alt = self.alt_screen;
        let Some(s) = self.search.as_mut() else {
            return;
        };
        if !alt {
            if !s.alt_set.is_empty() {
                s.alt_set = MatchSet::new();
            }
            return;
        }
        if !read {
            return;
        }
        let (text, firsts) = (&self.alt.text, &self.alt.firsts);
        let keys: Vec<Key> = s
            .keys_of(text, 0)
            .into_iter()
            .map(|k| Key {
                line: firsts.get(k.line as usize).copied().unwrap_or(k.line),
                byte: k.byte,
            })
            .collect();
        s.alt_set = MatchSet::from_keys(&[], &keys, false);
        s.dirty();
    }

    /// Whether a scan step is waiting to run.
    pub(super) fn scan_pending(&self) -> bool {
        self.search
            .as_ref()
            .is_some_and(|s| s.scanner.is_some() && !s.cursor.is_done())
            && !self.scan_blocked
    }

    /// One scan step (about 2 ms of chunks).
    pub(super) fn scan_once(&mut self) {
        if !self.epoch_ok() {
            return;
        }
        let Some(s) = self.search.as_mut() else {
            return;
        };
        let Some(scanner) = s.scanner.as_ref() else {
            return;
        };
        let (generation, stop) = (&self.ctx.generation, &self.ctx.stop);
        let mine = s.generation;
        let mut live = || {
            generation.load(std::sync::atomic::Ordering::Acquire) == mine
                && !stop.load(std::sync::atomic::Ordering::Acquire)
        };
        let mut out = Vec::new();
        let result = scan_step(
            scanner,
            &mut self.store,
            &mut self.codec,
            &mut s.cursor,
            &mut s.budget,
            self.ctx.cfg.scan_step_bytes,
            &mut live,
            &mut self.scratch,
            &mut out,
        );
        #[cfg(feature = "test-hooks")]
        {
            self.ctx.status.stats.lock().scan_steps += 1;
        }
        if !out.is_empty() {
            s.set.push_older(&out, HISTORY_CAP);
            s.touch();
        }
        if s.budget.capped() {
            s.set.mark_capped();
        }
        s.tracker.scanned(result.lines);
        match result.step {
            Step::More | Step::Stopped => {}
            Step::Done => {
                if self.store.gap().is_none() {
                    let left = s.tracker.remaining();
                    s.tracker.scanned(left);
                }
            }
            Step::Blocked(DecodeError::Reread) => {
                self.scan_blocked = true;
            }
            Step::Blocked(DecodeError::GivenUp) => {}
        }
        self.sync_losses();
        self.refresh_coverage();
        #[cfg(feature = "test-hooks")]
        if let Some(hook) = self.ctx.cfg.after_step.clone() {
            hook(*self.ctx.status.stats.lock());
        }
    }

    /// Posts what changed, at most once per post period; true if it posted.
    pub(super) fn post_if_due(&mut self, force: bool) -> bool {
        if !self.epoch_ok() {
            return false; // erased history is never answered
        }
        let period = self.ctx.cfg.post_period;
        let now = Instant::now();
        if !force && self.last_post.is_some_and(|t| now - t < period) {
            return false;
        }
        let content = self.content;
        let behind = self.holding();
        let alt = self.alt_screen;
        let unread = unread_ranges(self.store.gap(), self.held_end(), self.store.tail(), behind);
        let screen = if alt {
            ScreenKey::Alternate
        } else {
            ScreenKey::Primary
        };
        let Some(s) = self.search.as_mut() else {
            return false;
        };
        if s.posted_screen != screen {
            s.posted_screen = screen;
            s.dirty();
        }
        let mut posted = false;
        if s.matches_unposted {
            s.matches_unposted = false;
            let mut set = if alt {
                s.alt_set.clone()
            } else {
                s.set.clone()
            };
            if !alt {
                if behind {
                    // Lines the copy has not read are unsearched: not complete.
                    set.set_coverage(set.covered_from(), false);
                }
                // Output that left the screen before the copy read it: its
                // matches are unknown, not gone, even in a complete set.
                set.set_unread(unread);
            }
            (self.ctx.post)(Event::Matches(MatchesUpdate {
                generation: s.generation,
                matches: std::sync::Arc::new(set),
                content,
                screen,
            }));
            posted = true;
        }
        if s.progress_unposted {
            s.progress_unposted = false;
            // The alternate screen's rows are always whole.
            let state = if alt {
                Progress::Complete
            } else if behind && s.tracker.state() == Progress::Complete {
                // Nothing counted is left to scan, but the copy is still
                // reading: no numbers to show yet.
                Progress::Building {
                    scanned: 0,
                    backlog: 0,
                }
            } else {
                s.tracker.state()
            };
            if s.last_progress != Some(state) {
                s.last_progress = Some(state);
                (self.ctx.post)(Event::Progress(ProgressUpdate {
                    generation: s.generation,
                    state,
                }));
                posted = true;
            }
        }
        if posted {
            self.posted_behind = behind;
            self.last_post = Some(now);
        }
        let charge = self.search.as_ref().map_or(0, |s| s.set.len() * 24 * 2);
        self.store.charge_matches(charge);
        posted
    }

    /// Time until the next post may go, if one waits.
    pub(super) fn post_wait(&self) -> Option<Duration> {
        let s = self.search.as_ref()?;
        if !(s.matches_unposted || s.progress_unposted) {
            return None;
        }
        Some(self.last_post.map_or(Duration::ZERO, |t| {
            self.ctx.cfg.post_period.saturating_sub(t.elapsed())
        }))
    }

    /// A marks pass is due: the search is complete and shown so, the marks
    /// are not for this set and layout, the set held still, the last pass is
    /// old enough.
    pub(super) fn marks_due(&self) -> bool {
        self.marks_wait().is_some_and(|w| w.is_zero())
    }

    /// Time until a marks pass is due; `None` when none can be.
    pub(super) fn marks_wait(&self) -> Option<Duration> {
        let s = self.search.as_ref()?;
        if s.scanner.is_none()
            || s.tracker.state() != Progress::Complete
            || self.holding() // the card shows "building": no marks yet
            || self.marks.is_some()
            || self.marks_done == Some((s.version, u64::from(self.cols)))
            || s.set.is_empty()
        {
            return None;
        }
        let cfg = &self.ctx.cfg;
        let stable = cfg.marks_stable.saturating_sub(s.changed_at.elapsed());
        let spaced = self.last_marks.map_or(Duration::ZERO, |t| {
            cfg.marks_interval.saturating_sub(t.elapsed())
        });
        Some(stable.max(spaced))
    }

    /// The last pass ran on estimated rows for this needle and width, and the width scan is still
    /// running: another pass now would read the same estimates.
    pub(super) fn awaiting_counts(&self) -> bool {
        let Some(s) = self.search.as_ref() else {
            return false;
        };
        self.marks_estimated == Some((s.version, u64::from(self.cols)))
            && self
                .ctx
                .shared
                .with_terminal(LockSite::Other, |t| {
                    t.work_remaining()
                        .contains(tililix_engine::storage::batch::WorkRemaining::WIDTHS)
                })
                .unwrap_or(false)
    }

    /// Starts a marks pass over the lines holding matches.
    pub(super) fn begin_marks(&mut self) {
        let Some(s) = self.search.as_ref() else {
            return;
        };
        let lines = s.set.marks_input();
        self.marks = Some(MarksJob {
            rows: vec![0; lines.len()],
            lines,
            at: 0,
            layout_generation: u64::from(self.cols),
            base: 0,
            version: s.version,
            matches: s.set.len(),
            slice: 256,
            estimated: false,
        });
        self.marks_retry = None;
        self.last_marks = Some(Instant::now());
    }

    /// Resolves the next slices of marks from a snapshot, taking only the short locks it needs;
    /// true when the pass is over (finished or dropped) and its result may be posted. Row
    /// numbers come from the engine: sealed lines from the snapshot, the unsealed rest from a
    /// copy of the tail, both counted from the snapshot's first line.
    pub(super) fn marks_slice(
        &mut self,
        shared: &TerminalShared,
        keep_going: &mut dyn FnMut() -> bool,
    ) -> bool {
        let width = self.cols;
        let Some(job) = self.marks.as_mut() else {
            return true;
        };
        if job.layout_generation != u64::from(width) {
            self.marks = None; // the rows moved: due again after the interval
            return true;
        }
        let Some(HistoryGuard {
            snapshot,
            epoch,
            seen,
        }) = shared.history_guard()
        else {
            self.marks = None;
            return true;
        };
        let sealed_end = snapshot.sealed_end();
        job.base = snapshot.first_line().get();
        // Rows come from the row index at once: estimates (lower bounds) while the width scan
        // is behind, which the strip shows like the thumb; the pass runs again until they are exact.
        let sealed = match snapshot.sealed_rows(width, &mut self.cache) {
            Ok(r) => r,
            Err(_) => {
                self.marks_retry = Some(Instant::now() + MARKS_RETRY);
                return false;
            }
        };
        job.estimated = !sealed.exact;
        let mem = shared.with_terminal(LockSite::Other, |t| {
            let set = t.engine().screens();
            set.get(ScreenKey::Primary)
                .lines_from(set.tables(), sealed_end, UNSEALED_COPY_BYTES)
                .ok()
        });
        let mem = mem.flatten();
        let mut done = true;
        while job.at < job.lines.len() {
            if !keep_going() || epoch.current() != seen {
                done = epoch.current() != seen;
                break;
            }
            let end = (job.at + job.slice).min(job.lines.len());
            let began = Instant::now();
            for i in job.at..end {
                let id = eid(job.lines[i]);
                let next = id.saturating_add(1);
                job.rows[i] = if id < sealed_end {
                    let at = Pos { line: id, off: 0 };
                    match snapshot.row_of_pos(width, at, &mut self.cache) {
                        Ok(r) if id >= snapshot.first_line() => r.rows,
                        Ok(_) => ROW_PRUNED,
                        Err(ReadError::NotSealed { .. }) => ROW_PRUNED,
                        Err(_) => {
                            self.marks_retry = Some(Instant::now() + MARKS_RETRY);
                            return false;
                        }
                    }
                } else if let Some(m) = &mem {
                    match m.rows_of_lines(width, id..next, &mut self.cache) {
                        Ok(s) if s != RowSpan::PRUNED => s.first_row,
                        Err(ReadError::NotReady) => {
                            // The tail's rows are counted after the sealed part's: one row per
                            // line is the lower bound until those are in.
                            job.estimated = true;
                            sealed
                                .rows
                                .saturating_add(id.get().saturating_sub(sealed_end.get()))
                        }
                        _ => ROW_PRUNED,
                    }
                } else {
                    self.marks_retry = Some(Instant::now() + MARKS_RETRY);
                    return false;
                };
            }
            let took = began.elapsed().max(Duration::from_nanos(1));
            let scale = SLICE_TARGET.as_secs_f64() / took.as_secs_f64();
            job.slice = ((job.slice as f64 * scale) as usize).clamp(32, 16_384);
            job.at = end;
        }
        if epoch.current() != seen {
            self.marks = None; // erased history: no marks of it
            return true;
        }
        done && job.at >= job.lines.len()
    }

    /// Posts the finished marks pass.
    pub(super) fn finish_marks(&mut self) {
        let Some(job) = self.marks.take() else { return };
        let Some(s) = self.search.as_ref() else {
            return;
        };
        let rows: Vec<u64> = job
            .rows
            .iter()
            .copied()
            .filter(|&r| r != ROW_PRUNED)
            .collect();
        if job.estimated {
            self.marks_estimated = Some((job.version, job.layout_generation));
        } else {
            self.marks_done = Some((job.version, job.layout_generation));
            self.marks_estimated = None;
        }
        (self.ctx.post)(Event::Marks(MarksUpdate {
            generation: s.generation,
            rows: rows.into(),
            matches: job.matches,
            layout_generation: job.layout_generation,
            base: job.base,
        }));
    }
}

/// The lines a posted set cannot speak for: the gap, output that left the screen before the copy
/// read it, and, while the copy is `behind`, everything past the tail it last read (the view may
/// already show those lines, and a pick from its bottom must not settle before they are matched).
fn unread_ranges(
    gap: Option<std::ops::Range<LineId>>,
    held_end: LineId,
    tail: &tililix_core::search::store::Tail,
    behind: bool,
) -> Vec<std::ops::Range<LineId>> {
    let tail_first = tail.first_line;
    let mut unread = vec![gap.unwrap_or(0..0), held_end.min(tail_first)..tail_first];
    if behind {
        let lines = tail.text.iter().filter(|&&b| b == b'\n').count();
        let tail_end = tail_first.saturating_add(LineId::try_from(lines).unwrap_or(LineId::MAX));
        unread.push(tail_end..LineId::MAX);
    }
    unread
}

#[cfg(test)]
mod unread_tests {
    use super::*;
    use tililix_core::search::store::Tail;

    #[test]
    fn a_copy_behind_leaves_the_lines_past_its_tail_unread() {
        let tail = Tail {
            first_line: 100,
            text: b"a\nb\nc".to_vec(),
        };
        let idle = unread_ranges(None, 100, &tail, false);
        assert!(idle.iter().all(|r| r.is_empty()), "up to date: {idle:?}");
        let behind = unread_ranges(None, 100, &tail, true);
        assert!(behind.contains(&(102..LineId::MAX)), "{behind:?}");
    }
}
