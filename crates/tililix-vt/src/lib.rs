//! Safe Rust wrapper over libghostty-vt (Ghostty's VT engine).
//!
//! Provides [`Terminal`], [`Screen`], [`Cell`], and input encoding types that
//! wrap the libghostty-vt C API behind a safe Rust interface. All unsafe FFI
//! is isolated in the private `ffi` module.
//!
//! # Architecture
//!
//! - `ffi` (private) -- Raw `extern "C"` declarations. All `unsafe` lives here.
//! - [`terminal`] -- Safe terminal lifecycle: create, feed, resize, query.
//! - [`screen`] -- The visible cell grid with dirty tracking.
//! - [`cell`] -- Cell content and style attributes.
//! - [`input`] -- Key/mouse/focus encoding for PTY input.
//!
//! # Quick start
//!
//! ```no_run
//! use tililix_vt::Terminal;
//!
//! let mut term = Terminal::new(24, 80).expect("terminal creation");
//! term.feed(b"Hello, world!");
//! let screen = term.screen();
//! assert_eq!(screen.cell(0, 0).grapheme, "H");
//! ```

pub mod ffi;

pub mod cell;
pub mod input;
pub mod screen;
pub mod terminal;

pub use cell::{Cell, CellAttributes, Color};
pub use input::{
    encode_focus, Key, KeyAction, KeyEncoder, Modifiers, MouseAction, MouseButton, MouseEncoder,
};
pub use screen::Screen;
pub use terminal::{Terminal, TerminalEvent};

/// Errors from libghostty-vt operations.
#[derive(Debug, thiserror::Error)]
pub enum VtError {
    /// A libghostty-vt initialization function failed.
    #[error("{0} failed with code {1}")]
    InitFailed(&'static str, i32),

    /// A libghostty-vt encoding function failed.
    #[error("{0} failed with code {1}")]
    EncodeFailed(&'static str, i32),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed "Hello" and verify cursor position and cell content.
    #[test]
    fn feed_hello_cursor_and_cells() {
        let mut term = Terminal::new(24, 80).expect("terminal creation should succeed");
        term.feed(b"Hello");

        let screen = term.screen();
        let (row, col) = term.cursor();

        // Cursor should be at row 0, col 5 (after "Hello").
        assert_eq!(row, 0, "cursor row after 'Hello'");
        assert_eq!(col, 5, "cursor col after 'Hello'");

        // First cell should be 'H'.
        assert_eq!(screen.cell(0, 0).grapheme, "H");
        assert_eq!(screen.cell(0, 1).grapheme, "e");
        assert_eq!(screen.cell(0, 2).grapheme, "l");
        assert_eq!(screen.cell(0, 3).grapheme, "l");
        assert_eq!(screen.cell(0, 4).grapheme, "o");
    }

    /// Feed an SGR color sequence and verify the cell has the correct fg color.
    #[test]
    fn sgr_color_sequence() {
        let mut term = Terminal::new(24, 80).expect("terminal creation should succeed");

        // ESC[38;2;255;0;128m sets 24-bit fg to (255, 0, 128), then print 'X'.
        term.feed(b"\x1b[38;2;255;0;128mX");

        let screen = term.screen();
        let cell = screen.cell(0, 0);
        assert_eq!(cell.grapheme, "X");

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
        let mut term = Terminal::new(24, 80).expect("terminal creation should succeed");
        assert_eq!(term.rows(), 24);
        assert_eq!(term.cols(), 80);

        term.resize(40, 120);
        assert_eq!(term.rows(), 40);
        assert_eq!(term.cols(), 120);

        let screen = term.screen();
        assert_eq!(screen.rows(), 40);
        assert_eq!(screen.cols(), 120);
    }

    /// Verify terminal reset clears state.
    #[test]
    fn terminal_reset() {
        let mut term = Terminal::new(24, 80).expect("terminal creation should succeed");
        term.feed(b"Hello");

        // After reset, the screen should be empty.
        term.reset();
        let screen = term.screen();
        assert_eq!(screen.cell(0, 0).grapheme, " ");
    }

    /// Verify bold attribute via SGR.
    #[test]
    fn sgr_bold() {
        let mut term = Terminal::new(24, 80).expect("terminal creation should succeed");
        // ESC[1m enables bold, then print 'B'.
        term.feed(b"\x1b[1mB");

        let screen = term.screen();
        let cell = screen.cell(0, 0);
        assert_eq!(cell.grapheme, "B");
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
        let terminal = Terminal::new(24, 80).expect("terminal");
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

    /// Verify focus encoding produces bytes.
    #[test]
    fn focus_encode() {
        let gained = encode_focus(true).expect("focus encode gained");
        assert!(!gained.is_empty(), "focus gained should produce bytes");

        let lost = encode_focus(false).expect("focus encode lost");
        assert!(!lost.is_empty(), "focus lost should produce bytes");
    }
}
