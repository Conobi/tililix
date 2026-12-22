//! Reading lines from the terminal into a reused buffer, slice by slice.
//!
//! A [`LineJob`] follows the engine's resume token across lock turns, so a
//! line longer than one slice (or one turn) is read in pieces and stored once
//! whole. Text is lowercased as it arrives: the copy and the scan expect it.

use std::time::Duration;

use memchr::{memchr, memrchr};
use tililix_core::search::schedule::{SLICE_CELLS, SLICE_MIN_ROWS, SLICE_START_ROWS, SLICE_TARGET};
use tililix_core::search::store::LineId;
use tililix_engine::storage::{BlockCache, LineResume, ReadError, ReadLimits, MAX_READ_BYTES};

use super::source::{raw_of, Source};

/// Most bytes one line keeps, whichever job reads it (append, fill or edit);
/// the rest of a longer line is read and dropped. Fill and edit blocks need
/// whole lines, so none of the jobs can keep more.
pub(super) const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;

/// Most bytes an edit's new text may buffer before the copy is rebuilt
/// instead of spliced. A splice holds the text plus the part it replaces
/// and the rebuilt chunks (about three times the range), and a rewrite
/// spanning the history (a prompt whose start is far back) is not worth
/// that: the rebuild is read slice by slice and stored in blocks. The same
/// figure as a backward-fill block, so no pass over the copy is bigger.
pub(super) const MAX_EDIT_BYTES: usize = 4 * 1024 * 1024;

/// The most bytes one `read_lines` call may write: one slice of cells.
pub(super) const SLICE_BYTES: usize = SLICE_CELLS as usize;

const _: () = assert!(SLICE_BYTES <= MAX_READ_BYTES);

/// How many lines a slice reads, learned from what the last ones cost.
///
/// A read has a fixed cost per call, so slices never go below
/// [`SLICE_MIN_ROWS`]; above it they are sized to [`SLICE_TARGET`].
#[derive(Debug)]
pub(super) struct Sizer {
    nanos_per_line: Option<f64>,
}

impl Sizer {
    /// Starts with [`SLICE_START_ROWS`] lines per slice.
    pub(super) fn new() -> Self {
        Sizer {
            nanos_per_line: None,
        }
    }

    /// Lines for the next slice on a terminal `cols` wide.
    pub(super) fn lines(&self, cols: u16) -> usize {
        let cap = (SLICE_CELLS / u64::from(cols.max(1))).max(SLICE_MIN_ROWS);
        let want = match self.nanos_per_line {
            None => SLICE_START_ROWS,
            Some(n) if n <= 0.0 => cap,
            Some(n) => (SLICE_TARGET.as_nanos() as f64 / n) as u64,
        };
        want.clamp(SLICE_MIN_ROWS, cap) as usize
    }

    /// Records that `lines` took `took`.
    pub(super) fn note(&mut self, lines: u64, took: Duration) {
        if lines == 0 {
            return;
        }
        let sample = took.as_nanos() as f64 / lines as f64;
        self.nanos_per_line = Some(match self.nanos_per_line {
            None => sample,
            Some(old) => old * 0.7 + sample * 0.3,
        });
    }
}

/// One forward read of lines `next..`: whole lines pile up in `buf`; a line
/// the slices did not finish waits behind them, with its resume token.
#[derive(Debug, Default)]
pub(super) struct LineJob {
    /// The line the next call reads (the unfinished one, if any).
    pub(super) next: LineId,
    /// Where inside `next` the read goes on; an engine offset, valid at every width.
    resume: Option<LineResume>,
    /// Whole lines, then the unfinished line's text so far.
    pub(super) buf: Vec<u8>,
    /// The unfinished line passed the cap; its rest is dropped.
    discarding: bool,
    /// Bytes of the unfinished line read so far, including those its caller
    /// already drained from `buf`.
    open_len: usize,
    /// The next slice probably starts by decoding a compressed page, which
    /// costs about a millisecond whatever the slice: it is kept small.
    decode_next: bool,
    /// Pieces of the joined line in `buf` whose newline was dropped: each of
    /// them still ends one maintainer line, as an empty one after the joined
    /// line, so the store's consecutive ids keep holding.
    deferred: u64,
    /// The first engine line of the unfinished joined line, if there is one.
    open_at: Option<LineId>,
}

/// What one slice did.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Pulled {
    /// Lines finished by this slice, the empty ones standing for further pieces included.
    pub(super) lines: u64,
    /// The slice moved the read forward.
    pub(super) progressed: bool,
    /// The next slice starts by decoding a compressed page, about a
    /// millisecond: it belongs in a new lock turn.
    pub(super) page_boundary: bool,
    /// A line passed the cap in this slice: its rest is dropped.
    pub(super) cut: bool,
}

impl LineJob {
    /// A job that starts reading at line `at`, reusing `buf`'s allocation.
    pub(super) fn restart(&mut self, at: LineId) {
        self.next = at;
        self.decode_next = true;
        self.buf.clear();
        self.reset_resume();
    }

    /// Drops the resume token: the next call starts a line at its beginning.
    pub(super) fn reset_resume(&mut self) {
        self.resume = None;
        self.discarding = false;
        self.open_len = 0;
        self.deferred = 0;
        self.open_at = None;
    }

    /// The line the stored copy must end at for this job to go on: the start
    /// of the unfinished joined line, else `next`.
    pub(super) fn start(&self) -> LineId {
        self.open_at.unwrap_or(self.next)
    }

    /// Whether the next slice should be the smallest: see `decode_next`.
    pub(super) fn decodes_next(&self) -> bool {
        self.decode_next
    }

    /// Bytes of whole lines in `buf`.
    pub(super) fn whole(&self) -> usize {
        memrchr(b'\n', &self.buf).map_or(0, |i| i + 1)
    }

    /// Removes the first `n` bytes of whole lines, keeping the unfinished
    /// line (moved to the front).
    pub(super) fn consume(&mut self, n: usize) {
        self.buf.drain(..n);
    }

    /// Reads one slice of lines up to (not including) line `until`.
    ///
    /// `max_lines` and `max_bytes` bound the slice. The text is lowercased
    /// and a line past `max_line` bytes is cut there ([`Pulled::cut`]). A line
    /// the engine stored as several pieces is joined: the pieces' newlines are
    /// dropped, and the empty lines that keep the ids consecutive follow the joined
    /// line once it ends.
    pub(super) fn pull(
        &mut self,
        src: &Source,
        cache: &mut BlockCache,
        until: LineId,
        max_lines: usize,
        max_bytes: usize,
        max_line: usize,
    ) -> Result<Pulled, ReadError> {
        let want = usize::try_from(until.saturating_sub(self.next))
            .unwrap_or(usize::MAX)
            .min(max_lines);
        if want == 0 {
            return Ok(Pulled::default());
        }
        let at = self.next;
        self.open_at.get_or_insert(at);
        let mut text = String::new();
        let read = src.read(
            at,
            self.resume,
            &ReadLimits {
                max_lines: want,
                max_bytes: max_bytes.clamp(1, MAX_READ_BYTES),
                max_blocks_decoded: 1,
            },
            cache,
            &mut text,
        )?;
        let before = self.buf.len();
        self.append_joined(src, at, text.as_bytes())?;
        self.buf[before..].make_ascii_lowercase();
        let progressed = read.bytes > 0 || raw_of(read.next_line) > at;
        if self.discarding {
            match memchr(b'\n', &self.buf[before..]) {
                Some(nl) => {
                    self.buf.drain(before..before + nl);
                    self.discarding = false;
                }
                None => self.buf.truncate(before),
            }
        }
        let fresh = &self.buf[before..];
        let finished = fresh.iter().filter(|&&b| b == b'\n').count() as u64;
        self.open_len = match memrchr(b'\n', fresh) {
            Some(nl) => fresh.len() - nl - 1,
            None => self.open_len + fresh.len(),
        };
        if self.open_len == 0 && self.deferred == 0 {
            self.open_at = None;
        }
        self.next = raw_of(read.next_line);
        self.decode_next = read.decode_pending;
        self.resume = Some(read.next);
        let cut = self.open_len > max_line;
        if cut {
            // The line's bytes past the cap are the newest ones in `buf`.
            let excess = self.open_len - max_line;
            self.buf.truncate(self.buf.len() - excess);
            self.open_len = max_line;
            self.discarding = true;
        }
        Ok(Pulled {
            lines: finished,
            progressed,
            page_boundary: read.decode_pending,
            cut,
        })
    }

    /// Appends the read's text, joining the pieces of a line the engine stored cut: the k-th
    /// newline ends stored line `at + k`, and one that continues has its newline held back
    /// (`deferred`) until the joined line ends.
    fn append_joined(&mut self, src: &Source, at: LineId, text: &[u8]) -> Result<(), ReadError> {
        let (mut line, mut from) = (at, 0);
        while let Some(i) = memchr(b'\n', &text[from..]) {
            let end = from + i;
            self.buf.extend_from_slice(&text[from..end]);
            if src.continues(line)? {
                self.deferred += 1;
            } else {
                self.buf.push(b'\n');
                for _ in 0..std::mem::take(&mut self.deferred) {
                    self.buf.push(b'\n');
                }
                self.open_at = Some(line + 1);
            }
            from = end + 1;
            line += 1;
        }
        self.buf.extend_from_slice(&text[from..]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tililix_engine::storage::DEFAULT_CACHE_BYTES;

    use super::super::source::testing::{source_of, term_with};
    use super::*;

    fn cache() -> BlockCache {
        BlockCache::new(DEFAULT_CACHE_BYTES)
    }

    #[test]
    fn slices_never_shrink_below_the_minimum_or_grow_past_the_cell_cap() {
        let mut sizer = Sizer::new();
        assert_eq!(sizer.lines(80), SLICE_START_ROWS as usize);
        sizer.note(1000, Duration::from_nanos(1));
        assert_eq!(sizer.lines(80), (SLICE_CELLS / 80) as usize);
        for _ in 0..20 {
            sizer.note(1, Duration::from_millis(1));
        }
        assert_eq!(sizer.lines(80), SLICE_MIN_ROWS as usize);
    }

    #[test]
    fn a_resize_mid_line_does_not_restart_the_line() {
        let text = "0123456789 ".repeat(40_000);
        let mut feed = text.clone().into_bytes();
        feed.extend_from_slice(b"x\r\nafter\r\n");
        let mut t = term_with(&feed);
        let src = source_of(&mut t);
        let first = src.probe.first_line;
        let mut job = LineJob::default();
        let mut c = cache();
        job.restart(first);
        job.pull(&src, &mut c, first + 1, 1, 8 * 1024, MAX_LINE_BYTES)
            .expect("pull");
        assert!(!job.buf.is_empty() && job.whole() == 0, "a partial line");
        t.resize(24, 120).expect("resize");
        let src = source_of(&mut t);
        while job.next == first {
            let again = job
                .pull(&src, &mut c, first + 1, 1, 8 * 1024, MAX_LINE_BYTES)
                .expect("pull");
            assert!(again.progressed);
        }
        assert_eq!(job.buf.len(), text.len() + 2, "the line, once");
    }

    #[test]
    fn a_line_past_the_cap_is_cut_even_when_its_caller_drains_the_pieces() {
        let line = "0123456789 ".repeat(60_000);
        let mut feed = line.into_bytes();
        feed.extend_from_slice(b"x\r\nafter\r\n");
        let mut t = term_with(&feed);
        let src = source_of(&mut t);
        let first = src.probe.first_line;
        let mut job = LineJob::default();
        let mut c = cache();
        job.restart(first);
        let mut kept = Vec::new();
        let mut cuts = 0;
        while job.next < first + 2 {
            let pulled = job
                .pull(&src, &mut c, first + 2, 1, 8 * 1024, 100_000)
                .expect("pull");
            cuts += u32::from(pulled.cut);
            // As the append job's caller does: store everything, drain it.
            kept.extend_from_slice(&job.buf);
            let len = job.buf.len();
            job.consume(len);
        }
        let mut lines = kept.split(|&b| b == b'\n');
        assert_eq!(lines.next().map(<[u8]>::len), Some(100_000), "cut");
        assert_eq!(lines.next(), Some(&b"after"[..]), "the next line is whole");
        assert_eq!(cuts, 1, "the cut is reported once");
    }

    #[test]
    fn a_line_the_engine_cut_is_joined_and_its_ids_stay_consecutive() {
        let long = "0123456789 ".repeat(250_000);
        let mut feed = long.clone().into_bytes();
        feed.extend_from_slice(b"\r\nafter\r\n");
        let mut t = term_with(&feed);
        let src = source_of(&mut t);
        let first = src.probe.first_line;
        let pieces = (first..src.probe.end_line)
            .take_while(|&l| src.continues(l).expect("continues"))
            .count() as u64
            + 1;
        assert!(pieces >= 2, "the engine stored the line as pieces");
        let mut job = LineJob::default();
        let mut c = cache();
        job.restart(first);
        let until = first + pieces + 1;
        let mut guard = 0;
        while job.next < until {
            guard += 1;
            assert!(guard < 10_000, "the read must end");
            let p = job
                .pull(&src, &mut c, until, 100, 64 * 1024, usize::MAX)
                .expect("pull");
            assert!(p.progressed, "every slice moves on");
        }
        let text = String::from_utf8(job.buf.clone()).expect("utf8");
        let mut lines = text.split('\n');
        assert_eq!(
            lines.next().map(str::len),
            Some(long.len() - 1),
            "one joined line"
        );
        for _ in 1..pieces {
            assert_eq!(lines.next(), Some(""), "an empty line per further piece");
        }
        assert_eq!(lines.next(), Some("after"));
    }
}
