//! Sealed history as one joined line at a time, for a scanner that keeps its own copy.
//!
//! [`HistoryFeed`] reads lines through a [`HistorySnapshot`] with no lock, one decoded block per
//! step, and hands each line to a sink as it is finished. A line the size limit cut into pieces
//! is joined (the pieces' newlines removed) under its first piece's id; text over the per-line
//! cap is dropped and flagged. Nothing but the line in progress is held.

use crate::storage::{
    BlockCache, ClearEpoch, HistorySnapshot, LineId, LineResume, Pos, ReadError, ReadLimits,
    MAX_READ_BYTES,
};

/// What one [`HistoryFeed::step`] may take.
#[derive(Clone, Copy, Debug)]
pub struct FeedLimits {
    /// Stored lines read per step.
    pub step_lines: usize,
    /// Bytes read per step (one line is read whole or resumed on the next step).
    pub step_bytes: usize,
    /// Bytes of one joined line delivered; the rest is dropped and the line flagged `cut`.
    pub line_cap: usize,
}

impl FeedLimits {
    /// The host's defaults: 512 lines, 256 KiB, 64 MiB per line.
    pub const DEFAULT: FeedLimits = FeedLimits {
        step_lines: 512,
        step_bytes: 256 << 10,
        line_cap: 64 << 20,
    };
}

/// What the feed delivers to its sink.
#[derive(Debug)]
pub enum FeedEvent<'a> {
    /// One joined line; `cut` when `bytes` stops at the line cap.
    Line {
        /// The line's id (its first piece's).
        id: LineId,
        /// The text, without a newline.
        bytes: &'a [u8],
        /// The text was cut at the cap.
        cut: bool,
    },
    /// Stored lines whose text could not be read: they have no text.
    Skipped {
        /// First unreadable line.
        first: LineId,
        /// One past the last.
        end: LineId,
    },
}

/// Why a feed must be started again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    /// The history was erased: nothing already delivered is valid.
    Cleared,
    /// Lines the feed had not read were pruned: it moved to the first kept line.
    Pruned,
    /// The snapshot was revoked: take a new one.
    Revoked,
}

/// What a step ended with.
#[derive(Debug, PartialEq, Eq)]
pub enum FeedStep {
    /// Call again.
    More,
    /// Every sealed line of this snapshot was delivered.
    Done,
    /// See [`Restart`].
    Restart(Restart),
}

/// A forward walk over the sealed lines of a pane's history.
pub struct HistoryFeed {
    epoch: ClearEpoch,
    seen: u64,
    limits: FeedLimits,
    /// The stored line the next read starts in (or resumes inside).
    next: LineId,
    resume: LineResume,
    /// Text of the joined line in progress, and the id it will be delivered under.
    join: Vec<u8>,
    join_id: Option<LineId>,
    /// Length of `join` when the current stored line began: a `BadResume` rewinds to it.
    mark: usize,
    cut: bool,
    fed: u64,
    /// A corrupt range found after lines that precede it: those are read first (the read that
    /// found it returned nothing), then the range is reported and skipped.
    bad: Option<(LineId, LineId)>,
}

/// What reading one slice gave.
enum Slice {
    Read { more: bool },
    Stop(FeedStep),
}

impl HistoryFeed {
    /// A feed from line `from`; `seen` is the clear count `epoch` had when the snapshot was taken.
    pub fn new(epoch: ClearEpoch, seen: u64, from: LineId, limits: FeedLimits) -> HistoryFeed {
        HistoryFeed {
            epoch,
            seen,
            limits,
            next: from,
            resume: LineResume::default(),
            join: Vec::new(),
            join_id: None,
            mark: 0,
            cut: false,
            fed: 0,
            bad: None,
        }
    }

    /// The line the feed will read next.
    pub fn next_line(&self) -> LineId {
        self.next
    }

    /// Lines delivered so far.
    pub fn lines_fed(&self) -> u64 {
        self.fed
    }

    fn cleared(&self) -> bool {
        self.epoch.current() != self.seen
    }

    fn drop_line(&mut self) {
        self.join.clear();
        self.join_id = None;
        self.mark = 0;
        self.cut = false;
        self.resume = LineResume::default();
    }

    /// Reads one slice (at most one decoded block) and delivers the lines it finished.
    pub fn step(
        &mut self,
        hs: &HistorySnapshot,
        cache: &mut BlockCache,
        sink: &mut dyn FnMut(FeedEvent<'_>),
    ) -> FeedStep {
        if self.cleared() {
            return FeedStep::Restart(Restart::Cleared);
        }
        if hs.is_stale() {
            return FeedStep::Restart(Restart::Revoked);
        }
        if self.next < hs.first_line() {
            self.next = hs.first_line();
            self.drop_line();
            return FeedStep::Restart(Restart::Pruned);
        }
        if self.next >= hs.sealed_end() {
            return FeedStep::Done;
        }
        match self.slice(hs, cache, sink) {
            Slice::Read { more: true } => FeedStep::More,
            Slice::Read { more: false } => FeedStep::Done,
            Slice::Stop(s) => s,
        }
    }

    fn slice(
        &mut self,
        hs: &HistorySnapshot,
        cache: &mut BlockCache,
        sink: &mut dyn FnMut(FeedEvent<'_>),
    ) -> Slice {
        let mut max_lines = self.limits.step_lines.max(1);
        if let Some((bad_first, bad_end)) = self.bad {
            if self.next >= bad_first {
                // Everything before the corrupt range has been delivered: report it. A joined
                // line left open by earlier pieces is lost with it, so it is named too.
                self.bad = None;
                let first = self.join_id.map_or(bad_first, |j| j.min(bad_first));
                return self.skip(first, bad_end, sink);
            }
            let before = bad_first.get().saturating_sub(self.next.get());
            max_lines = max_lines.min(usize::try_from(before).unwrap_or(usize::MAX));
        }
        let limits = ReadLimits {
            max_lines,
            max_bytes: self.limits.step_bytes.clamp(1, MAX_READ_BYTES),
            max_blocks_decoded: 1,
        };
        let mut text = String::new();
        let read = hs.read_lines(
            Pos {
                line: self.next,
                off: 0,
            },
            &limits,
            self.resume,
            cache,
            &mut text,
        );
        let read = match read {
            Ok(r) => r,
            Err(ReadError::Revoked) => return Slice::Stop(FeedStep::Restart(Restart::Revoked)),
            Err(ReadError::Corrupt {
                first_line,
                end_line,
            }) => {
                let first = first_line.max(self.next);
                let end = end_line.max(first.saturating_add(1));
                if first > self.next {
                    // The read that found the bad block returned nothing of the lines before
                    // it: read those first (they are not corrupt), then report the range.
                    self.bad = Some((first, end));
                    return Slice::Read { more: true };
                }
                return self.skip(first, end, sink);
            }
            Err(ReadError::NotSealed { .. }) => return Slice::Stop(FeedStep::Done),
            Err(ReadError::BadResume) if self.resume != LineResume::default() => {
                self.join.truncate(self.mark);
                self.resume = LineResume::default();
                return Slice::Read { more: true };
            }
            Err(_) => {
                // A line that cannot be read at all: reported as skipped, never dropped silently
                // and never retried forever.
                let end = self.next.saturating_add(1);
                return self.skip(self.next, end, sink);
            }
        };
        let mut rest = text.as_str();
        let mut cur = self.next;
        while let Some(i) = rest.find('\n') {
            let (piece, tail) = rest.split_at(i);
            rest = tail.get(1..).unwrap_or_default();
            self.append(cur, piece);
            if self.cleared() {
                return Slice::Stop(FeedStep::Restart(Restart::Cleared));
            }
            let joined =
                cur.saturating_add(1) < hs.sealed_end() && hs.continues(cur).unwrap_or(false);
            cur = cur.saturating_add(1);
            self.mark = self.join.len();
            if joined {
                continue;
            }
            if let Some(id) = self.join_id.take() {
                sink(FeedEvent::Line {
                    id,
                    bytes: &self.join,
                    cut: self.cut,
                });
                self.fed = self.fed.saturating_add(1);
            }
            self.join.clear();
            self.mark = 0;
            self.cut = false;
        }
        if !rest.is_empty() {
            self.append(cur, rest);
        }
        self.next = read.next_line;
        self.resume = read.next;
        Slice::Read {
            // A read that moved nothing and is not waiting on a decode would repeat forever.
            more: read.decode_pending || read.lines > 0 || read.bytes > 0,
        }
    }

    /// Reports `first..end` as unreadable and moves past it, dropping any line in progress.
    fn skip(&mut self, first: LineId, end: LineId, sink: &mut dyn FnMut(FeedEvent<'_>)) -> Slice {
        if self.cleared() {
            return Slice::Stop(FeedStep::Restart(Restart::Cleared));
        }
        sink(FeedEvent::Skipped { first, end });
        self.next = end;
        self.drop_line();
        Slice::Read { more: true }
    }

    /// Appends text of the stored line `at` to the joined line, up to the cap.
    fn append(&mut self, at: LineId, text: &str) {
        if self.join_id.is_none() {
            self.join_id = Some(at);
        }
        let room = self.limits.line_cap.saturating_sub(self.join.len());
        let take = text.len().min(room);
        if take < text.len() {
            self.cut = true;
        }
        // `take` may split a scalar: back up to a boundary so the bytes stay valid UTF-8.
        let mut take = take;
        while take > 0 && !text.is_char_boundary(take) {
            take = take.saturating_sub(1);
        }
        let bytes = text.as_bytes().get(..take).unwrap_or_default();
        if self.join.try_reserve(bytes.len()).is_ok() {
            self.join.extend_from_slice(bytes);
        } else {
            self.cut = true;
        }
    }
}
