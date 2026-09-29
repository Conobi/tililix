//! Terminal styling for the command line, in cargo's palette: bold green
//! headings, bold cyan commands and flags, cyan placeholders, bold red errors.
//!
//! Renderers take a [`Paint`] and stay pure; the binary decides per stream
//! whether colour is on ([`enabled`]). JSON output is never painted.

use std::ffi::OsStr;
use std::fmt::Display;

use clap::builder::styling::{AnsiColor, Style, Styles};

/// Section headings (`Usage:`, `Options:`).
pub const HEADING: Style = AnsiColor::Green.on_default().bold();
/// Command names and flags, as typed.
pub const LITERAL: Style = AnsiColor::Cyan.on_default().bold();
/// Placeholders and values (`ID`, `[DIRECTION]`).
pub const PLACEHOLDER: Style = AnsiColor::Cyan.on_default();
/// The `error:` prefix.
pub const ERROR: Style = AnsiColor::Red.on_default().bold();
/// The `warning:` prefix.
pub const WARNING: Style = AnsiColor::Yellow.on_default().bold();
/// The `hint:`/`tip:` prefixes.
pub const HINT: Style = AnsiColor::Yellow.on_default().bold();
/// A success mark (`OK`) and state markers (`(active)`, `(focused)`).
pub const GOOD: Style = AnsiColor::Green.on_default().bold();
/// The primary item of a listing row (a window, a tab, a name).
pub const STRONG: Style = Style::new().bold();
/// Secondary fields (a pane's profile, a key's label).
pub const DIM: Style = Style::new().dimmed();
/// Titles, set apart from the fixed words around them.
pub const TITLE: Style = Style::new().italic();

/// The styles clap renders help and errors with.
pub fn clap_styles() -> Styles {
    Styles::styled()
        .header(HEADING)
        .usage(HEADING)
        .literal(LITERAL)
        .placeholder(PLACEHOLDER)
        .error(ERROR)
        .valid(LITERAL)
        .invalid(WARNING)
}

/// Whether to colour a stream: only a terminal, and only while `NO_COLOR` is
/// unset or empty (no-color.org). The CLI and the logger both decide here.
pub fn enabled(is_terminal: bool, no_color: Option<&OsStr>) -> bool {
    is_terminal && no_color.is_none_or(OsStr::is_empty)
}

/// Applies styles when colour is on, and is the identity when it is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paint {
    on: bool,
}

impl Paint {
    /// Never styles: files, pipes, `NO_COLOR`, and tests of the plain text.
    pub const PLAIN: Paint = Paint { on: false };

    pub fn new(on: bool) -> Self {
        Paint { on }
    }

    pub fn is_on(self) -> bool {
        self.on
    }

    /// `text` wrapped in `style` and a reset, or `text` alone.
    pub fn paint(self, style: Style, text: impl Display) -> String {
        if self.on {
            format!("{style}{text}{style:#}")
        } else {
            text.to_string()
        }
    }

    /// `error: message`, with the prefix styled.
    pub fn error(self, message: impl Display) -> String {
        format!("{} {message}", self.paint(ERROR, "error:"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_needs_a_terminal_and_no_no_color() {
        assert!(enabled(true, None));
        assert!(
            enabled(true, Some(OsStr::new(""))),
            "empty NO_COLOR is unset"
        );
        assert!(!enabled(true, Some(OsStr::new("1"))));
        assert!(!enabled(false, None));
    }

    #[test]
    fn plain_paint_is_the_identity_and_colour_wraps_in_a_reset() {
        assert_eq!(Paint::PLAIN.paint(ERROR, "x"), "x");
        assert_eq!(
            Paint::new(true).paint(ERROR, "x"),
            "\x1b[1m\x1b[31mx\x1b[0m"
        );
        assert_eq!(Paint::PLAIN.error("no pane 7"), "error: no pane 7");
    }
}
