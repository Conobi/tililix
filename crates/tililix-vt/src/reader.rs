//! Plain-text reads of screen rows and one tracked row per terminal, the
//! input of Tililix's scrollback search. Grid refs never outlive a call; the
//! tracked row belongs to the `Terminal`, is touched only under the caller's
//! terminal lock (every method takes the `Terminal`) and is freed exactly once.
//!
//! Screen rows are SCREEN coordinates of the active screen: row 0 is the
//! oldest scrollback row, the visible screen is
//! `scrollback_rows()..total_rows()`.

use std::ops::Range;
use std::time::{Duration, Instant};

use crate::ffi;
use crate::terminal::Terminal;
use crate::VtError;

/// The number a caller gives the tracked row: an absolute row and the epoch
/// of the copy that numbered it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AnchorMark {
    pub abs: u64,
    pub epoch: u32,
}

/// Where the tracked row is now (a SCREEN row), with its mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AnchorAt {
    pub y: u64,
    pub mark: AnchorMark,
}

/// Screen rows as plain text: one entry per requested row, blank rows empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowText {
    /// UTF-8 as formatted, without `\n`. Rows that end a line have their
    /// trailing spaces removed; soft-wrapped rows keep theirs.
    pub bytes: Vec<u8>,
    /// Start of each row in `bytes`, plus a final end: `rows + 1` entries.
    pub starts: Vec<u32>,
    /// The row's `WRAP` bit: it continues on the next row. False for a
    /// blank row.
    pub wrapped: Vec<bool>,
}

impl Default for RowText {
    fn default() -> Self {
        Self::new()
    }
}

impl RowText {
    /// No rows (`starts == [0]`).
    pub fn new() -> Self {
        Self {
            bytes: Vec::new(),
            starts: vec![0],
            wrapped: Vec::new(),
        }
    }

    /// Rows as `read_rows` would have written them: `(text, wrapped)` pairs,
    /// taken as given (no trim). For tests and models.
    pub fn from_rows<'a>(rows: impl IntoIterator<Item = (&'a [u8], bool)>) -> Self {
        let mut out = Self::new();
        for (text, wrapped) in rows {
            out.bytes.extend_from_slice(text);
            out.starts
                .push(u32::try_from(out.bytes.len()).expect("test rows stay under 4 GiB"));
            out.wrapped.push(wrapped);
        }
        out
    }

    /// Rows held; `starts` has one more entry.
    pub fn rows(&self) -> usize {
        self.wrapped.len()
    }

    /// Row `i`'s bytes; empty for `i ≥ rows()`.
    pub fn row(&self, i: usize) -> &[u8] {
        match (self.starts.get(i), self.starts.get(i + 1)) {
            (Some(&s), Some(&e)) => self.bytes.get(s as usize..e as usize).unwrap_or_default(),
            _ => &[],
        }
    }

    /// Back to no rows, keeping the allocations.
    pub fn clear(&mut self) {
        self.bytes.clear();
        self.starts.clear();
        self.starts.push(0);
        self.wrapped.clear();
    }
}

/// The tracked ref a `Terminal` owns; dropping it frees the ref, which
/// libghostty allows after the terminal itself is gone.
pub(crate) struct Anchor {
    tracked: ffi::GhosttyTrackedGridRef,
    mark: AnchorMark,
}

impl Drop for Anchor {
    fn drop(&mut self) {
        ffi::tracked_ref_free(self.tracked);
    }
}

/// One row per output line: soft wraps kept as `\n`, typed spaces kept.
const ROWS: ffi::RowLayout = ffi::RowLayout {
    unwrap: false,
    trim: false,
};

impl Terminal {
    /// Reads SCREEN rows `rows` of the active screen (history first) into
    /// `out`, which it clears: exactly `rows.end − rows.start` entries. Err
    /// when the range is backwards or leaves the screen; `out` is then empty.
    /// The caller holds the terminal lock for the whole call, which costs one
    /// or two formatter passes over the range and `WRAP` lookups: one per
    /// text row while they are cheap, else one per slice plus the rows of
    /// lines it cannot align.
    pub fn read_rows(&self, rows: Range<u64>, out: &mut RowText) -> Result<(), VtError> {
        out.clear();
        let total = self.total_rows();
        let out_of_range = VtError::RowsOutOfRange {
            start: rows.start,
            end: rows.end,
            total,
        };
        if rows.start > rows.end || rows.end > total {
            return Err(out_of_range);
        }
        if rows.is_empty() {
            return Ok(());
        }
        let (Ok(y0), Ok(y1)) = (u32::try_from(rows.start), u32::try_from(rows.end - 1)) else {
            return Err(out_of_range);
        };
        let result = self.format_rows(y0, y1, out);
        if result.is_err() {
            out.clear();
        }
        result
    }

    /// Formats rows `y0..=y1` one line per row and splits the text into rows
    /// in place (each `\n` dropped, rows the formatter left out at the end
    /// padded), then sets the wrap flags and trims the trailing spaces off
    /// rows that end a line. The flags come from one `WRAP` read per text row
    /// while a lookup is cheap (a SCREEN grid ref walks the page list, so it
    /// grows with the history); otherwise from a second, unwrapped read of
    /// the same range, which needs one `WRAP` read for the last text row plus
    /// one per row of a line it cannot align.
    fn format_rows(&self, y0: u32, y1: u32, out: &mut RowText) -> Result<(), VtError> {
        let handle = self.raw_handle();
        let failed = |(what, rc): (&'static str, i32)| VtError::ReadFailed(what, rc);
        let range = ffi::ScreenRows::new(self, y0, y1).map_err(failed)?;
        range.format(ROWS, &mut out.bytes).map_err(failed)?;
        split_lines(out, y1 - y0 + 1)?;
        let wrap_bit = |i: usize| ffi::screen_row_wrapped(handle, y0 + i as u32).map_err(failed);
        let Some(last) = (0..out.rows()).rev().find(|&i| !out.row(i).is_empty()) else {
            return Ok(());
        };
        let started = Instant::now();
        let last_bit = wrap_bit(last)?;
        if !use_double_read(started.elapsed()) {
            for i in 0..last {
                out.wrapped[i] = !out.row(i).is_empty() && wrap_bit(i)?;
            }
            out.wrapped[last] = last_bit;
        } else {
            let mut joined = JOINED_SCRATCH.with(std::cell::Cell::take);
            joined.clear();
            let merged = range
                .format(JOINED, &mut joined)
                .map_err(failed)
                .and_then(|()| {
                    let bit = |i| if i == last { Ok(last_bit) } else { wrap_bit(i) };
                    merge_wrap_flags(&out.bytes, &out.starts, &joined, &mut out.wrapped, bit)
                });
            if joined.capacity() <= JOINED_SCRATCH_MAX {
                JOINED_SCRATCH.with(|scratch| scratch.set(joined));
            }
            merged?;
        }
        trim_line_ends(out);
        Ok(())
    }

    /// Tracks SCREEN row `y` of the active screen as `mark`, moving the
    /// existing ref when there is one. On error no anchor is left. Never call
    /// it while the alternate screen is active unless the alternate screen
    /// should own the ref.
    pub fn set_row_anchor(&mut self, y: u64, mark: AnchorMark) -> Result<(), VtError> {
        let total = self.total_rows();
        let Some(y32) = u32::try_from(y).ok().filter(|_| y < total) else {
            self.clear_row_anchor();
            return Err(VtError::RowsOutOfRange {
                start: y,
                end: y.saturating_add(1),
                total,
            });
        };
        let handle = self.raw_handle_mut();
        if let Some(anchor) = self.anchor.as_mut() {
            let rc = ffi::tracked_ref_set(anchor.tracked, handle, y32);
            if rc == ffi::GHOSTTY_SUCCESS {
                anchor.mark = mark;
                return Ok(());
            }
            self.clear_row_anchor();
            return Err(VtError::ReadFailed("tracked_grid_ref_set", rc));
        }
        let tracked = ffi::tracked_ref_new(handle, y32)
            .map_err(|rc| VtError::ReadFailed("terminal_grid_ref_track", rc))?;
        self.anchor = Some(Anchor { tracked, mark });
        Ok(())
    }

    /// Where the tracked row is now; `None` without an anchor or once its row
    /// was pruned or erased (ED 3, RIS): callers rebuild then. One SCREEN
    /// conversion, O(pages).
    pub fn row_anchor(&self) -> Option<AnchorAt> {
        let anchor = self.anchor.as_ref()?;
        let y = ffi::tracked_ref_screen_y(anchor.tracked)?;
        Some(AnchorAt {
            y: u64::from(y),
            mark: anchor.mark,
        })
    }

    /// Frees the tracked row, if any.
    pub fn clear_row_anchor(&mut self) {
        self.anchor = None;
    }

    /// Rows of the active screen, scrollback included.
    pub fn total_rows(&self) -> u64 {
        ffi::terminal_total_rows(self.raw_handle()) as u64
    }
}

/// One line per row with soft wraps joined, typed spaces kept: the read
/// whose missing newlines give the wrap flags.
const JOINED: ffi::RowLayout = ffi::RowLayout {
    unwrap: true,
    trim: false,
};

/// Above this the joined-text scratch is freed after use rather than kept.
const JOINED_SCRATCH_MAX: usize = 1 << 20;

thread_local! {
    /// The joined text of the last double read on this thread, kept for its
    /// allocation.
    static JOINED_SCRATCH: std::cell::Cell<Vec<u8>> = const { std::cell::Cell::new(Vec::new()) };
}

#[cfg(test)]
thread_local! {
    /// Forces the double read on (`Some(true)`) or off on this thread.
    pub(crate) static DOUBLE_READ: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether a slice whose one timed `WRAP` lookup took `lookup` reads its
/// other flags with the second, unwrapped format instead of per row.
fn use_double_read(lookup: Duration) -> bool {
    #[cfg(test)]
    if let Some(forced) = DOUBLE_READ.with(std::cell::Cell::get) {
        return forced;
    }
    !per_row_reads_are_cheaper(lookup)
}

/// A second format costs about 0.6–0.8 µs a row at 120 columns; a `WRAP`
/// lookup costs that at about 100k rows of history (measured), so per-row
/// reads win below half a microsecond a lookup.
fn per_row_reads_are_cheaper(lookup: Duration) -> bool {
    lookup < Duration::from_nanos(500)
}

/// Splits the formatter's `\n`-separated text in `out.bytes` into `wanted`
/// rows in place, untrimmed; rows past the formatter's last line are empty.
/// `wrapped` is reset to all false.
fn split_lines(out: &mut RowText, wanted: u32) -> Result<(), VtError> {
    let raw_len = out.bytes.len();
    if u32::try_from(raw_len).is_err() {
        return Err(VtError::UnexpectedText("row text over 4 GiB"));
    }
    out.starts.clear();
    out.wrapped.clear();
    let (mut read, mut write) = (0usize, 0usize);
    for _ in 0..wanted {
        let end = out.bytes[read..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(raw_len, |p| read + p);
        out.bytes.copy_within(read..end, write);
        // `write ≤ raw_len`, checked to fit above.
        out.starts.push(write as u32);
        out.wrapped.push(false);
        write += end - read;
        read = (end + 1).min(raw_len);
    }
    if read < raw_len {
        return Err(VtError::UnexpectedText(
            "formatter wrote more lines than rows",
        ));
    }
    out.starts.push(write as u32);
    out.bytes.truncate(write);
    Ok(())
}

/// Sets `wrapped` for rows given by `bytes`/`starts` (written with unwrap
/// off, untrimmed) from `joined`, the same rows written with unwrap on,
/// walked once, and `wrap_bit(row)` where the text cannot tell.
///
/// The formatter writes one `\n` per blank row and per text row that ends a
/// line, before the next text row only, so each logical line is one
/// non-empty segment of `joined`, and the newlines before a segment, less the
/// blank rows before it, say whether the previous line's last row ended it.
/// A line is taken from the text only when its rows written back to back are
/// exactly its segment (or a prefix of the final segment: a spacer head at
/// the end pulls in the next row) and none is only spaces, which could
/// shift between lines. Otherwise (a space carried across the wrap from a
/// text-less last cell) its rows' flags are their `WRAP` bits, read until
/// one is clear or a blank row follows. Rows that are blank stay false. A
/// newline count that fits no line sends every later row to `wrap_bit`.
fn merge_wrap_flags<E>(
    bytes: &[u8],
    starts: &[u32],
    joined: &[u8],
    wrapped: &mut [bool],
    mut wrap_bit: impl FnMut(usize) -> Result<bool, E>,
) -> Result<(), E> {
    let rows = wrapped.len();
    let row = |i: usize| &bytes[starts[i] as usize..starts[i + 1] as usize];
    let text = |i: usize| !row(i).is_empty();
    // Where the next segment starts, and the last row of the previous line
    // with what is known of its end: `Some(None)` when the text decides it.
    let mut at = 0usize;
    let mut previous: Option<(usize, Option<bool>)> = None;
    let mut i = 0usize;
    loop {
        let blanks = (i..rows).take_while(|&k| !text(k)).count();
        i += blanks;
        if i == rows {
            if let Some((last, None)) = previous {
                wrapped[last] = wrap_bit(last)?;
            }
            return Ok(());
        }
        let newlines = joined[at..].iter().take_while(|&&b| b == b'\n').count();
        at += newlines;
        let ends_line = |soft: bool| usize::from(!soft) + blanks;
        let in_step = match previous {
            None => newlines == blanks,
            Some((_, Some(soft))) => newlines == ends_line(soft),
            Some((last, None)) => match newlines.checked_sub(blanks) {
                Some(n @ (0 | 1)) => {
                    wrapped[last] = n == 0;
                    true
                }
                _ => {
                    wrapped[last] = wrap_bit(last)?;
                    false
                }
            },
        };
        if !in_step {
            for (k, flag) in wrapped.iter_mut().enumerate().skip(i) {
                *flag = text(k) && wrap_bit(k)?;
            }
            return Ok(());
        }
        let segment_end = joined[at..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(joined.len(), |p| at + p);
        let (mut pos, mut next) = (at, i);
        let mut aligned = true;
        while next < rows && text(next) && pos < segment_end {
            let r = row(next);
            if r.iter().all(|&b| b == b' ') || !joined[pos..segment_end].starts_with(r) {
                aligned = false;
                break;
            }
            pos += r.len();
            next += 1;
        }
        let final_segment = segment_end == joined.len() && !(next..rows).any(text);
        if aligned && (pos == segment_end || final_segment) && next > i {
            for flag in &mut wrapped[i..next - 1] {
                *flag = true;
            }
            previous = Some((next - 1, None));
            i = next;
        } else {
            let mut k = i;
            loop {
                let bit = wrap_bit(k)?;
                wrapped[k] = bit;
                k += 1;
                if !bit || k == rows || !text(k) {
                    previous = Some((k - 1, Some(bit)));
                    break;
                }
            }
            i = k;
        }
        at = segment_end;
    }
}

/// Drops the trailing spaces of every row that is not wrapped, in place.
fn trim_line_ends(out: &mut RowText) {
    let mut write = 0usize;
    for i in 0..out.rows() {
        let (start, end) = (out.starts[i] as usize, out.starts[i + 1] as usize);
        let mut len = end - start;
        if !out.wrapped[i] {
            while len > 0 && out.bytes[start + len - 1] == b' ' {
                len -= 1;
            }
        }
        out.bytes.copy_within(start..start + len, write);
        // `write ≤ start`, a `u32` already.
        out.starts[i] = write as u32;
        write += len;
    }
    if let Some(end) = out.starts.last_mut() {
        *end = write as u32;
    }
    out.bytes.truncate(write);
}

#[cfg(test)]
mod tests {
    use crate::ffi;
    use crate::terminal::Terminal;

    fn term(rows: usize, cols: usize, scrollback: usize) -> Terminal {
        Terminal::new(rows, cols, scrollback).expect("terminal")
    }

    /// What the formatter writes for screen rows `y0..=y1`, untouched.
    fn raw(t: &Terminal, y0: u32, y1: u32, trim: bool) -> String {
        formatted(
            t,
            y0,
            y1,
            ffi::RowLayout {
                unwrap: false,
                trim,
            },
        )
    }

    /// What the formatter writes for screen rows `y0..=y1` with `layout`.
    fn formatted(t: &Terminal, y0: u32, y1: u32, layout: ffi::RowLayout) -> String {
        let mut out = Vec::new();
        let range = ffi::ScreenRows::new(t, y0, y1).expect("range");
        range.format(layout, &mut out).expect("format");
        String::from_utf8(out).expect("utf-8")
    }

    #[test]
    fn the_formatter_writes_one_line_per_row() {
        let mut t = term(4, 10, 100);
        // Row 0 wraps into row 1; row 2 stays blank; row 3 holds "xyz".
        t.feed(b"abcdefghijKL\r\n\r\nxyz");
        assert_eq!(
            raw(&t, 0, 3, false),
            "abcdefghij\nKL\n\nxyz",
            "one \\n per row, a blank row is empty"
        );
        assert_eq!(
            raw(&t, 0, 2, false),
            "abcdefghij\nKL",
            "a blank row ending the range is left out"
        );
        assert_eq!(raw(&t, 2, 2, false), "", "a blank range writes nothing");
        assert_eq!(
            raw(&t, 1, 3, false),
            "KL\n\nxyz",
            "a range may start on a continuation row"
        );
    }

    #[test]
    fn spaces_at_a_soft_wrap_are_kept() {
        let mut t = term(3, 10, 100);
        // Two typed spaces end row 0, which wraps into "ij".
        t.feed(b"abcdefgh  ij");
        assert_eq!(
            raw(&t, 0, 1, false),
            "abcdefgh  \nij",
            "trim off keeps typed spaces at a soft wrap"
        );
        assert_eq!(
            raw(&t, 0, 1, true),
            "abcdefgh\nij",
            "trim on drops them (why the reader reads with trim off)"
        );
        let mut t = term(3, 10, 100);
        t.feed(b"ab\r\nc");
        assert_eq!(
            raw(&t, 0, 1, false),
            "ab\nc",
            "never-written cells at a row's end are left out"
        );
        assert_eq!(raw(&t, 0, 1, true), "ab\nc");
        let mut t = term(3, 10, 100);
        t.feed(b"ab   \r\nc");
        assert_eq!(
            raw(&t, 0, 1, false),
            "ab   \nc",
            "typed spaces at a hard line end are kept with trim off"
        );
    }

    #[test]
    fn wide_spacer_and_blank_cells_write_as_the_column_map_expects() {
        let mut t = term(3, 8, 100);
        t.feed("a中b".as_bytes());
        assert_eq!(
            raw(&t, 0, 0, false),
            "a中b",
            "a wide char once, its spacer tail nothing"
        );
        let mut t = term(3, 8, 100);
        t.feed("e\u{301}x".as_bytes());
        assert_eq!(
            raw(&t, 0, 0, false),
            "e\u{301}x",
            "a grapheme writes all its codepoints"
        );
        let mut t = term(3, 8, 100);
        t.feed(b"\x1b[3Cx");
        assert_eq!(
            raw(&t, 0, 0, false),
            "   x",
            "a never-written cell before text writes one space"
        );
        let mut t = term(3, 5, 100);
        // The wide char cannot start in the last column: a spacer head ends
        // row 0 and the char moves to row 1.
        t.feed("abcd中".as_bytes());
        assert_eq!(
            raw(&t, 0, 1, false),
            "abcd\n中",
            "a spacer head writes nothing"
        );
    }

    #[test]
    fn a_history_row_reads_the_same_after_more_output() {
        let mut t = term(3, 20, 1000);
        for i in 0..10 {
            t.feed(format!("line {i}\r\n").as_bytes());
        }
        let before = raw(&t, 2, 2, false);
        assert_eq!(before, "line 2");
        for i in 10..40 {
            t.feed(format!("line {i}\r\n").as_bytes());
        }
        assert_eq!(raw(&t, 2, 2, false), before);
    }

    use super::{AnchorAt, AnchorMark};

    /// `n` lines "line 0".. through `t`.
    fn lines(t: &mut Terminal, range: std::ops::Range<usize>) {
        for i in range {
            t.feed(format!("line {i}\r\n").as_bytes());
        }
    }

    fn frees() -> usize {
        ffi::TRACKED_FREES.with(std::cell::Cell::get)
    }

    #[test]
    fn the_anchor_is_replaced_cleared_and_freed_with_the_terminal() {
        let mut t = term(4, 20, 1000);
        lines(&mut t, 0..20);
        assert_eq!(t.row_anchor(), None, "no anchor yet");
        let first = AnchorMark { abs: 105, epoch: 1 };
        t.set_row_anchor(5, first).expect("anchor");
        assert_eq!(t.row_anchor(), Some(AnchorAt { y: 5, mark: first }));
        let before = frees();
        let second = AnchorMark { abs: 207, epoch: 2 };
        t.set_row_anchor(7, second).expect("replace");
        assert_eq!(t.row_anchor(), Some(AnchorAt { y: 7, mark: second }));
        assert_eq!(frees(), before, "replacing moves the same ref");
        t.clear_row_anchor();
        assert_eq!(t.row_anchor(), None);
        assert_eq!(frees(), before + 1, "clearing frees it");
        t.clear_row_anchor();
        assert_eq!(frees(), before + 1, "a second clear frees nothing");
        assert!(
            t.set_row_anchor(10_000, first).is_err(),
            "a row off the screen"
        );
        assert_eq!(t.row_anchor(), None, "a failed set leaves no anchor");
        t.set_row_anchor(3, first).expect("anchor");
        drop(t);
        assert_eq!(frees(), before + 2, "the terminal frees its anchor");
    }

    /// Feeds lines from `next` on, one at a time, until `done` holds or
    /// `limit` lines went by; the next line number, or `None` on the limit.
    fn feed_until(
        t: &mut Terminal,
        mut next: usize,
        limit: usize,
        done: impl Fn(&Terminal) -> bool,
    ) -> Option<usize> {
        for _ in 0..limit {
            lines(t, next..next + 1);
            next += 1;
            if done(t) {
                return Some(next);
            }
        }
        None
    }

    fn mark() -> AnchorMark {
        AnchorMark {
            abs: 1_000_000,
            epoch: 3,
        }
    }

    #[test]
    fn a_tracked_row_moves_up_by_the_rows_pruned() {
        // About three pages of history at 80 columns: the oldest page is
        // pruned while the newest history row's page survives.
        let mut t = term(5, 80, 2000);
        let next = feed_until(&mut t, 0, 50_000, |t| t.scrollback_rows() >= 1500).expect("history");
        let y0 = t.scrollback_rows() - 1;
        let text = raw(&t, y0 as u32, y0 as u32, false);
        let above = raw(&t, y0 as u32 - 1, y0 as u32 - 1, false);
        t.set_row_anchor(y0, mark()).expect("anchor");
        feed_until(&mut t, next, 50_000, |t| {
            t.row_anchor().is_none_or(|a| a.y < y0)
        })
        .expect("a prune");
        let at = t
            .row_anchor()
            .expect("the newest history row's page survives the first prune");
        assert!(at.y < y0, "moved up");
        assert_eq!(
            raw(&t, at.y as u32, at.y as u32, false),
            text,
            "it follows its row"
        );
        assert_eq!(
            raw(&t, at.y as u32 - 1, at.y as u32 - 1, false),
            above,
            "by exactly the rows pruned"
        );
        assert_eq!(at.mark, mark());
    }

    #[test]
    fn a_pruned_tracked_row_has_no_value() {
        let mut t = term(5, 80, 2000);
        let next = feed_until(&mut t, 0, 50_000, |t| t.scrollback_rows() >= 10).expect("history");
        t.set_row_anchor(0, mark())
            .expect("anchor on the oldest row");
        let tracked = t.anchor.as_ref().expect("anchor").tracked;
        feed_until(&mut t, next, 50_000, |t| t.row_anchor().is_none())
            .expect("the oldest page is pruned");
        assert!(
            !ffi::tracked_ref_has_value(tracked),
            "libghostty reports no value"
        );
    }

    #[test]
    fn the_row_anchor_is_none_after_its_row_is_pruned() {
        let mut t = term(5, 80, 2000);
        let next = feed_until(&mut t, 0, 50_000, |t| t.scrollback_rows() >= 10).expect("history");
        t.set_row_anchor(3, mark()).expect("anchor");
        assert!(feed_until(&mut t, next, 50_000, |t| t.row_anchor().is_none()).is_some());
        assert_eq!(t.row_anchor(), None, "stays none");
    }

    #[test]
    fn clear_scrollback_discards_a_tracked_row() {
        let mut t = term(5, 20, 1000);
        lines(&mut t, 0..20);
        assert_eq!(raw(&t, 5, 5, false), "line 5");
        t.set_row_anchor(5, mark()).expect("anchor");
        let tracked = t.anchor.as_ref().expect("anchor").tracked;
        t.feed(b"\x1b[3J");
        assert_eq!(t.scrollback_rows(), 0, "ED3 cleared the history");
        // Before 1.0 the ref survived on the top row, showing another row's
        // text; upstream now marks pins on erased history rows as garbage.
        assert!(
            !ffi::tracked_ref_has_value(tracked),
            "libghostty reports no value"
        );
        assert_eq!(t.row_anchor(), None, "the erased row's anchor is gone");
        // A row that still exists can be tracked again.
        t.set_row_anchor(3, mark()).expect("re-anchor");
        let at = t.row_anchor().expect("the new anchor has a value");
        assert_eq!(at.y, 3);
    }

    #[test]
    fn a_reset_leaves_a_tracked_row_as_observed() {
        let mut t = term(5, 20, 1000);
        lines(&mut t, 0..20);
        t.set_row_anchor(5, mark()).expect("anchor");
        t.feed(b"\x1bc");
        // Pinned as observed: a reset discards the tracked row. The search's
        // text check would rebuild after the other outcome too.
        let at = t.row_anchor();
        assert_eq!(at, None, "a reset discards the tracked row");
    }

    #[test]
    fn a_resize_moves_a_tracked_row() {
        let mut t = term(5, 20, 1000);
        for i in 0..30 {
            t.feed(format!("{i:02} abcdefghijklmno\r\n").as_bytes());
        }
        assert_eq!(raw(&t, 10, 10, false), "10 abcdefghijklmno");
        t.set_row_anchor(10, mark()).expect("anchor");
        t.resize(5, 10).expect("narrower");
        let at = t.row_anchor().expect("the row survives a reflow");
        assert_ne!(at.y, 10, "18-character lines now take two rows each");
        assert_eq!(
            raw(&t, at.y as u32, at.y as u32, false),
            "10 abcdefg",
            "it names the line's first row"
        );
    }

    #[test]
    fn the_primary_history_is_unchanged_by_the_alternate_screen() {
        let mut t = term(5, 20, 1000);
        lines(&mut t, 0..20);
        let history = t.scrollback_rows();
        let before = raw(&t, 0, history as u32 - 1, false);
        t.set_row_anchor(3, mark()).expect("anchor");
        t.feed(b"\x1b[?1049h");
        for i in 0..40 {
            t.feed(format!("alt {i}\r\n").as_bytes());
        }
        assert_eq!(
            t.row_anchor().map(|a| a.y),
            Some(3),
            "the primary ref while the alternate screen shows"
        );
        t.feed(b"\x1b[?1049l");
        assert_eq!(t.scrollback_rows(), history);
        assert_eq!(raw(&t, 0, history as u32 - 1, false), before);
        assert_eq!(t.row_anchor().map(|a| a.y), Some(3));
    }

    use super::RowText;

    /// `rows` read through the public API, as (text, wrapped).
    fn read(t: &Terminal, rows: std::ops::Range<u64>) -> Vec<(String, bool)> {
        let mut out = RowText::new();
        t.read_rows(rows, &mut out).expect("read");
        assert_eq!(out.starts.len(), out.rows() + 1, "rows + 1 starts");
        (0..out.rows())
            .map(|i| {
                (
                    String::from_utf8(out.row(i).to_vec()).expect("utf-8"),
                    out.wrapped[i],
                )
            })
            .collect()
    }

    fn rows(list: &[(&str, bool)]) -> Vec<(String, bool)> {
        list.iter().map(|&(s, w)| (s.to_owned(), w)).collect()
    }

    #[test]
    fn trailing_blank_rows_are_padded_to_one_entry_per_row() {
        let mut t = term(4, 10, 100);
        t.feed(b"a\r\nb");
        assert_eq!(
            read(&t, 0..4),
            rows(&[("a", false), ("b", false), ("", false), ("", false)])
        );
        assert_eq!(
            read(&t, 2..4),
            rows(&[("", false), ("", false)]),
            "an all-blank range"
        );
        assert_eq!(read(&t, 1..1), rows(&[]), "an empty range");
    }

    #[test]
    fn trailing_spaces_are_dropped_only_at_a_hard_line_end() {
        let mut t = term(4, 10, 100);
        t.feed(b"foo   \r\nabcdefgh  ij");
        assert_eq!(
            read(&t, 0..3),
            rows(&[("foo", false), ("abcdefgh  ", true), ("ij", false)])
        );
    }

    #[test]
    fn wrap_flags_follow_the_rows_wrap_bit() {
        let mut t = term(5, 10, 100);
        t.feed(b"abcdefghijk\r\nabcdefghi\r\n");
        assert_eq!(
            read(&t, 0..3),
            rows(&[("abcdefghij", true), ("k", false), ("abcdefghi", false)]),
            "a 9-byte row (cols - 1) is not wrapped"
        );
        let mut t = term(5, 6, 100);
        t.feed(b"abcdefghij\x1b[2K\r\nzz");
        assert_eq!(
            read(&t, 0..3),
            rows(&[("abcdef", true), ("", false), ("zz", false)]),
            "a wrapped row before an erased continuation row stays wrapped"
        );
        let mut t = term(5, 4, 100);
        t.feed(b"abcdefghij");
        assert_eq!(
            read(&t, 0..2),
            rows(&[("abcd", true), ("efgh", true)]),
            "the slice's last row continues past the slice"
        );
        let mut t = term(3, 5, 100);
        t.feed("abcd中".as_bytes());
        assert_eq!(
            read(&t, 0..2),
            rows(&[("abcd", true), ("中", false)]),
            "a spacer head leaves cols - 1 bytes and the row wraps"
        );
    }

    #[test]
    fn reading_rows_outside_the_screen_is_an_error() {
        let mut t = term(4, 10, 100);
        t.feed(b"x");
        let total = t.total_rows();
        let mut out = RowText::from_rows([(&b"stale"[..], false)]);
        assert!(matches!(
            t.read_rows(0..total + 1, &mut out),
            Err(crate::VtError::RowsOutOfRange { start: 0, .. })
        ));
        assert_eq!(out, RowText::new(), "a failed read leaves no rows");
        #[allow(clippy::reversed_empty_ranges)]
        let backwards = 3..2;
        assert!(t.read_rows(backwards, &mut out).is_err());
        assert!(
            t.read_rows(total..total, &mut out).is_ok(),
            "an empty range at the end is fine"
        );
    }

    /// Rows `0..total` read with unwrap off, then the `\n` ending each
    /// soft-wrapped row with text removed: what unwrap on should write.
    fn unwrap_off_without_soft_newlines(t: &Terminal) -> String {
        let total = t.total_rows() as u32;
        let off = raw(t, 0, total - 1, false);
        let rows: Vec<&str> = off.split('\n').collect();
        let mut joined = String::new();
        for (y, row) in rows.iter().enumerate() {
            joined.push_str(row);
            let soft =
                !row.is_empty() && ffi::screen_row_wrapped(t.raw_handle(), y as u32).expect("wrap");
            if y + 1 < rows.len() && !soft {
                joined.push('\n');
            }
        }
        joined
    }

    #[test]
    fn unwrapping_removes_exactly_the_newline_after_each_soft_wrapped_row() {
        let cases: &[(&str, usize, &[u8])] = &[
            ("a plain wrap", 10, b"abcdefghijKL\r\nxy"),
            ("typed spaces at the wrap", 10, b"abcdefgh  ij"),
            ("a spacer head at the edge", 5, "abcd\u{4e2d}ef".as_bytes()),
            (
                "wide chars filling the row",
                6,
                "ab\u{4e2d}\u{4e2d}x".as_bytes(),
            ),
            ("a grapheme at the wrap", 5, "abcde\u{301}fg".as_bytes()),
            ("SGR across the wrap", 6, b"ab\x1b[31mcdefgh\x1b[0mij"),
            ("coloured spaces at the wrap", 6, b"abcd\x1b[41m  \x1b[0mxy"),
            ("a never-written gap after the wrap", 6, b"abcdefg\x1b[3Ch"),
            ("an erased continuation row", 6, b"abcdefghij\x1b[2K\r\nzz"),
            ("blank rows between lines", 6, b"ab\r\n\r\n\r\ncd"),
            ("a row of typed spaces", 6, b"x     ab"),
            (
                "an erased continuation start",
                6,
                b"abcdefghij\x1b[3G\x1b[1K",
            ),
            (
                "inserted blanks in a wrapped row",
                6,
                b"abcdefgh\x1b[A\x1b[2G\x1b[2@\x1b[B",
            ),
            ("a line over three rows", 4, b"abcdefghij"),
            (
                "erased tail of a wrapped row",
                6,
                b"abcdefghij\x1b[A\x1b[4G\x1b[3X\x1b[B",
            ),
        ];
        let on = ffi::RowLayout {
            unwrap: true,
            trim: false,
        };
        for (name, cols, bytes) in cases {
            let mut t = term(4, *cols, 100);
            t.feed(bytes);
            let total = t.total_rows() as u32;
            assert_eq!(
                formatted(&t, 0, total - 1, on),
                unwrap_off_without_soft_newlines(&t),
                "{name}"
            );
        }
        let mut t = term(4, 5, 100);
        t.feed("abcd\u{4e2d}ef".as_bytes());
        assert_eq!(
            formatted(&t, 0, 0, on),
            "abcd\u{4e2d}",
            "a range ending on a spacer head runs into the next row"
        );
    }

    #[test]
    fn with_trim_on_only_the_unwrapped_text_keeps_spaces_at_a_soft_wrap() {
        let mut t = term(3, 10, 100);
        t.feed(b"abcdefgh  ij");
        let trimmed = |unwrap| formatted(&t, 0, 1, ffi::RowLayout { unwrap, trim: true });
        assert_eq!(trimmed(false), "abcdefgh\nij");
        assert_eq!(
            trimmed(true),
            "abcdefgh  ij",
            "why unwrap on wrote more bytes than unwrap off"
        );
    }

    use super::{merge_wrap_flags, per_row_reads_are_cheaper, split_lines, DOUBLE_READ};

    /// `merge_wrap_flags` over rows given as text, `joined` the unwrapped
    /// text and `bits` each row's `WRAP` bit: the flags and the rows whose
    /// bit was read.
    fn merge(list: &[&str], joined: &str, bits: &[bool]) -> (Vec<bool>, Vec<usize>) {
        let rows = RowText::from_rows(list.iter().map(|r| (r.as_bytes(), false)));
        let mut wrapped = vec![false; list.len()];
        let mut read = Vec::new();
        merge_wrap_flags(
            &rows.bytes,
            &rows.starts,
            joined.as_bytes(),
            &mut wrapped,
            |i| {
                read.push(i);
                Ok::<bool, ()>(bits[i])
            },
        )
        .expect("no read fails");
        (wrapped, read)
    }

    #[test]
    fn aligned_lines_cost_one_wrap_bit_for_the_last_text_row() {
        assert_eq!(
            merge(&["abcd", "ef", "x"], "abcdef\nx", &[true, false, false]),
            (vec![true, false, false], vec![2])
        );
        assert_eq!(
            merge(&["ab", "cd"], "ab\ncd", &[false, true]),
            (vec![false, true], vec![1])
        );
    }

    #[test]
    fn blank_rows_keep_their_newline_in_the_unwrapped_text() {
        assert_eq!(
            merge(&["", "ab", "", "", "cd"], "\nab\n\n\ncd", &[false; 5]),
            (vec![false; 5], vec![4]),
            "leading and inner blank rows"
        );
        assert_eq!(
            merge(&["abcdef", "", "zz"], "abcdef\nzz", &[true, false, false]),
            (vec![true, false, false], vec![2]),
            "a soft row followed by an erased row"
        );
        assert_eq!(
            merge(&["ab", "", ""], "ab", &[false; 3]),
            (vec![false; 3], vec![0]),
            "trailing blank rows write nothing"
        );
        assert_eq!(
            merge(&["", ""], "", &[false; 2]),
            (vec![false; 2], vec![]),
            "no text row"
        );
    }

    #[test]
    fn text_past_the_last_row_is_ignored() {
        assert_eq!(
            merge(&["abcd"], "abcd\u{4e2d}", &[true]),
            (vec![true], vec![0]),
            "a spacer head at the end runs into the next row"
        );
    }

    #[test]
    fn a_line_that_does_not_align_reads_the_wrap_bits_of_its_rows_only() {
        assert_eq!(
            merge(
                &["abcd", "x", "pq", "rs"],
                "abcd x\npqrs",
                &[true, false, true, false]
            ),
            (vec![true, false, true, false], vec![0, 1, 3]),
            "a space carried across the wrap"
        );
        assert_eq!(
            merge(&["ab", "cd", "ef"], "ab\nxd\nef", &[false, false, false]),
            (vec![false; 3], vec![1, 2]),
            "other text"
        );
        assert_eq!(
            merge(
                &["abcd", "", "x", "y"],
                "abcd\n x\ny",
                &[true, false, false, false]
            ),
            (vec![true, false, false, false], vec![2, 3]),
            "a space carried past an erased row"
        );
    }

    #[test]
    fn a_line_with_a_row_of_only_spaces_reads_its_wrap_bits() {
        assert_eq!(
            merge(
                &["ab", "  ", "c", "d"],
                "ab  c\nd",
                &[true, true, false, false]
            ),
            (vec![true, true, false, false], vec![0, 1, 2, 3])
        );
    }

    #[test]
    fn a_wrong_newline_count_reads_the_rest_of_the_slice() {
        assert_eq!(
            merge(&["ab", "cd", "ef"], "ab\n\ncd\nef", &[false; 3]),
            (vec![false; 3], vec![0, 1, 2])
        );
    }

    #[test]
    fn more_lines_than_rows_is_reported_without_a_return_code() {
        let mut out = RowText::new();
        out.bytes = b"a\nb\nc".to_vec();
        let err = split_lines(&mut out, 2).expect_err("three lines for two rows");
        assert_eq!(
            err.to_string(),
            "unexpected row text: formatter wrote more lines than rows"
        );
    }

    #[test]
    fn per_row_reads_win_below_half_a_microsecond_a_lookup() {
        assert!(per_row_reads_are_cheaper(std::time::Duration::from_nanos(
            499
        )));
        assert!(!per_row_reads_are_cheaper(std::time::Duration::from_nanos(
            500
        )));
    }

    /// Runs `f` with the double read forced on or off on this thread.
    fn forcing<T>(double: bool, f: impl FnOnce() -> T) -> T {
        DOUBLE_READ.with(|d| d.set(Some(double)));
        let out = f();
        DOUBLE_READ.with(|d| d.set(None));
        out
    }

    #[test]
    fn a_slice_reads_at_most_one_wrap_bit() {
        let mut t = term(5, 10, 1000);
        t.feed(&b"0123456789".repeat(300));
        let before = ffi::WRAP_READS.with(std::cell::Cell::get);
        let mut out = RowText::new();
        forcing(true, || t.read_rows(0..t.total_rows(), &mut out)).expect("read");
        assert!(out.wrapped.iter().filter(|&&w| w).count() > 250);
        assert!(ffi::WRAP_READS.with(std::cell::Cell::get) - before <= 1);
    }

    #[test]
    fn a_range_ending_on_a_spacer_head_keeps_its_wrap_bit() {
        let mut t = term(4, 5, 100);
        t.feed("abcd\u{4e2d}ef".as_bytes());
        for double in [false, true] {
            let mut out = RowText::new();
            forcing(double, || t.read_rows(0..1, &mut out)).expect("read");
            assert_eq!(out.row(0), b"abcd", "double read {double}");
            assert_eq!(out.wrapped, [true], "double read {double}");
        }
    }

    #[test]
    fn an_overwritten_spacer_head_reads_its_lines_wrap_bits() {
        let mut t = term(3, 5, 100);
        t.feed("abcd\u{4e2d}".as_bytes());
        t.feed(b"\rx\r\nyz");
        let before = ffi::WRAP_READS.with(std::cell::Cell::get);
        let mut out = RowText::new();
        forcing(true, || t.read_rows(0..3, &mut out)).expect("read");
        assert_eq!(out.wrapped, [true, false, false]);
        assert_eq!(
            ffi::WRAP_READS.with(std::cell::Cell::get) - before,
            3,
            "its two rows, then the last text row"
        );
    }

    mod merged_flags {
        use super::*;
        use proptest::prelude::*;

        /// Row content that stresses the wrap point: ASCII, wide chars,
        /// graphemes, styles, typed and coloured spaces, cursor moves,
        /// erases and line ends.
        fn piece() -> impl Strategy<Value = String> {
            prop_oneof![
                "[a-z ]{1,7}",
                Just("\u{4e2d}".to_owned()),
                Just("\u{1f600}".to_owned()),
                Just("e\u{301}".to_owned()),
                Just("\x1b[31mred\x1b[0m".to_owned()),
                Just("\x1b[41m  \x1b[0m".to_owned()),
                (1u8..4).prop_map(|n| format!("\x1b[{n}C")),
                Just("\x1b[K".to_owned()),
                Just("\x1b[1K".to_owned()),
                Just("\x1b[2X".to_owned()),
                Just("\x1b[A".to_owned()),
                Just("\r\n".to_owned()),
            ]
        }

        /// Rows of logical lines (rows joined by `WRAP`, ended by a hard row
        /// or a blank row) whose segment of the range's unwrapped text is
        /// not their rows' text back to back, or that hold a row of only
        /// spaces: the rows the merge may have to read bit by bit.
        fn irregular_rows(t: &Terminal, start: u64, bits: &[bool]) -> usize {
            let y = |i: usize| (start + i as u64) as u32;
            let rows: Vec<String> = (0..bits.len()).map(|i| raw(t, y(i), y(i), false)).collect();
            let mut lines: Vec<&[String]> = Vec::new();
            let mut i = 0;
            while i < rows.len() {
                if rows[i].is_empty() {
                    i += 1;
                    continue;
                }
                let first = i;
                while bits[i] && i + 1 < rows.len() && !rows[i + 1].is_empty() {
                    i += 1;
                }
                lines.push(&rows[first..=i]);
                i += 1;
            }
            if lines.is_empty() {
                return 0;
            }
            let unwrapped = formatted(
                t,
                y(0),
                y(rows.len() - 1),
                ffi::RowLayout {
                    unwrap: true,
                    trim: false,
                },
            );
            let segments: Vec<&str> = unwrapped.split('\n').filter(|s| !s.is_empty()).collect();
            if segments.len() != lines.len() {
                return rows.len();
            }
            let last = lines.len() - 1;
            lines
                .iter()
                .zip(&segments)
                .enumerate()
                .filter(|&(n, (line, segment))| {
                    let text = line.concat();
                    let fits = if n == last {
                        segment.starts_with(&text)
                    } else {
                        **segment == text
                    };
                    !fits || line.iter().any(|r| r.bytes().all(|b| b == b' '))
                })
                .map(|(_, (line, _))| line.len())
                .sum()
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(256))]
            #[test]
            fn merged_wrap_flags_equal_the_row_wrap_bits(
                cols in 3usize..9,
                pieces in proptest::collection::vec(piece(), 1..24),
                start in 0u64..4,
                short_by in 0u64..4,
                double in any::<bool>(),
            ) {
                let mut t = Terminal::new(4, cols, 100).expect("terminal");
                t.feed(pieces.concat().as_bytes());
                let total = t.total_rows();
                let start = start.min(total);
                // Ranges end at the screen's end or inside it, so some end on
                // a spacer head.
                let end = total.saturating_sub(short_by).max(start);
                let mut out = RowText::new();
                let before = ffi::WRAP_READS.with(std::cell::Cell::get);
                forcing(double, || t.read_rows(start..end, &mut out)).expect("read");
                let reads = ffi::WRAP_READS.with(std::cell::Cell::get) - before;
                prop_assert_eq!(out.rows() as u64, end - start);
                // Blank or not from each row read on its own, not from `out`.
                let bits: Vec<bool> = (start..end)
                    .map(|y| {
                        let y = y as u32;
                        !raw(&t, y, y, false).is_empty() && ffi::screen_row_wrapped(t.raw_handle(), y).expect("wrap")
                    })
                    .collect();
                prop_assert_eq!(&out.wrapped, &bits);
                if double {
                    let bound = 1 + irregular_rows(&t, start, &bits);
                    prop_assert!(reads <= bound, "{} WRAP reads, at most {} expected", reads, bound);
                }
            }
        }
    }

    /// The exception to the newline-only relation pinned above: with trim
    /// off, unwrapping removes the `\n` after each soft-wrapped text row and
    /// also writes one space per text-less cell ending that row, before the
    /// next row's text. Such a cell is what a spacer head becomes when the
    /// wide char it announced is overwritten (`WRAP` stays set); unwrap off
    /// leaves it out like any trailing never-written cell.
    #[test]
    fn an_overwritten_spacer_head_leaves_a_space_in_the_unwrapped_text() {
        let mut t = term(3, 5, 100);
        t.feed("abcd\u{4e2d}".as_bytes());
        t.feed(b"\rx");
        assert!(
            ffi::screen_row_wrapped(t.raw_handle(), 0).expect("wrap"),
            "the row stays wrapped"
        );
        assert_eq!(raw(&t, 0, 1, false), "abcd\nx");
        assert_eq!(
            formatted(
                &t,
                0,
                1,
                ffi::RowLayout {
                    unwrap: true,
                    trim: false
                }
            ),
            "abcd x"
        );
    }
}
