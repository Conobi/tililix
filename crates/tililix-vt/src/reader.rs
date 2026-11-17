//! Plain-text reads of screen rows, the input of the alternate screen's
//! search. Grid refs never outlive a call; every method takes the `Terminal`,
//! so the caller holds the terminal lock.
//!
//! Screen rows are SCREEN coordinates of the active screen: row 0 is the
//! oldest scrollback row, the visible screen is
//! `scrollback_rows()..total_rows()`.

use std::ops::Range;

use crate::ffi;
use crate::terminal::Terminal;
use crate::VtError;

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
    /// formatter pass plus one wrap-flag call over the range; each compressed
    /// page is decoded once into scratch memory for each, never restored.
    /// The first row is found by one walk from the top of the history.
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
    /// padded), then sets the wrap flags from one range call and trims the
    /// trailing spaces off rows that end a line. Neither pass restores a
    /// compressed page.
    fn format_rows(&self, y0: u32, y1: u32, out: &mut RowText) -> Result<(), VtError> {
        let failed = |(what, rc): (&'static str, i32)| VtError::ReadFailed(what, rc);
        let range = ffi::ScreenRows::new(self, y0, y1).map_err(failed)?;
        range.format(ROWS, &mut out.bytes).map_err(failed)?;
        split_lines(out, y1 - y0 + 1)?;
        range.wrapped(&mut out.wrapped).map_err(failed)?;
        for i in 0..out.rows() {
            // A blank row never continues a line.
            if out.row(i).is_empty() {
                out.wrapped[i] = false;
            }
        }
        trim_line_ends(out);
        Ok(())
    }

    /// Rows of the active screen, scrollback included.
    pub fn total_rows(&self) -> u64 {
        ffi::terminal_total_rows(self.raw_handle()) as u64
    }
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

    /// `n` lines "line 0".. through `t`.
    fn lines(t: &mut Terminal, range: std::ops::Range<usize>) {
        for i in range {
            t.feed(format!("line {i}\r\n").as_bytes());
        }
    }

    #[test]
    fn the_primary_history_is_unchanged_by_the_alternate_screen() {
        let mut t = term(5, 20, 1000);
        lines(&mut t, 0..20);
        let history = t.scrollback_rows();
        let before = raw(&t, 0, history as u32 - 1, false);
        t.feed(b"\x1b[?1049h");
        for i in 0..40 {
            t.feed(format!("alt {i}\r\n").as_bytes());
        }
        t.feed(b"\x1b[?1049l");
        assert_eq!(t.scrollback_rows(), history);
        assert_eq!(raw(&t, 0, history as u32 - 1, false), before);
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
        let mut out = RowText::new();
        t.read_rows(0..1, &mut out).expect("rows in range");
        assert_eq!(out.rows(), 1);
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

    use super::split_lines;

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
    fn a_range_ending_on_a_spacer_head_keeps_its_wrap_bit() {
        let mut t = term(4, 5, 100);
        t.feed("abcd\u{4e2d}ef".as_bytes());
        let mut out = RowText::new();
        t.read_rows(0..1, &mut out).expect("read");
        assert_eq!(out.row(0), b"abcd");
        assert_eq!(out.wrapped, [true]);
    }

    #[test]
    fn an_overwritten_spacer_head_reads_its_lines_wrap_bits() {
        let mut t = term(3, 5, 100);
        t.feed("abcd\u{4e2d}".as_bytes());
        t.feed(b"\rx\r\nyz");
        let mut out = RowText::new();
        t.read_rows(0..3, &mut out).expect("read");
        assert_eq!(out.wrapped, [true, false, false]);
    }

    mod range_flags {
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

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(256))]
            #[test]
            fn range_wrap_flags_equal_the_row_wrap_bits(
                cols in 3usize..9,
                pieces in proptest::collection::vec(piece(), 1..24),
                start in 0u64..4,
                short_by in 0u64..4,
            ) {
                let mut t = Terminal::new(4, cols, 100).expect("terminal");
                t.feed(pieces.concat().as_bytes());
                let total = t.total_rows();
                let start = start.min(total);
                // Ranges end at the screen's end or inside it, so some end on
                // a spacer head.
                let end = total.saturating_sub(short_by).max(start);
                let mut out = RowText::new();
                t.read_rows(start..end, &mut out).expect("read");
                prop_assert_eq!(out.rows() as u64, end - start);
                // Blank or not from each row read on its own, not from `out`.
                let bits: Vec<bool> = (start..end)
                    .map(|y| {
                        let y = y as u32;
                        !raw(&t, y, y, false).is_empty() && ffi::screen_row_wrapped(t.raw_handle(), y).expect("wrap")
                    })
                    .collect();
                prop_assert_eq!(&out.wrapped, &bits);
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
