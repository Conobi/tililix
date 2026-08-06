//! TOML configuration model for Tililix.
//!
//! Pure parsing, validation, and diffing — no I/O, no GTK.

use std::collections::HashMap;
use std::fmt;

/// Parsed RGB color from a hex string like `"#cdd6f4"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HexColor {
    /// Red channel (0-255).
    pub r: u8,
    /// Green channel (0-255).
    pub g: u8,
    /// Blue channel (0-255).
    pub b: u8,
}

impl HexColor {
    /// Parse a hex color string like `"#cdd6f4"`.
    ///
    /// Accepts `#rrggbb` (case-insensitive hex digits). Returns `None` on
    /// any other format.
    pub fn from_hex(s: &str) -> Option<Self> {
        let s = s.strip_prefix('#')?;
        if s.len() != 6 || !s.is_ascii() {
            return None;
        }
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        Some(Self { r, g, b })
    }

    /// Format as `"#rrggbb"` (lowercase).
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Convert to `(f64, f64, f64)` in `[0.0, 1.0]` range for Cairo/Pango.
    pub fn to_f64(self) -> (f64, f64, f64) {
        (
            self.r as f64 / 255.0,
            self.g as f64 / 255.0,
            self.b as f64 / 255.0,
        )
    }
}

impl fmt::Display for HexColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// Cursor style for terminal rendering.
///
/// `Block`, `Bar`, and `Underline` are user-configurable (via config TOML).
/// `BlockHollow` is renderer-internal — used automatically for the unfocused
/// cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorStyle {
    /// Filled block cursor.
    Block,
    /// Vertical bar to the left of the cell.
    Bar,
    /// Horizontal underline at the bottom of the cell.
    Underline,
    /// Hollow block cursor (outline only, unfocused).
    BlockHollow,
}

impl CursorStyle {
    /// Parse from a config string. Only user-configurable variants accepted.
    pub fn from_config_str(s: &str) -> Option<Self> {
        match s {
            "block" => Some(Self::Block),
            "bar" => Some(Self::Bar),
            "underline" => Some(Self::Underline),
            _ => None,
        }
    }

    /// Returns the DECSCUSR parameter for this style.
    ///
    /// Fed to the terminal as `\x1b[N q` to set the cursor shape.
    /// `BlockHollow` maps to steady block (2).
    pub fn decscusr_param(&self) -> u8 {
        match self {
            Self::Block => 2,
            Self::Bar => 6,
            Self::Underline => 4,
            Self::BlockHollow => 2,
        }
    }
}

/// Font configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct FontConfig {
    /// Pango font family name.
    pub family: String,
    /// Point size, clamped to `[4.0, 72.0]`.
    pub size: f64,
}

impl Default for FontConfig {
    /// Returns the default font configuration.
    ///
    /// Family: `"CaskaydiaCove Nerd Font"`, size: `12.0`.
    fn default() -> Self {
        Self {
            family: "CaskaydiaCove Nerd Font".to_string(),
            size: 12.0,
        }
    }
}

/// Color configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorConfig {
    /// Default foreground color.
    pub foreground: HexColor,
    /// Default background color.
    pub background: HexColor,
    /// Background opacity in `[0.0, 1.0]`.
    pub background_opacity: f64,
    /// Cursor color.
    pub cursor: HexColor,
    /// 16 ANSI palette colors (indices 0-15).
    pub palette: [HexColor; 16],
}

impl Default for ColorConfig {
    /// Returns the default color configuration (Catppuccin Mocha palette).
    fn default() -> Self {
        Self {
            foreground: HexColor {
                r: 0xcd,
                g: 0xd6,
                b: 0xf4,
            },
            background: HexColor {
                r: 0x1e,
                g: 0x1e,
                b: 0x2e,
            },
            background_opacity: 0.92,
            cursor: HexColor {
                r: 0xf5,
                g: 0xe0,
                b: 0xdc,
            },
            palette: [
                // 0: black
                HexColor {
                    r: 0x45,
                    g: 0x47,
                    b: 0x5a,
                },
                // 1: red
                HexColor {
                    r: 0xf3,
                    g: 0x8b,
                    b: 0xa8,
                },
                // 2: green
                HexColor {
                    r: 0xa6,
                    g: 0xe3,
                    b: 0xa1,
                },
                // 3: yellow
                HexColor {
                    r: 0xf9,
                    g: 0xe2,
                    b: 0xaf,
                },
                // 4: blue
                HexColor {
                    r: 0x89,
                    g: 0xb4,
                    b: 0xfa,
                },
                // 5: magenta
                HexColor {
                    r: 0xf5,
                    g: 0xc2,
                    b: 0xe7,
                },
                // 6: cyan
                HexColor {
                    r: 0x94,
                    g: 0xe2,
                    b: 0xd5,
                },
                // 7: white
                HexColor {
                    r: 0xba,
                    g: 0xc2,
                    b: 0xde,
                },
                // 8: bright black
                HexColor {
                    r: 0x58,
                    g: 0x5b,
                    b: 0x70,
                },
                // 9: bright red
                HexColor {
                    r: 0xf3,
                    g: 0x8b,
                    b: 0xa8,
                },
                // 10: bright green
                HexColor {
                    r: 0xa6,
                    g: 0xe3,
                    b: 0xa1,
                },
                // 11: bright yellow
                HexColor {
                    r: 0xf9,
                    g: 0xe2,
                    b: 0xaf,
                },
                // 12: bright blue
                HexColor {
                    r: 0x89,
                    g: 0xb4,
                    b: 0xfa,
                },
                // 13: bright magenta
                HexColor {
                    r: 0xf5,
                    g: 0xc2,
                    b: 0xe7,
                },
                // 14: bright cyan
                HexColor {
                    r: 0x94,
                    g: 0xe2,
                    b: 0xd5,
                },
                // 15: bright white
                HexColor {
                    r: 0xa6,
                    g: 0xad,
                    b: 0xc8,
                },
            ],
        }
    }
}

/// Terminal behavior configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct TerminalConfig {
    /// Maximum scrollback lines, clamped to `[0, 500_000]`.
    pub scrollback_lines: usize,
    /// Default cursor style.
    pub cursor_style: CursorStyle,
}

impl Default for TerminalConfig {
    /// Returns the default terminal configuration.
    ///
    /// Scrollback: `10_000` lines, cursor style: `Bar`.
    fn default() -> Self {
        Self {
            scrollback_lines: 10_000,
            cursor_style: CursorStyle::Bar,
        }
    }
}

/// Shell configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct ShellConfig {
    /// Shell command override. Empty string means `$SHELL` fallback.
    pub command: String,
    /// Working directory override. Empty string means `$HOME` fallback.
    pub working_directory: String,
}

impl Default for ShellConfig {
    /// Returns the default shell configuration.
    ///
    /// Both fields default to empty strings, meaning the runtime will
    /// fall back to `$SHELL` and `$HOME` respectively.
    fn default() -> Self {
        Self {
            command: String::new(),
            working_directory: String::new(),
        }
    }
}

/// Complete application configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Font settings.
    pub font: FontConfig,
    /// Color settings.
    pub colors: ColorConfig,
    /// Terminal behavior settings.
    pub terminal: TerminalConfig,
    /// Shell settings.
    pub shell: ShellConfig,
    /// Keybinding overrides (combo string → action name).
    pub keybindings: HashMap<String, String>,
}

impl Default for Config {
    /// Returns the default application configuration.
    ///
    /// All sub-configs use their own defaults. Keybindings map starts empty.
    fn default() -> Self {
        Self {
            font: FontConfig::default(),
            colors: ColorConfig::default(),
            terminal: TerminalConfig::default(),
            shell: ShellConfig::default(),
            keybindings: HashMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_color_valid_lowercase() {
        let c = HexColor::from_hex("#cdd6f4").unwrap();
        assert_eq!(
            c,
            HexColor {
                r: 0xcd,
                g: 0xd6,
                b: 0xf4
            }
        );
    }

    #[test]
    fn hex_color_valid_uppercase() {
        let c = HexColor::from_hex("#CDD6F4").unwrap();
        assert_eq!(
            c,
            HexColor {
                r: 0xcd,
                g: 0xd6,
                b: 0xf4
            }
        );
    }

    #[test]
    fn hex_color_round_trip() {
        let original = HexColor {
            r: 0xab,
            g: 0xcd,
            b: 0xef,
        };
        assert_eq!(HexColor::from_hex(&original.to_hex()), Some(original));
    }

    #[test]
    fn hex_color_no_hash() {
        assert_eq!(HexColor::from_hex("cdd6f4"), None);
    }

    #[test]
    fn hex_color_too_short() {
        assert_eq!(HexColor::from_hex("#cdd"), None);
    }

    #[test]
    fn hex_color_too_long() {
        assert_eq!(HexColor::from_hex("#cdd6f4ff"), None);
    }

    #[test]
    fn hex_color_invalid_chars() {
        assert_eq!(HexColor::from_hex("#xyzxyz"), None);
    }

    #[test]
    fn hex_color_empty() {
        assert_eq!(HexColor::from_hex(""), None);
    }

    #[test]
    fn hex_color_just_hash() {
        assert_eq!(HexColor::from_hex("#"), None);
    }

    #[test]
    fn hex_color_to_f64_black() {
        let c = HexColor { r: 0, g: 0, b: 0 };
        assert_eq!(c.to_f64(), (0.0, 0.0, 0.0));
    }

    #[test]
    fn hex_color_to_f64_white() {
        let c = HexColor {
            r: 255,
            g: 255,
            b: 255,
        };
        assert_eq!(c.to_f64(), (1.0, 1.0, 1.0));
    }

    #[test]
    fn hex_color_multibyte_utf8_returns_none() {
        assert_eq!(HexColor::from_hex("#aébcd"), None);
        assert_eq!(HexColor::from_hex("#café!"), None);
    }

    #[test]
    fn cursor_style_from_config_str() {
        assert_eq!(
            CursorStyle::from_config_str("block"),
            Some(CursorStyle::Block)
        );
        assert_eq!(CursorStyle::from_config_str("bar"), Some(CursorStyle::Bar));
        assert_eq!(
            CursorStyle::from_config_str("underline"),
            Some(CursorStyle::Underline)
        );
        assert_eq!(CursorStyle::from_config_str("block_hollow"), None);
        assert_eq!(CursorStyle::from_config_str(""), None);
        assert_eq!(CursorStyle::from_config_str("BLOCK"), None);
    }

    #[test]
    fn config_default_font() {
        let cfg = Config::default();
        assert_eq!(cfg.font.family, "CaskaydiaCove Nerd Font");
        assert_eq!(cfg.font.size, 12.0);
    }

    #[test]
    fn config_default_opacity_matches_renderer() {
        let cfg = Config::default();
        assert!((cfg.colors.background_opacity - 0.92).abs() < f64::EPSILON);
    }

    #[test]
    fn config_default_scrollback() {
        let cfg = Config::default();
        assert_eq!(cfg.terminal.scrollback_lines, 10_000);
    }

    #[test]
    fn config_default_cursor_style_is_bar() {
        let cfg = Config::default();
        assert_eq!(cfg.terminal.cursor_style, CursorStyle::Bar);
    }

    #[test]
    fn config_default_keybindings_empty() {
        let cfg = Config::default();
        assert!(cfg.keybindings.is_empty());
    }
}
