//! Reading lines from the terminal into a reused buffer, slice by slice.
//!
//! A [`LineJob`] follows `read_lines`' resume token across lock turns, so a
//! line longer than one slice (or one turn) is read in pieces and stored once
//! whole. Text is lowercased as it arrives: the copy and the scan expect it.

use std::time::Duration;

use memchr::{memchr, memrchr};
use tililix_core::search::schedule::{SLICE_CELLS, SLICE_MIN_ROWS, SLICE_START_ROWS, SLICE_TARGET};
use tililix_core::search::store::LineId;
use tililix_vt::lines::{LineResume, MAX_READ_BYTES};
use tililix_vt::{Terminal, VtError};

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
    resume: Option<LineResume>,
    /// The terminal's layout generation at the last read: `resume` holds a
    /// row index, which means nothing once a resize or reflow moved rows.
    layout: u64,
    /// The last read stopped inside the line `next`.
    mid_line: bool,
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
}

/// What one slice did.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Pulled {
    /// Lines finished by this slice.
    pub(super) lines: u64,
    /// The slice moved the read forward.
    pub(super) progressed: bool,
    /// The next slice starts by decoding a compressed page, about a
    /// millisecond: it belongs in a new lock turn.
    pub(super) page_boundary: bool,
    /// A resize or reflow moved the rows under the unfinished line: its read
    /// was dropped from the buffer and starts over at its first byte. The
    /// call read nothing; pieces of that line stored earlier are stale.
    pub(super) restarted: bool,
    /// A line passed the cap in this slice: its rest is dropped.
    pub(super) cut: bool,
}

impl LineJob {
    /// A job that starts reading at line `at`, reusing `buf`'s allocation.
    pub(super) fn restart(&mut self, at: LineId) {
        self.next = at;
        self.decode_next = true;
        self.resume = None;
        self.buf.clear();
        self.discarding = false;
        self.mid_line = false;
        self.open_len = 0;
    }

    /// Drops the resume token: the next call starts a line at its beginning.
    pub(super) fn reset_resume(&mut self) {
        self.resume = None;
        self.discarding = false;
        self.mid_line = false;
        self.open_len = 0;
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
    /// and a line past `max_line` bytes is cut there ([`Pulled::cut`]). A line left open by
    /// an earlier call restarts (see [`Pulled::restarted`]) when the layout
    /// changed since.
    pub(super) fn pull(
        &mut self,
        term: &Terminal,
        until: LineId,
        max_lines: usize,
        max_bytes: usize,
        max_line: usize,
    ) -> Result<Pulled, VtError> {
        let want = until.saturating_sub(self.next).min(max_lines as u64) as usize;
        if want == 0 {
            return Ok(Pulled::default());
        }
        let layout = term.reflow_state().layout_generation;
        let moved = layout != self.layout;
        self.layout = layout;
        if moved && self.mid_line {
            let whole = self.whole();
            self.buf.truncate(whole);
            self.reset_resume();
            return Ok(Pulled {
                restarted: true,
                ..Pulled::default()
            });
        }
        let before = self.buf.len();
        let at = self.next;
        let read = term.read_lines(
            self.next,
            self.resume.as_ref(),
            want,
            max_bytes.min(MAX_READ_BYTES),
            &mut self.buf,
        )?;
        let progressed = read.bytes > 0 || read.next_line > self.next || read.rows_formatted > 0;
        self.buf[before..].make_ascii_lowercase();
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
        self.mid_line = read.next_line == at;
        self.next = read.next_line;
        self.decode_next = read.page_boundary;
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
            page_boundary: read.page_boundary,
            restarted: false,
            cut,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_resize_mid_line_drops_the_partial_read_and_starts_the_line_over() {
        let text = "0123456789 ".repeat(40_000);
        let mut t = Terminal::new(24, 80, 0).expect("terminal");
        t.set_lazy_reflow(false);
        t.feed(text.as_bytes());
        t.feed(b"x\r\nafter\r\n");
        let first = loop {
            let state = t.line_state().expect("state");
            if state.index_ready {
                break state.first_line;
            }
        };
        let mut job = LineJob::default();
        job.restart(first);
        job.pull(&t, first + 1, 1, 8 * 1024, MAX_LINE_BYTES)
            .expect("pull");
        assert!(!job.buf.is_empty() && job.whole() == 0, "a partial line");
        t.resize(24, 120).expect("resize");
        while !t.line_state().expect("state").index_ready {}
        let restarted = job
            .pull(&t, first + 1, 1, 8 * 1024, MAX_LINE_BYTES)
            .expect("pull");
        assert!(restarted.restarted && job.buf.is_empty());
        while job.next == first {
            let again = job
                .pull(&t, first + 1, 1, 8 * 1024, MAX_LINE_BYTES)
                .expect("pull");
            assert!(!again.restarted);
        }
        assert_eq!(job.buf.len(), text.len() + 2, "the line, once");
    }

    #[test]
    fn a_line_past_the_cap_is_cut_even_when_its_caller_drains_the_pieces() {
        let line = "0123456789 ".repeat(60_000);
        let mut t = Terminal::new(24, 80, 0).expect("terminal");
        t.feed(line.as_bytes());
        t.feed(b"x\r\nafter\r\n");
        let first = loop {
            let state = t.line_state().expect("state");
            if state.index_ready {
                break state.first_line;
            }
        };
        let mut job = LineJob::default();
        job.restart(first);
        let mut kept = Vec::new();
        let mut cuts = 0;
        while job.next < first + 2 {
            let pulled = job.pull(&t, first + 2, 1, 8 * 1024, 100_000).expect("pull");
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
}
