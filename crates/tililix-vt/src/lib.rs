//! Safe Rust wrapper over libghostty-vt (Ghostty's VT engine).
//!
//! Provides [`Terminal`], [`Screen`], [`Cell`], and input encoding types that
//! wrap the libghostty-vt C API behind a safe Rust interface. All unsafe FFI
//! is isolated in the `ffi` module; the compiler enforces it (`unsafe_code`
//! is denied everywhere else).
//!
//! # Architecture
//!
//! - [`ffi`] -- Raw `extern "C"` declarations and their safe wrappers. All
//!   `unsafe` lives here; only its constants and types are public.
//! - [`terminal`] -- Safe terminal lifecycle: create, feed, resize, query.
//! - [`snapshot`] -- The owned frame the renderer draws, refreshed in two phases.
//! - [`cell`] -- Cell content and style attributes.
//! - [`input`] -- Key/mouse/focus encoding for PTY input.
//!
//! # Quick start
//!
//! ```no_run
//! use tililix_vt::Terminal;
//!
//! let mut term = Terminal::new(24, 80, 10_000).expect("terminal creation");
//! term.feed(b"Hello, world!");
//! let snap = term.snapshot();
//! assert_eq!(snap.screen().cell(0, 0).c, 'H');
//! ```

#![deny(unsafe_code)]

#[allow(unsafe_code)]
pub mod ffi;

pub mod callbacks;
pub mod cell;
pub mod clipboard;
pub mod compression;
pub mod hold;
pub mod input;
pub mod input_modes;
pub mod kitty_graphics;
pub mod kitty_list;
pub mod lines;
pub mod log_bridge;
#[cfg(feature = "oracle-checksum")]
pub mod oracle_checksum;
pub mod paste;
pub mod reader;
pub mod reflow;
pub mod screen;
pub mod selection;
#[cfg(test)]
mod selection_canaries;
pub mod snapshot;
pub mod terminal;

pub use cell::{Cell, CellAttributes, CellFlags, Color, Underline};
pub use compression::{CompressionStep, MemoryUsage};
pub use ffi::set_xtversion;
pub use input::{
    encode_focus, Key, KeyAction, KeyEncoder, KeyEvent, Modifiers, MouseAction, MouseButton,
    MouseEncoder,
};
pub use input_modes::InputModes;
pub use kitty_graphics::{enable_kitty_graphics, install_png_decoder, StorageStamp, TickOutcome};
pub use kitty_list::{
    draw_order, kitty_changed, ImageEntry, KittyKey, PlacementKind, PlacementLayer,
    MAX_DRAWN_ENTRIES, MAX_READ_ENTRIES,
};
pub use lines::{LineCell, LineEdit, LineRead, LineResume, LineState, LocateResume, Located};
pub use reflow::{ReflowState, ReflowStep};
pub use screen::Screen;
pub use terminal::{ProgressState, ReportedColors, Terminal, TerminalEvent};

/// Errors from libghostty-vt operations.
#[derive(Debug, thiserror::Error)]
pub enum VtError {
    /// A libghostty-vt initialization function failed.
    #[error("{0} failed with code {1}")]
    InitFailed(&'static str, i32),

    /// A libghostty-vt encoding function failed.
    #[error("{0} failed with code {1}")]
    EncodeFailed(&'static str, i32),

    /// Rows and columns must each be in `1..=u16::MAX`.
    #[error("terminal size {rows}x{cols} is outside 1..=65535")]
    InvalidSize { rows: usize, cols: usize },

    /// A read named rows outside the active screen's `total` rows.
    #[error("rows {start}..{end} are outside the screen's {total} rows")]
    RowsOutOfRange { start: u64, end: u64, total: u64 },

    /// A lazy reflow step failed (invalid limits or out of memory) and changed nothing.
    #[error("reflow step failed with code {0}")]
    ReflowFailed(i32),

    /// A libghostty-vt read (formatter, grid ref, line index) failed.
    #[error("{0} failed with code {1}")]
    ReadFailed(&'static str, i32),

    /// A read's text broke the formatter's pinned contract (no return code).
    #[error("unexpected row text: {0}")]
    UnexpectedText(&'static str),
}

/// `text` printed as an OSC 8 link to `uri` (ST-terminated), for tests.
#[cfg(test)]
pub(crate) fn osc8(uri: &str, text: &str) -> Vec<u8> {
    format!("\x1b]8;;{uri}\x1b\\{text}\x1b]8;;\x1b\\").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stored working directory round-trips (non-UTF-8 included), is
    /// cleared by `None`, and is untouched by OSC 7.
    #[test]
    fn pwd_round_trips_and_clears() {
        use std::os::unix::ffi::OsStrExt;
        let mut term = Terminal::new(24, 80, 1_000).expect("terminal creation should succeed");
        assert_eq!(term.pwd(), None);
        let dir = std::path::Path::new(std::ffi::OsStr::from_bytes(b"/tmp/caf\xc3\xa9 \xff"));
        term.set_pwd(Some(dir));
        assert_eq!(term.pwd().as_deref(), Some(dir));
        term.feed(b"\x1b]7;file://localhost/elsewhere\x07");
        assert_eq!(term.pwd().as_deref(), Some(dir));
        term.set_pwd(None);
        assert_eq!(term.pwd(), None);
    }

    /// libghostty-vt now stores OSC 7 and ConEmu OSC 9;9 payloads raw (a URL,
    /// possibly remote); neither may replace the validated directory.
    #[test]
    fn pwd_ignores_osc7_and_osc9_9() {
        let mut term = Terminal::new(24, 80, 1_000).expect("terminal creation should succeed");
        let dir = std::path::Path::new("/tmp");
        term.set_pwd(Some(dir));
        term.feed(b"\x1b]7;file://elsewhere.example/etc\x07");
        term.feed(b"\x1b]9;9;/etc\x07");
        assert_eq!(term.pwd().as_deref(), Some(dir));
    }

    /// Grid sizes outside libghostty-vt's `uint16_t` range (or zero) are
    /// refused instead of wrapping to a different size.
    #[test]
    fn new_rejects_sizes_outside_u16() {
        let too_big = usize::from(u16::MAX) + 1;
        for (rows, cols) in [(24, too_big), (too_big, 80), (0, 80), (24, 0)] {
            assert!(
                matches!(
                    Terminal::new(rows, cols, 100),
                    Err(VtError::InvalidSize { .. })
                ),
                "{rows}x{cols} should be refused"
            );
        }
        let edge = Terminal::new(1, usize::from(u16::MAX), 0).expect("u16::MAX cols fits");
        assert_eq!(edge.cols(), usize::from(u16::MAX));
    }

    /// Feed "Hello" and verify cursor position and cell content.
    #[test]
    fn feed_hello_cursor_and_cells() {
        let mut term = Terminal::new(24, 80, 10_000).expect("terminal creation should succeed");
        term.feed(b"Hello");

        let snap = term.snapshot();
        let screen = snap.screen();
        let cursor = snap
            .cursor()
            .expect("cursor should be in the viewport right after feeding 'Hello'");

        // Cursor should be at row 0, col 5 (after "Hello").
        assert_eq!((cursor.row, cursor.col), (0, 5), "cursor after 'Hello'");

        // First cell should be 'H'.
        assert_eq!(screen.cell(0, 0).c, 'H');
        assert_eq!(screen.cell(0, 1).c, 'e');
        assert_eq!(screen.cell(0, 2).c, 'l');
        assert_eq!(screen.cell(0, 3).c, 'l');
        assert_eq!(screen.cell(0, 4).c, 'o');
    }

    /// When the cursor's row is scrolled out of the visible viewport (up into
    /// scrollback history), `cursor()` must report `None` rather than the
    /// ambiguous `(0, 0)` sentinel — otherwise the renderer paints a phantom
    /// block cursor in the top-left corner while the user browses history.
    #[test]
    fn cursor_none_when_scrolled_out_of_viewport() {
        let mut term = Terminal::new(5, 20, 10_000).expect("terminal creation should succeed");
        // Push well past 5 rows so history accumulates; the active cursor then
        // sits at the bottom of the visible area.
        for _ in 0..50 {
            term.feed(b"line\r\n");
        }

        assert!(
            term.scrollback_rows() > 0,
            "expected scrollback after feeding 50 lines into a 5-row terminal"
        );
        assert!(
            term.snapshot().cursor().is_some(),
            "cursor should be visible while the viewport is pinned to the bottom"
        );

        // Scroll all the way up into history: the active cursor row is now
        // below the visible viewport.
        term.scroll_viewport_delta(-1000);
        assert_eq!(
            term.snapshot().cursor(),
            None,
            "cursor must be None when scrolled out of the viewport"
        );

        // Returning to the bottom brings the cursor back into view.
        term.scroll_viewport_bottom();
        assert!(
            term.snapshot().cursor().is_some(),
            "cursor should return once the viewport is back at the bottom"
        );
    }

    /// Feed an SGR color sequence and verify the cell has the correct fg color.
    #[test]
    fn sgr_color_sequence() {
        let mut term = Terminal::new(24, 80, 10_000).expect("terminal creation should succeed");

        // ESC[38;2;255;0;128m sets 24-bit fg to (255, 0, 128), then print 'X'.
        term.feed(b"\x1b[38;2;255;0;128mX");

        let snap = term.snapshot();

        let screen = snap.screen();
        let cell = screen.cell(0, 0);
        assert_eq!(cell.c, 'X');

        match cell.attrs.fg {
            Color::Rgb(r, g, b) => {
                assert_eq!(r, 255, "fg red");
                assert_eq!(g, 0, "fg green");
                assert_eq!(b, 128, "fg blue");
            }
            Color::Default => panic!("expected Rgb fg color, got Default"),
        }
    }

    /// Resize the terminal and verify new dimensions.
    #[test]
    fn resize_terminal() {
        let mut term = Terminal::new(24, 80, 10_000).expect("terminal creation should succeed");
        assert_eq!(term.rows(), 24);
        assert_eq!(term.cols(), 80);

        term.resize(40, 120).expect("valid size");
        assert_eq!(term.rows(), 40);
        assert_eq!(term.cols(), 120);

        let snap = term.snapshot();

        let screen = snap.screen();
        assert_eq!(screen.rows(), 40);
        assert_eq!(screen.cols(), 120);
    }

    /// Verify terminal reset clears state.
    #[test]
    fn terminal_reset() {
        let mut term = Terminal::new(24, 80, 10_000).expect("terminal creation should succeed");
        term.feed(b"Hello");

        // After reset, the screen should be empty.
        term.reset();
        let snap = term.snapshot();
        let screen = snap.screen();
        assert_eq!(screen.cell(0, 0).c, ' ');
    }

    /// Verify bold attribute via SGR.
    #[test]
    fn sgr_bold() {
        let mut term = Terminal::new(24, 80, 10_000).expect("terminal creation should succeed");
        // ESC[1m enables bold, then print 'B'.
        term.feed(b"\x1b[1mB");

        let snap = term.snapshot();

        let screen = snap.screen();
        let cell = screen.cell(0, 0);
        assert_eq!(cell.c, 'B');
        assert!(cell.attrs.bold, "expected bold attribute");
    }

    /// Verify key encoder can be created and produces output.
    #[test]
    fn key_encoder_basic() {
        let encoder = KeyEncoder::new();
        assert!(encoder.is_ok(), "key encoder creation should succeed");
    }

    /// Verify Enter and Backspace produce correct byte sequences.
    #[test]
    fn key_encoder_enter_backspace() {
        let mut encoder = KeyEncoder::new().expect("encoder");
        let terminal = Terminal::new(24, 80, 10_000).expect("terminal");
        encoder.sync_from_terminal(&terminal);

        let enter = encoder
            .encode(Key::Enter, KeyAction::Press, Modifiers::default(), None)
            .expect("enter encode");
        assert_eq!(enter, vec![13], "Enter should produce CR (0x0D)");

        let backspace = encoder
            .encode(Key::Backspace, KeyAction::Press, Modifiers::default(), None)
            .expect("backspace encode");
        assert_eq!(backspace, vec![127], "Backspace should produce DEL (0x7F)");
    }

    /// With Kitty "report all keys" and "report associated text", a key
    /// encoded with no text (`None` or `""`) after one with text must carry
    /// neither the previous text nor its codepoint.
    #[test]
    fn key_encoder_drops_text_of_previous_event() {
        let mut term = Terminal::new(24, 80, 0).expect("terminal creation");
        // Kitty flags 1 | 8 | 16: disambiguate, report all keys, report text.
        term.feed(b"\x1b[>25u");
        let mut encoder = KeyEncoder::new().expect("encoder");
        encoder.sync_from_terminal(&term);
        let press = KeyAction::Press;
        let mods = Modifiers::default();

        for empty in [None, Some("")] {
            let a = encoder
                .encode(Key::Letter('a'), press, mods, Some("a"))
                .expect("encode a");
            assert!(
                a.ends_with(b";97u"),
                "associated text missing, Kitty flags inactive: {a:?}"
            );
            let enter = encoder
                .encode(Key::Enter, press, mods, empty)
                .expect("encode Enter");
            assert_eq!(
                enter, b"\x1b[13u",
                "text {empty:?}: Enter carried the previous text"
            );

            encoder
                .encode(Key::Letter('a'), press, mods, Some("a"))
                .expect("encode a");
            let b = encoder
                .encode(Key::Letter('b'), press, mods, empty)
                .expect("encode b");
            assert!(
                !b.starts_with(b"\x1b[97"),
                "text {empty:?}: b reused a's codepoint: {b:?}"
            );
        }
    }

    /// Verify DECSCUSR cursor style changes are reflected.
    #[test]
    fn cursor_style_changes_via_decscusr() {
        let mut term = Terminal::new(24, 80, 10_000).expect("terminal");
        let mut shape_after = |seq: &[u8]| {
            term.feed(seq);
            term.snapshot()
                .cursor()
                .expect("cursor in the viewport")
                .shape
        };
        assert_eq!(shape_after(b"\x1b[5 q"), snapshot::CursorShape::Bar);
        assert_eq!(shape_after(b"\x1b[1 q"), snapshot::CursorShape::Block);
        assert_eq!(shape_after(b"\x1b[3 q"), snapshot::CursorShape::Underline);
    }

    /// Verify focus encoding produces bytes.
    #[test]
    fn focus_encode() {
        let gained = encode_focus(true).expect("focus encode gained");
        assert!(!gained.is_empty(), "focus gained should produce bytes");

        let lost = encode_focus(false).expect("focus encode lost");
        assert!(!lost.is_empty(), "focus lost should produce bytes");
    }

    /// A focus change reaches the program once, and only while DECSET 1004 is on.
    #[test]
    fn focus_changes_are_reported_once_while_mode_1004_is_set() {
        let mut term = Terminal::new(24, 80, 100).expect("terminal");
        assert_eq!(term.set_focused(true), None, "mode 1004 is off");
        term.feed(b"\x1b[?1004h");
        assert_eq!(term.set_focused(true), None, "focus did not change");
        assert_eq!(term.set_focused(false).as_deref(), Some(&b"\x1b[O"[..]));
        assert_eq!(term.set_focused(false), None, "focus did not change");
        assert_eq!(term.set_focused(true).as_deref(), Some(&b"\x1b[I"[..]));
        term.feed(b"\x1b[?1004l");
        assert_eq!(term.set_focused(false), None, "mode 1004 is off again");
    }

    /// Enabling DECSET 1004 answers with the current focus, as Ghostty does.
    #[test]
    fn enabling_mode_1004_reports_the_current_focus() {
        let mut term = Terminal::new(24, 80, 100).expect("terminal");
        let mut replies = callbacks::Replies::default();
        let mut replies_after = |term: &mut Terminal, bytes: &[u8]| {
            term.feed(bytes);
            term.drain_write_pty_into(&mut replies);
            replies.iter().map(<[u8]>::to_vec).collect::<Vec<_>>()
        };
        term.set_focused(true);
        assert_eq!(replies_after(&mut term, b"\x1b[?1004h"), [b"\x1b[I"]);
        assert!(replies_after(&mut term, b"text").is_empty(), "already on");
        assert!(replies_after(&mut term, b"\x1b[?1004l").is_empty());
        term.set_focused(false);
        assert_eq!(replies_after(&mut term, b"\x1b[?1004h"), [b"\x1b[O"]);
    }

    /// Verify content remains visible after a resize that changes both rows
    /// and columns. Regression test for a libghostty-vt cursor-preservation
    /// underflow that created thousands of blank rows when the pre-resize
    /// cursor Y exceeded the post-resize row count.
    #[test]
    fn content_visible_after_column_resize() {
        let test_cases = [
            (40, 100, 24, 80, 100, "shrink rows and cols"),
            (52, 213, 29, 88, 50, "fullscreen to windowed"),
            (24, 80, 24, 120, 50, "widen cols same rows"),
            (40, 100, 24, 80, 10, "small content"),
        ];

        for (start_rows, start_cols, end_rows, end_cols, num_lines, label) in test_cases {
            let mut term =
                Terminal::new(start_rows, start_cols, 10_000).expect("terminal creation");
            let _ = term.snapshot();

            for i in 0..num_lines {
                let content = format!("L{:03}", i);
                let padding = "x".repeat(start_cols.saturating_sub(content.len() + 2));
                let line = format!("{}{}\r\n", content, padding);
                term.feed(line.as_bytes());
            }
            let _ = term.snapshot();

            term.resize(end_rows, end_cols).expect("valid size");
            let snap = term.snapshot();
            let screen = snap.screen();

            let mut non_empty = 0;
            for row in 0..screen.rows() {
                for col in 0..screen.cols() {
                    if screen.cell(row, col).has_text() {
                        non_empty += 1;
                        break;
                    }
                }
            }

            assert!(
                non_empty > 0,
                "{}: viewport should show content after {}x{}→{}x{} resize ({} lines fed, got 0/{} non-empty rows)",
                label, start_cols, start_rows, end_cols, end_rows, num_lines, screen.rows()
            );
        }
    }

    /// Verify the compact Cell struct fits within the 32-byte budget.
    #[test]
    fn cell_size_within_budget() {
        let size = std::mem::size_of::<Cell>();
        assert!(size <= 32, "Cell should be <= 32 bytes, got {size}");
    }

    /// CJK wide characters should set WIDE_CHAR on the first column
    /// and WIDE_CHAR_SPACER on the trailing column.
    #[test]
    fn wide_char_cjk_flags() {
        let mut term = Terminal::new(24, 80, 100).expect("terminal creation should succeed");
        // Feed a CJK character (中, U+4E2D, East Asian Wide).
        term.feed("中".as_bytes());
        let snap = term.snapshot();
        let screen = snap.screen();
        let first = screen.cell(0, 0);
        assert_eq!(first.c, '中');
        assert!(
            first.flags.contains(CellFlags::WIDE_CHAR),
            "first column should have WIDE_CHAR flag"
        );
        let spacer = screen.cell(0, 1);
        assert!(
            spacer.flags.contains(CellFlags::WIDE_CHAR_SPACER),
            "second column should have WIDE_CHAR_SPACER flag"
        );
        assert_eq!(spacer.c, '\0', "spacer cell should have null char");
    }

    /// Multi-codepoint grapheme clusters (combining marks) should set
    /// HAS_EXTRA and round-trip correctly through write_grapheme.
    #[test]
    fn multi_codepoint_grapheme_extra() {
        let mut term = Terminal::new(24, 80, 100).expect("terminal creation should succeed");
        // Feed 'e' followed by combining acute accent (U+0301) → 'é'.
        term.feed("e\u{0301}".as_bytes());
        let snap = term.snapshot();
        let screen = snap.screen();
        let cell = screen.cell(0, 0);
        // The primary char is 'e' (base character).
        assert_eq!(cell.c, 'e');
        // HAS_EXTRA should be set for the combining sequence.
        assert!(
            cell.flags.contains(CellFlags::HAS_EXTRA),
            "combining sequence should set HAS_EXTRA"
        );
        assert!(
            cell.extra.is_some(),
            "extra should contain the full cluster"
        );
        // write_grapheme should produce the full combining sequence.
        let mut buf = String::new();
        cell.write_grapheme(&mut buf);
        assert_eq!(buf, "e\u{0301}");
    }

    /// A long grapheme cluster (many combining marks) must not crash or
    /// corrupt memory. This exercises the dynamically-sized codepoints buffer
    /// in sync_screen — a fixed [u32; 16] would overflow with >16 codepoints.
    #[test]
    fn long_grapheme_cluster_no_overflow() {
        let mut term = Terminal::new(24, 80, 100).expect("terminal creation should succeed");
        // Build a base character followed by 20 combining acute accents (U+0301).
        // This is a single grapheme cluster with 21 codepoints — well beyond 16.
        let mut zalgo = String::from("a");
        for _ in 0..20 {
            zalgo.push('\u{0301}');
        }
        term.feed(zalgo.as_bytes());
        let snap = term.snapshot();
        let screen = snap.screen();
        let cell = screen.cell(0, 0);
        assert_eq!(cell.c, 'a', "base character should be 'a'");
        // The cell should have captured the full grapheme (or at least not crashed).
        let mut buf = String::new();
        cell.write_grapheme(&mut buf);
        assert_eq!(
            buf, zalgo,
            "the whole 21-codepoint cluster reaches the snapshot"
        );
    }

    /// Cell::write_grapheme produces the correct output for single chars.
    #[test]
    fn write_grapheme_single_char() {
        let cell = Cell {
            c: 'A',
            flags: CellFlags::empty(),
            attrs: cell::CellAttributes::default(),
            extra: None,
        };
        let mut buf = String::new();
        cell.write_grapheme(&mut buf);
        assert_eq!(buf, "A");
    }

    /// Cell::has_text returns false for blanks and spacers.
    #[test]
    fn has_text_blank_and_spacer() {
        let blank = Cell::default();
        assert!(!blank.has_text(), "blank cell should not have text");

        let spacer = Cell {
            c: '\0',
            flags: CellFlags::WIDE_CHAR_SPACER,
            attrs: cell::CellAttributes::default(),
            extra: None,
        };
        assert!(!spacer.has_text(), "spacer cell should not have text");
    }

    #[test]
    fn image_placeholder_is_recognised_by_its_codepoint() {
        let mut cell = Cell::default();
        assert!(!cell.is_image_placeholder());
        cell.c = Cell::IMAGE_PLACEHOLDER;
        assert!(cell.is_image_placeholder());
        cell.c = '\u{10EEED}';
        assert!(
            !cell.is_image_placeholder(),
            "the neighbouring codepoint is text"
        );
    }

    /// `n` lines of the given kind: plain ASCII, long (60 columns, so it
    /// wraps on narrow grids), SGR-heavy (a new 256-colour fg/bg pair per
    /// line, which fills page style tables), or wide characters plus
    /// combining graphemes.
    fn scrollback_lines(kind: &str, start: usize, n: usize) -> String {
        (start..start + n)
            .map(|i| match kind {
                "plain" => format!("{i}\r\n"),
                "long" => format!("{i:<60}\r\n"),
                "sgr" => format!(
                    "\x1b[38;5;{};48;5;{};1;3;4m{i}\x1b[0m\r\n",
                    i % 256,
                    (i * 7) % 256
                ),
                _ => format!("{i} \u{1F600}\u{4E2D}e\u{301}a\u{308}\u{200D}\r\n"),
            })
            .collect()
    }

    /// Rows of a ~400 KB page at `cols`, measured independently of
    /// `scrollback_page_margin` so a broken margin cannot shrink the feed.
    fn page_rows_estimate(cols: usize) -> usize {
        400_000 / (8 + 8 * cols)
    }

    /// Feeds `lines` plus three pages of history, checking every eighth of a
    /// page (pruning drops a whole page, so a dip lasts that long) that at
    /// least `lines` are kept once that many were written, and never more
    /// than `lines` plus the page margin.
    fn assert_retains(term: &mut Terminal, kind: &str, lines: usize) {
        let page = page_rows_estimate(term.cols());
        let total = lines + 3 * page;
        let chunk = (page / 8).max(1);
        let mut fed = 0;
        while fed < total {
            term.feed(scrollback_lines(kind, fed, chunk).as_bytes());
            fed += chunk;
            let kept = term.scrollback_rows() as usize;
            let cols = term.cols();
            let ceiling = lines + crate::terminal::scrollback_page_margin(cols);
            let written = fed.saturating_sub(term.rows());
            assert!(
                kept >= lines.min(written),
                "{kind} cols={cols} lines={lines}: kept {kept} after {fed} lines",
            );
            assert!(
                kept <= ceiling,
                "{kind} cols={cols} lines={lines}: kept {kept} > ceiling {ceiling}",
            );
        }
    }

    /// The configured line count is a floor, whatever the width or content:
    /// libghostty-vt prunes whole pages, so we ask it for one page more.
    #[test]
    fn scrollback_keeps_at_least_configured_lines() {
        for &lines in &[100, 1_000, 10_000] {
            for &cols in &[20, 80, 100, 300] {
                for kind in ["plain", "sgr", "wide"] {
                    let mut term = Terminal::new(24, cols, lines).expect("terminal creation");
                    assert_retains(&mut term, kind, lines);
                }
            }
        }
    }

    /// Zero lines means unlimited history: nothing is pruned, at any width.
    #[test]
    fn scrollback_zero_keeps_everything() {
        const FED: usize = 5_000;
        for &cols in &[20, 80, 300] {
            let mut term = Terminal::new(24, cols, 0).expect("terminal creation");
            term.feed(scrollback_lines("plain", 0, FED).as_bytes());
            assert_eq!(term.scrollback_rows() as usize, FED - 24 + 1, "cols={cols}");
        }
    }

    /// The page margin depends on the width, so a resize must keep the floor.
    #[test]
    fn scrollback_floor_survives_resize() {
        let lines = 1_000;
        let mut term = Terminal::new(24, 80, lines).expect("terminal creation");
        term.feed(scrollback_lines("plain", 0, 5_000).as_bytes());
        for &cols in &[300, 20, 100] {
            term.resize(24, cols).expect("valid size");
            assert_retains(&mut term, "sgr", lines);
        }
    }

    /// Reflow rebuilds pages at the new width and prunes them against the
    /// limit in force, so a resize must not drop full history below the floor.
    /// Wrapped lines only take part when narrowing: widening unwraps them,
    /// which legitimately shrinks the history counted in rows.
    #[test]
    fn scrollback_floor_holds_right_after_resize() {
        let lines = 1_000;
        for &(from, to) in &[(300, 20), (100, 20), (20, 300), (80, 100)] {
            for kind in ["plain", "long", "sgr"] {
                if kind == "long" && to > from {
                    continue;
                }
                let mut term = Terminal::new(24, from, lines).expect("terminal creation");
                let fill = lines + 3 * page_rows_estimate(from);
                term.feed(scrollback_lines(kind, 0, fill).as_bytes());
                term.resize(24, to).expect("valid size");
                let kept = term.scrollback_rows() as usize;
                assert!(kept >= lines, "{kind} {from}->{to} cols: kept {kept}");
            }
        }
    }

    /// `resize` refuses sizes outside `1..=u16::MAX` and keeps the old grid.
    #[test]
    fn resize_rejects_sizes_outside_u16() {
        let mut term = Terminal::new(24, 80, 100).expect("terminal creation");
        let too_big = usize::from(u16::MAX) + 1;
        for (rows, cols) in [(24, too_big), (too_big, 80), (0, 80), (24, 0)] {
            assert!(
                matches!(term.resize(rows, cols), Err(VtError::InvalidSize { .. })),
                "{rows}x{cols} should be refused"
            );
            assert_eq!((term.rows(), term.cols()), (24, 80));
        }
    }

    /// A fresh terminal should not have bracketed paste mode enabled.
    #[test]
    fn bracketed_paste_default_off() {
        let term = Terminal::new(24, 80, 10_000).expect("terminal creation should succeed");
        assert!(!term.is_bracketed_paste());
    }

    /// Sending DECSET 2004 should enable bracketed paste mode.
    #[test]
    fn bracketed_paste_enable_via_decset() {
        let mut term = Terminal::new(24, 80, 10_000).expect("terminal creation should succeed");
        term.feed(b"\x1b[?2004h");
        let _ = term.snapshot();
        assert!(term.is_bracketed_paste());
    }

    /// Sending DECRST 2004 should disable bracketed paste mode.
    #[test]
    fn bracketed_paste_disable_via_decrst() {
        let mut term = Terminal::new(24, 80, 10_000).expect("terminal creation should succeed");
        term.feed(b"\x1b[?2004h");
        let _ = term.snapshot();
        assert!(term.is_bracketed_paste());
        term.feed(b"\x1b[?2004l");
        let _ = term.snapshot();
        assert!(!term.is_bracketed_paste());
    }

    /// libghostty must know the pixel size right after creation, before any
    /// real resize: Kitty placements sized in cells are 0 px otherwise.
    #[test]
    fn set_cell_size_updates_libghostty_pixel_size() {
        let mut term = Terminal::new(24, 80, 1_000).expect("terminal creation should succeed");
        let (w, h) = term.pixel_size();
        assert!(
            w > 0 && h > 0,
            "fresh terminal has a zero pixel size: {w}x{h}"
        );

        term.set_cell_size(10, 20);
        assert_eq!(term.pixel_size(), (800, 480));

        term.resize(30, 100).expect("valid size");
        assert_eq!(term.pixel_size(), (1000, 600));
    }

    /// A placement sized in cells must get a non-zero grid and pixel size
    /// on a terminal that was never resized after creation.
    #[test]
    fn kitty_placement_sized_in_cells_has_pixel_size_without_resize() {
        let mut term = Terminal::new(24, 80, 1_000).expect("terminal creation should succeed");
        enable_kitty_graphics(&mut term, 1024 * 1024).expect("kitty graphics enabled");
        term.set_cell_size(10, 20);
        // 1x1 RGBA pixel, placed over 4 columns x 2 rows, quiet mode.
        term.feed(b"\x1b_Ga=T,f=32,s=1,v=1,c=4,r=2,i=7,q=2;AAAA/w==\x1b\\");
        let snap = term.snapshot();
        let infos: Vec<_> = snap.kitty().entries.clone();

        assert_eq!(infos.len(), 1, "expected exactly one placement");
        let info = infos[0];
        assert_eq!((info.grid_cols, info.grid_rows), (4, 2));
        assert_eq!((info.pixel_width, info.pixel_height), (40, 40));
    }

    /// A line longer than the width soft-wraps its first row; a short line
    /// and the last row of the long one do not.
    #[test]
    fn soft_wrap_flag_follows_line_length() {
        let mut term = Terminal::new(5, 10, 0).expect("terminal creation");
        term.feed(b"short\r\n0123456789abc");
        let snap = term.snapshot();
        let screen = snap.screen();
        assert!(!screen.is_row_wrapped(0), "a short line is not wrapped");
        assert!(
            screen.is_row_wrapped(1),
            "an over-long line wraps its first row"
        );
        assert!(
            !screen.is_row_wrapped(2),
            "the continuation row ends the line"
        );
    }
}
