//! The font picker's preview sample: the VT bytes the picker feeds its terminal and the frame
//! golden renders, so both show the same text.

/// Rows of [`FONT_PREVIEW_SAMPLE`]: a terminal of this height shows all of it.
pub const FONT_PREVIEW_ROWS: usize = 10;

/// Columns of the preview terminal: one more than the widest row, so no row wraps.
pub const FONT_PREVIEW_COLS: usize = 48;

/// A powerline prompt with icons, `ls`-style output with file icons, ligature candidates,
/// look-alike glyphs and brackets in a box-drawing frame, bold and italic words, six ANSI
/// colours, and a status line with an icon. Rows end in CR LF; the last has no line end.
pub const FONT_PREVIEW_SAMPLE: &[u8] = concat!(
    "\x1b[30;44m \u{F015} ~/tililix \x1b[34;42m\u{E0B0}\x1b[30;42m \u{E0A0} main ",
    "\x1b[32;49m\u{E0B0}\x1b[0m ls\r\n",
    "\x1b[1;34m\u{F07B} src\x1b[0m  \x1b[33m\u{E7A8} main.rs\x1b[0m  ",
    "\u{E615} Cargo.toml  \u{F48A} README.md\r\n",
    "\x1b[1;34m\u{F07B} tests\x1b[0m  \x1b[32m\u{F489} build.sh\x1b[0m  ",
    "\u{E60B} theme.json  \u{F023} Cargo.lock\r\n",
    "\r\n",
    "┌────────────────────────────────────────┐\r\n",
    "│ -> != === <=   0O il1 {}[]             │\r\n",
    "│ \x1b[1mBold\x1b[0m \x1b[3mItalic\x1b[0m \x1b[1;3mBold Italic\x1b[0m                │\r\n",
    "└────────────────────────────────────────┘\r\n",
    "\x1b[31mred \x1b[32mgreen \x1b[33myellow \x1b[34mblue \x1b[35mmagenta ",
    "\x1b[36mcyan\x1b[0m\r\n",
    "\x1b[32m\u{F00C}\x1b[0m \x1b[1mdone\x1b[0m in 0.42s",
)
.as_bytes();

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::symbols::is_nerd_icon;

    /// The sample's rows as a terminal shows them: SGR sequences removed.
    fn shown_rows() -> Vec<String> {
        let text = std::str::from_utf8(FONT_PREVIEW_SAMPLE).expect("UTF-8");
        text.split("\r\n")
            .map(|row| {
                let mut shown = String::new();
                let mut chars = row.chars();
                while let Some(c) = chars.next() {
                    if c == '\x1b' {
                        // CSI: ESC [ parameters final byte; the sample only uses SGR.
                        for c in chars.by_ref() {
                            if c.is_ascii_alphabetic() {
                                break;
                            }
                        }
                        continue;
                    }
                    shown.push(c);
                }
                shown
            })
            .collect()
    }

    #[test]
    fn the_sample_fills_its_rows_without_wrapping() {
        let rows = shown_rows();
        assert_eq!(rows.len(), FONT_PREVIEW_ROWS);
        for row in &rows {
            assert!(row.chars().count() < FONT_PREVIEW_COLS, "{row:?} wraps");
            assert!(
                !row.chars().any(char::is_control),
                "{row:?} holds a control"
            );
        }
    }

    #[test]
    fn the_frame_rows_line_up() {
        let widths: Vec<usize> = shown_rows()[4..8]
            .iter()
            .map(|row| row.chars().count())
            .collect();
        assert_eq!(widths, [42; 4]);
    }

    #[test]
    fn the_sample_shows_nerd_icons_and_powerline_separators() {
        let icons: Vec<char> = shown_rows()
            .concat()
            .chars()
            .filter(|&c| is_nerd_icon(c))
            .collect();
        assert!(icons.len() >= 10, "{icons:?}");
        assert!(icons.contains(&'\u{E0B0}') && icons.contains(&'\u{E0A0}'));
    }
}
