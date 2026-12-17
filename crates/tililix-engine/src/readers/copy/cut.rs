//! The cut: what the lock freezes (the clear epoch, a snapshot, the unsealed tail's text) and the
//! reads that finish the copy off the lock.

use super::emit::PlainEmitter;
use super::scrub::REPLACE_REORDER_CONTROLS;
use super::walk::Walker;
use super::{map_read, CopyError};
use crate::readers::selection::{Selection, Synced};
use crate::storage::freeze::id_of;
use crate::storage::{
    BlockCache, ClearEpoch, HistorySnapshot, LineRead, LineResume, Pos, ReadError, ReadLimits,
    ScreenKey, ScreenSet, MAX_READ_BYTES,
};

/// The caps one copy runs under; the defaults are the module constants.
#[derive(Clone, Copy, Debug)]
pub struct CopyLimits {
    /// Output bytes.
    pub max_bytes: usize,
    /// Lines walked.
    pub max_lines: u64,
    /// Bytes per off-lock read.
    pub slice_bytes: usize,
    /// Snapshot renewals.
    pub renew_max: u32,
    /// Bytes of unsealed text one lock hold copies.
    pub tail_bytes: usize,
}

impl Default for CopyLimits {
    fn default() -> CopyLimits {
        CopyLimits {
            max_bytes: super::COPY_MAX_BYTES,
            max_lines: super::COPY_MAX_LINES,
            slice_bytes: super::COPY_SLICE_BYTES,
            renew_max: super::RENEW_MAX,
            tail_bytes: super::CUT_TAIL_BYTES,
        }
    }
}

/// The sealed part: lines `next..=last` read from a snapshot, slice by slice.
struct Sealed {
    snap: HistorySnapshot,
    /// `sealed_end` of the snapshot at the cut.
    end: u64,
    last: Pos,
    next: Pos,
    resume: LineResume,
    done: bool,
    /// The seam to the tail was written (once, however many renewals).
    joined: bool,
}

/// One cut of the unsealed part, read under the lock: text, the lines whose end is a seam, and
/// the line ends storage reported.
struct Tail {
    text: String,
    first_line: u64,
    soft: Vec<u64>,
    expect_nl: usize,
    /// Where the next cut starts when the range goes on past this one.
    more: Option<Pos>,
    fed: bool,
}

/// What one pass of `read` ended with.
pub(super) enum Step {
    Done(Option<String>),
    Revoked {
        cleared: bool,
    },
    /// The range goes on past the tail cut: the lock must be taken for the next one.
    NeedsCut,
}

/// What `renew` and `cut_more` found.
#[derive(PartialEq, Eq, Debug)]
pub(super) enum Renewed {
    Ready,
    Discard,
}

/// A selection frozen for copying. `Send`: it owns a snapshot (`Send + Sync`), copied text and
/// plain data, and no reference to the engine.
pub struct CopyCut {
    key: ScreenKey,
    clear: ClearEpoch,
    clear_epoch: u64,
    tail_epoch: u64,
    last: Pos,
    sealed: Option<Sealed>,
    tail: Option<Tail>,
    walker: Walker<PlainEmitter>,
    buf: String,
    limits: CopyLimits,
}

/// What `parts` froze for the range from one position on.
type Parts = (Option<Sealed>, Option<Tail>);

impl CopyCut {
    /// Under the lock; see [`CopyCut::take_with`].
    pub fn take(set: &mut ScreenSet, sel: &mut Selection) -> Result<Option<CopyCut>, CopyError> {
        CopyCut::take_with(set, sel, CopyLimits::default())
    }

    /// Syncs `sel`, then freezes its span: the clear epoch, a snapshot when the span reaches sealed
    /// history, and the first cut of the text at or after `sealed_end`. `None`: no selection, or
    /// it was cleared. The lock hold is bounded: one cut copies at most `limits.tail_bytes` of
    /// closed tail lines (the live rows are small); a longer tail is cut again by `copy`.
    pub fn take_with(
        set: &mut ScreenSet,
        sel: &mut Selection,
        limits: CopyLimits,
    ) -> Result<Option<CopyCut>, CopyError> {
        let active = set.active_key();
        if sel.sync(set, active) == Synced::Cleared {
            return Ok(None);
        }
        let Some((first, last)) = sel.span() else {
            return Ok(None);
        };
        let key = sel.screen();
        let (state, clear) = {
            let s = set.get(key);
            (s.history_state(), s.clear_epoch_handle())
        };
        let (sealed, tail) = parts(set, key, first, last, &limits)?;
        if sealed.is_none() && tail.is_none() {
            return Ok(None);
        }
        Ok(Some(CopyCut {
            key,
            clear_epoch: clear.current(),
            clear,
            tail_epoch: state.tail_epoch,
            last,
            sealed,
            tail,
            walker: Walker::new(PlainEmitter::default(), limits, REPLACE_REORDER_CONTROLS),
            buf: String::new(),
            limits,
        }))
    }
}

/// Freezes the range `first..=last` of screen `key`: a snapshot for the part below `sealed_end`
/// and one bounded cut of the text from there on. `(None, None)` when nothing is left of it.
fn parts(
    set: &mut ScreenSet,
    key: ScreenKey,
    first: Pos,
    last: Pos,
    limits: &CopyLimits,
) -> Result<Parts, CopyError> {
    let state = set.get(key).history_state();
    let first = if first.line < state.first_line {
        Pos {
            line: state.first_line,
            off: 0,
        }
    } else {
        first
    };
    if first > last {
        return Ok((None, None));
    }
    let sealed_end = state.sealed_end.get();
    let sealed = if first.line.get() < sealed_end {
        let snap = set.get_mut(key).history();
        if snap.sealed_end().get() != sealed_end {
            return Err(CopyError::Unreadable);
        }
        let end_last = if last.line.get() < sealed_end {
            last
        } else {
            Pos {
                line: id_of(sealed_end.saturating_sub(1)),
                off: u32::MAX,
            }
        };
        Some(Sealed {
            snap,
            end: sealed_end,
            last: end_last,
            next: first,
            resume: LineResume::default(),
            done: false,
            joined: false,
        })
    } else {
        None
    };
    let tail = if last.line.get() >= sealed_end {
        let from = if first.line.get() >= sealed_end {
            first
        } else {
            Pos {
                line: id_of(sealed_end),
                off: 0,
            }
        };
        Some(cut_tail(set, key, from, last, sealed_end, limits)?)
    } else {
        None
    };
    Ok((sealed, tail))
}

/// One cut of the closed tail, open line, pending rows and live rows from `first` on: at most
/// `limits.tail_bytes` of closed lines are copied under the lock, so the hold is bounded.
fn cut_tail(
    set: &ScreenSet,
    key: ScreenKey,
    first: Pos,
    last: Pos,
    sealed_end: u64,
    limits: &CopyLimits,
) -> Result<Tail, CopyError> {
    let screen = set.get(key);
    let frozen_end = screen.history_state().frozen_end.get();
    let lines = screen
        .lines_from(set.tables(), first.line, limits.tail_bytes)
        .map_err(map_read)?;
    let b = lines.bounds();
    if b.sealed_end.get() != sealed_end {
        return Err(CopyError::Unreadable);
    }
    let mut tail = Tail {
        text: String::new(),
        first_line: first.line.get(),
        soft: Vec::new(),
        expect_nl: 0,
        more: None,
        fed: false,
    };
    if first.line >= b.end_line {
        return Ok(tail);
    }
    let lim = ReadLimits {
        max_lines: usize::MAX,
        max_bytes: limits.max_bytes.min(MAX_READ_BYTES),
        max_blocks_decoded: 1,
    };
    // The tail is in memory: the cache is never asked to decode.
    let mut cache = BlockCache::new(0);
    let lr = lines
        .read_cells(
            first,
            last,
            &lim,
            LineResume::default(),
            &mut cache,
            &mut tail.text,
        )
        .map_err(map_read)?;
    let (next, end, last_raw) = (lr.next_line.get(), b.end_line.get(), last.line.get());
    let last_done = next > last_raw;
    // A copy cut short by the budget ends at `end` below the closed tail's end.
    let cut_short = end < frozen_end;
    if lr.next.byte != 0 || (!last_done && next < end) {
        return Err(CopyError::TooLarge {
            limit: limits.max_bytes,
        });
    }
    if !last_done && cut_short {
        tail.more = Some(Pos {
            line: lr.next_line,
            off: 0,
        });
    }
    let completed = next.saturating_sub(first.line.get());
    tail.expect_nl = usize::try_from(completed.saturating_sub(u64::from(last_done)))
        .map_err(|_| CopyError::Unreadable)?;
    for l in first.line.get()..next {
        if lines.continues(id_of(l)).map_err(map_read)? {
            tail.soft.push(l);
        }
    }
    Ok(tail)
}

/// Whether a read advanced: it wrote text, finished a line or moved the resume point.
fn progressed(from_line: u64, resume: LineResume, lr: &LineRead) -> bool {
    lr.lines != 0 || lr.bytes != 0 || lr.next != resume || lr.next_line.get() != from_line
}

impl CopyCut {
    fn cleared(&self) -> bool {
        self.clear.current() != self.clear_epoch
    }

    /// Sealed lines left to read: the figure the host compares with `COPY_INLINE_LINES`.
    pub fn sealed_lines(&self) -> u64 {
        self.sealed.as_ref().map_or(0, |s| {
            if s.done {
                0
            } else {
                s.last
                    .line
                    .get()
                    .saturating_sub(s.next.line.get())
                    .saturating_add(1)
            }
        })
    }

    /// Whether the unsealed text goes on past the cut taken: `finish` cannot read it (it has no
    /// lock), so a host with such a cut runs `copy` instead.
    pub fn tail_pending(&self) -> bool {
        self.tail.as_ref().is_some_and(|t| t.more.is_some())
    }

    /// Off the lock, one pass; any revocation, and a tail that needs another cut, is
    /// `Err(Retry)`. The text of a clear is never returned.
    pub fn finish(mut self, cache: &mut BlockCache) -> Result<Option<String>, CopyError> {
        match self.read(cache)? {
            Step::Done(t) => Ok(t),
            Step::Revoked { .. } | Step::NeedsCut => Err(CopyError::Retry),
        }
    }

    pub(super) fn read(&mut self, cache: &mut BlockCache) -> Result<Step, CopyError> {
        if self.cleared() {
            return Ok(Step::Revoked { cleared: true });
        }
        match self.read_sealed(cache) {
            Err(CopyError::Retry) => {
                return Ok(Step::Revoked {
                    cleared: self.cleared(),
                })
            }
            r => r?,
        }
        if let Some(t) = self.tail.as_mut() {
            if !t.fed {
                let soft = &mut |l: u64| Ok(t.soft.binary_search(&l).is_ok());
                self.walker.feed(t.first_line, &t.text, t.expect_nl, soft)?;
                t.fed = true;
                t.text = String::new();
            }
            if t.more.is_some() {
                return Ok(Step::NeedsCut);
            }
        }
        Ok(self.deliver())
    }

    /// The last word on a copy: text read before a clear that landed during the read is dropped
    /// here, so the epoch is compared once more right before the text leaves the cut.
    fn deliver(&mut self) -> Step {
        if self.cleared() {
            return Step::Revoked { cleared: true };
        }
        let text = std::mem::replace(
            &mut self.walker,
            Walker::new(
                PlainEmitter::default(),
                self.limits,
                REPLACE_REORDER_CONTROLS,
            ),
        )
        .finish();
        Step::Done(if text.is_empty() { None } else { Some(text) })
    }

    fn read_sealed(&mut self, cache: &mut BlockCache) -> Result<(), CopyError> {
        let Some(s) = self.sealed.as_mut() else {
            return Ok(());
        };
        let slice = self.limits.slice_bytes.clamp(1, MAX_READ_BYTES);
        let lim = ReadLimits {
            max_lines: usize::MAX,
            max_bytes: slice,
            max_blocks_decoded: 1,
        };
        while !s.done {
            if self.clear.current() != self.clear_epoch {
                return Err(CopyError::Retry);
            }
            self.buf.clear();
            let from = s.next;
            let lr = s
                .snap
                .read_cells(from, s.last, &lim, s.resume, cache, &mut self.buf)
                .map_err(|e| match e {
                    ReadError::Revoked => CopyError::Retry,
                    e => map_read(e),
                })?;
            if !progressed(from.line.get(), s.resume, &lr) {
                return Err(CopyError::Unreadable);
            }
            let next = lr.next_line.get();
            let completed = next.saturating_sub(from.line.get());
            let last_done = next > s.last.line.get();
            let expect = usize::try_from(completed.saturating_sub(u64::from(last_done)))
                .map_err(|_| CopyError::Unreadable)?;
            let snap = &s.snap;
            self.walker
                .feed(from.line.get(), &self.buf, expect, &mut |l| {
                    snap.continues(id_of(l))
                })?;
            s.resume = lr.next;
            if last_done {
                s.done = true;
            } else if lr.next_line != from.line {
                s.next = Pos {
                    line: lr.next_line,
                    off: 0,
                };
            }
        }
        if !s.joined && self.tail.is_some() {
            let (last, snap) = (s.last.line.get(), &s.snap);
            self.walker
                .end_line(last, &mut |l| snap.continues(id_of(l)))?;
        }
        s.joined = true;
        Ok(())
    }

    /// Under the lock, after `read` reported a revocation by the held-memory cap: a fresh snapshot,
    /// the same text. Lines pruned meanwhile and not yet read are lost, as for any reader.
    pub(super) fn renew(&mut self, set: &mut ScreenSet) -> Renewed {
        if self.cleared() {
            return Renewed::Discard;
        }
        let Some(s) = self.sealed.as_mut() else {
            return Renewed::Ready;
        };
        let snap = set.get_mut(self.key).history();
        // Sealed history only grows or is pruned from the front: a retreat means the text under
        // the cut changed, so the copy starts again.
        if snap.sealed_end().get() < s.end {
            return Renewed::Discard;
        }
        let floor = snap.first_line().get();
        if s.next.line.get() < floor {
            if s.resume.byte > 0 {
                self.walker.abandon();
            }
            s.resume = LineResume::default();
            s.next = Pos {
                line: id_of(floor),
                off: 0,
            };
            s.done = floor > s.last.line.get();
        }
        s.snap = snap;
        Renewed::Ready
    }

    /// Under the lock, after `read` said `NeedsCut`: the next cut of the unsealed text. Lines
    /// sealed since the last cut come back as a sealed part of a new snapshot.
    pub(super) fn cut_more(&mut self, set: &mut ScreenSet) -> Result<Renewed, CopyError> {
        let Some(more) = self.tail.as_ref().and_then(|t| t.more) else {
            return Ok(Renewed::Ready);
        };
        let state = set.get(self.key).history_state();
        if self.cleared() || state.tail_epoch != self.tail_epoch {
            return Ok(Renewed::Discard);
        }
        if more.line < state.first_line {
            self.walker.abandon();
        }
        let (sealed, tail) = parts(set, self.key, more, self.last, &self.limits)?;
        let progressed = tail
            .as_ref()
            .is_none_or(|t| t.more.is_none_or(|m| m.line > more.line));
        if !progressed {
            return Err(CopyError::Unreadable);
        }
        self.sealed = sealed;
        self.tail = tail;
        Ok(Renewed::Ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(lines: usize, bytes: usize, next: LineResume, line: u64) -> LineRead {
        LineRead {
            lines,
            bytes,
            next_line: id_of(line),
            next,
            decode_pending: false,
        }
    }

    #[test]
    fn a_read_that_moves_nothing_is_not_progress() {
        let r = LineResume::default();
        let l = id_of(5).get();
        assert!(!progressed(l, r, &read(0, 0, r, 5)));
        assert!(progressed(l, r, &read(0, 1, r, 5)));
        assert!(progressed(l, r, &read(1, 0, r, 6)));
        assert!(progressed(l, r, &read(0, 0, LineResume { byte: 3 }, 5)));
    }

    /// A hit on a cell of a fresh pane's live rows.
    fn hit(rig: &crate::engine::rig::Rig, row: u16, col: u16) -> crate::readers::selection::Hit {
        let s = rig.screens().get(ScreenKey::Primary);
        crate::readers::selection::Hit::new(
            usize::from(row),
            usize::from(col),
            s.row_uid(row),
            s.pos_of_cell(row, col).expect("a cell"),
            s.live_epoch(),
        )
    }

    #[test]
    fn a_clear_that_lands_after_the_reads_drops_the_text() {
        use crate::engine::rig::Rig;
        use crate::readers::selection::Granularity::Char;
        let mut rig = Rig::new(5, 20);
        rig.feed(b"alpha\r\nbeta");
        let (a, b) = (hit(&rig, 0, 0), hit(&rig, 1, 3));
        let mut cache = BlockCache::new(crate::storage::DEFAULT_CACHE_BYTES);
        let key = ScreenKey::Primary;
        let mut sel = Selection::start(rig.screens_mut(), key, a, Char, &mut cache).expect("start");
        sel.extend(rig.screens_mut(), b, Char, &mut cache)
            .expect("extend");
        let take = |rig: &mut Rig, sel: &mut Selection| {
            CopyCut::take_with(rig.screens_mut(), sel, CopyLimits::default())
                .expect("a cut")
                .expect("a span")
        };
        let mut whole = take(&mut rig, &mut sel);
        assert!(matches!(whole.read(&mut cache), Ok(Step::Done(Some(_)))));
        // the epoch moves after the last read and before the text is handed over
        let mut late = take(&mut rig, &mut sel);
        late.read_sealed(&mut cache).expect("no sealed part");
        rig.feed(b"\x1b[3J");
        assert!(matches!(late.deliver(), Step::Revoked { cleared: true }));
        sel.release(rig.screens_mut());
    }
}
