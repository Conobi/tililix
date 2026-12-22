//! What the maintainer reads: the probe of a pane's history and a reader over it that holds no lock.
//!
//! The maintainer names lines by plain `u64`s (the search store's ids); the engine has its own
//! `LineId`. Both count the same lines, so ids convert both ways with [`eid`] and [`raw_of`].

use tililix_core::search::store::LineId as RawLine;
use tililix_engine::storage::{
    BlockCache, ClearEpoch, HistorySnapshot, LineId as EngineLine, LineRead, LineResume, Notice,
    NoticeKind, Pos, ReadError, ReadLimits, ScreenKey, ScreenLines, ScreenSet,
};

/// The engine id of a maintainer line.
pub(super) fn eid(raw: RawLine) -> EngineLine {
    EngineLine::ORIGIN.saturating_add(raw.saturating_sub(EngineLine::ORIGIN.get()))
}

/// The maintainer id of an engine line.
pub(super) fn raw_of(id: EngineLine) -> RawLine {
    id.get()
}

/// The numbers one turn plans from; taken under the lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Probe {
    /// The oldest stored line.
    pub first_line: RawLine,
    /// One past the newest stored line; the live rows start here.
    pub end_line: RawLine,
    /// One past the last sealed line: lines below it are read from the snapshot.
    pub sealed_end: RawLine,
    /// Bytes of sealed blocks.
    pub stored_bytes: u64,
}

/// What a notice asks of the copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Mapped {
    /// Lines from this one on were rewritten: cut the copy back to it and read again.
    CutBack(RawLine),
    /// Lines below this one are gone.
    DropOld(RawLine),
    /// Everything the copy holds may be erased history.
    Clear,
}

/// Notices to copy steps. A thaw rewrites lines from its first one on, so the copy is cut back
/// to it and read again; `lost` (the queue overflowed) clears, since what changed is unknown.
pub(super) fn map_notices(notices: &[Notice], lost: bool) -> Vec<Mapped> {
    let mut out = Vec::with_capacity(notices.len().saturating_add(usize::from(lost)));
    if lost {
        out.push(Mapped::Clear);
    }
    for n in notices {
        out.push(match n.kind {
            NoticeKind::Thawed => Mapped::CutBack(raw_of(n.lines.start)),
            NoticeKind::Pruned => Mapped::DropOld(raw_of(n.lines.end)),
            // `Cleared`, and any kind added later: what changed is unknown.
            _ => Mapped::Clear,
        });
    }
    out
}

/// Owned views of one pane's lines, readable without the lock.
pub(super) struct Source {
    snap: HistorySnapshot,
    mem: Option<ScreenLines>,
    pub(super) probe: Probe,
    epoch: ClearEpoch,
    seen: u64,
}

impl Source {
    /// Takes the views under the caller's lock: O(1) for the snapshot, one bounded copy of the
    /// unsealed tail (`tail_cap` bytes at most) for the rest.
    pub(super) fn open(set: &mut ScreenSet, epoch: ClearEpoch, tail_cap: usize) -> Source {
        let seen = epoch.current();
        let snap = set.get_mut(ScreenKey::Primary).history();
        let screen = set.get(ScreenKey::Primary);
        let st = screen.history_state();
        let mem = screen
            .lines_from(set.tables(), st.sealed_end, tail_cap)
            .ok();
        Source {
            snap,
            mem,
            probe: Probe {
                first_line: raw_of(st.first_line),
                end_line: raw_of(st.frozen_end),
                sealed_end: raw_of(st.sealed_end),
                stored_bytes: st.stored_bytes,
            },
            epoch,
            seen,
        }
    }

    /// Whether a clear came in after this source was taken, or its snapshot was revoked: its
    /// text may be erased history and must not be stored or answered from.
    pub(super) fn stale(&self) -> bool {
        self.epoch.current() != self.seen || self.snap.is_stale()
    }

    /// The clear count this source was taken at.
    pub(super) fn seen(&self) -> u64 {
        self.seen
    }

    /// The clear handle this source was taken with.
    pub(super) fn epoch(&self) -> ClearEpoch {
        self.epoch.clone()
    }

    /// The unsealed copy stopped short of the stored lines (the byte bound): lines past it, and
    /// the tail, cannot be read until more of them are sealed.
    pub(super) fn copy_cut(&self) -> bool {
        self.mem
            .as_ref()
            .is_none_or(|m| raw_of(m.bounds().end_line) < self.probe.end_line)
    }

    /// Cells of the stored line `line` as the unsealed copy holds it; `None` when it is not there.
    pub(super) fn tail_line_cells(&self, line: RawLine) -> Option<u32> {
        self.mem.as_ref()?.line_cells(eid(line)).ok().flatten()
    }

    /// Whether `read` (started anywhere) reached the end of the lines the source holds.
    pub(super) fn reached_end(&self, read: &LineRead) -> bool {
        let end = self
            .mem
            .as_ref()
            .map_or(self.probe.end_line, |m| raw_of(m.bounds().end_line));
        !read.decode_pending && raw_of(read.next_line) >= end
    }

    /// Whether the stored line `line` continues in the next one (a line the engine cut at its
    /// size limit is stored as pieces).
    pub(super) fn continues(&self, line: RawLine) -> Result<bool, ReadError> {
        if line < self.probe.sealed_end {
            self.snap.continues(eid(line))
        } else if let Some(mem) = &self.mem {
            mem.continues(eid(line))
        } else {
            Err(self.not_sealed())
        }
    }

    /// Limits-bounded text of lines from `at` on (resumed inside `at` by `resume`) into `out`.
    /// Lines below `sealed_end` come from the snapshot, the rest from the unsealed copy.
    pub(super) fn read(
        &self,
        at: RawLine,
        resume: Option<LineResume>,
        limits: &ReadLimits,
        cache: &mut BlockCache,
        out: &mut String,
    ) -> Result<LineRead, ReadError> {
        let pos = Pos {
            line: eid(at),
            off: 0,
        };
        let resume = resume.unwrap_or_default();
        if at < self.probe.sealed_end {
            self.snap.read_lines(pos, limits, resume, cache, out)
        } else if let Some(mem) = &self.mem {
            mem.read_lines(pos, limits, resume, cache, out)
        } else {
            Err(self.not_sealed())
        }
    }

    fn not_sealed(&self) -> ReadError {
        ReadError::NotSealed {
            first_line: eid(self.probe.sealed_end),
            end_line: eid(self.probe.end_line),
        }
    }
}

/// The alternate screen as search text: logical lines joined, each named by the screen row where
/// it starts.
#[derive(Debug, Default)]
pub(super) struct AltLines {
    /// Lowercase text, a `\n` after each line.
    pub(super) text: Vec<u8>,
    /// First screen row of each line of `text`.
    pub(super) firsts: Vec<u64>,
}

/// Reads the alternate screen's lines under the caller's lock, at most `cap_bytes` of them;
/// `None` when the screen has no readable lines.
pub(super) fn alt_lines(
    set: &ScreenSet,
    cap_bytes: usize,
    cache: &mut BlockCache,
) -> Option<AltLines> {
    let screen = set.get(ScreenKey::Alternate);
    let mut keys = Vec::new();
    screen.live_keys(&mut keys);
    let first = keys.first()?.line;
    let lines = screen.lines_from(set.tables(), first, cap_bytes).ok()?;
    let mut out = AltLines::default();
    let mut last = None;
    for (row, key) in keys.iter().enumerate() {
        if last == Some(key.line) {
            continue; // a continuation row of the same logical line
        }
        last = Some(key.line);
        let mut s = String::new();
        lines
            .read_lines(
                Pos {
                    line: key.line,
                    off: 0,
                },
                &ReadLimits {
                    max_lines: 1,
                    max_bytes: cap_bytes,
                    max_blocks_decoded: 1,
                },
                LineResume::default(),
                cache,
                &mut s,
            )
            .ok()?;
        out.firsts.push(u64::try_from(row).unwrap_or(u64::MAX));
        out.text
            .extend_from_slice(s.trim_end_matches('\n').as_bytes());
        out.text.push(b'\n');
    }
    out.text.make_ascii_lowercase();
    Some(out)
}

/// A pane's `Term` fed with `text`, and the source of its history, for the unit tests.
#[cfg(test)]
pub(super) mod testing {
    use tililix_engine::storage::batch::{MaintainBudget, WorkRemaining};

    use super::*;
    use crate::term::{Term, TermConfig};

    /// An 80-column terminal with a large scrollback holding everything `feed` printed.
    pub(in crate::maintainer) fn term_with(feed: &[u8]) -> Term {
        let mut t = Term::new(TermConfig {
            scrollback_lines: 100_000,
            ..TermConfig::test(24, 80)
        })
        .expect("term");
        let mut at = 0;
        while at < feed.len() {
            let end = feed.len().min(at + (64 << 10));
            assert_eq!(t.feed(&feed[at..end]).consumed, end - at);
            at = end;
        }
        while t.maintain(MaintainBudget::IDLE) != WorkRemaining::NONE {}
        t
    }

    /// The source of `t` as a turn would open it.
    pub(in crate::maintainer) fn source_of(t: &mut Term) -> Source {
        let e = t.engine_mut();
        let epoch = e.clear_epoch_handle();
        Source::open(e.screens_mut(), epoch, 4 << 20)
    }
}

#[cfg(test)]
mod tests {
    use tililix_engine::storage::{BlockCache, NoticeRegion, DEFAULT_CACHE_BYTES};

    use super::testing::{source_of, term_with};
    use super::*;

    fn notice(kind: NoticeKind, from: u64, to: u64) -> Notice {
        let base = EngineLine::ORIGIN;
        Notice {
            region: NoticeRegion::Main,
            lines: base.saturating_add(from)..base.saturating_add(to),
            epoch: 0,
            kind,
        }
    }

    const ORIGIN: u64 = 1 << 48;

    #[test]
    fn ids_convert_both_ways() {
        let raw = EngineLine::ORIGIN.get() + 12_345;
        assert_eq!(raw_of(eid(raw)), raw);
    }

    #[test]
    fn a_thawed_notice_cuts_the_copy_back_to_its_first_line() {
        let n = notice(NoticeKind::Thawed, 10, 14);
        assert_eq!(map_notices(&[n], false), vec![Mapped::CutBack(ORIGIN + 10)]);
    }

    #[test]
    fn a_pruned_notice_drops_old_lines_up_to_the_range_end() {
        let n = notice(NoticeKind::Pruned, 3, 9);
        assert_eq!(map_notices(&[n], false), vec![Mapped::DropOld(ORIGIN + 9)]);
    }

    #[test]
    fn a_cleared_notice_and_an_overflowed_queue_both_clear_the_copy() {
        assert_eq!(
            map_notices(&[notice(NoticeKind::Cleared, 0, 0)], false),
            vec![Mapped::Clear]
        );
        assert_eq!(map_notices(&[], true), vec![Mapped::Clear]);
    }

    #[test]
    fn a_source_reads_sealed_and_unsealed_lines_through_one_call() {
        let mut feed = String::new();
        for n in 0..100_000 {
            feed.push_str(&format!("line {n}\r\n"));
        }
        let mut t = term_with(feed.as_bytes());
        let src = source_of(&mut t);
        assert!(src.probe.sealed_end > src.probe.first_line, "a sealed part");
        assert!(
            src.probe.end_line > src.probe.sealed_end,
            "an unsealed part"
        );
        let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
        let mut out = String::new();
        let mut at = src.probe.first_line;
        while at < src.probe.end_line {
            let mut s = String::new();
            let r = src
                .read(
                    at,
                    None,
                    &ReadLimits {
                        max_lines: usize::try_from((src.probe.end_line - at).min(50)).unwrap_or(50),
                        max_bytes: 64 << 10,
                        max_blocks_decoded: 1,
                    },
                    &mut cache,
                    &mut s,
                )
                .expect("read");
            out.push_str(&s);
            at = raw_of(r.next_line);
        }
        assert!(out.starts_with("line "), "from the first line");
        assert_eq!(
            out.matches('\n').count() as u64,
            src.probe.end_line - src.probe.first_line
        );
    }
}
