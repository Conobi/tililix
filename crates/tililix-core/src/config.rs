//! TOML configuration model for Tililix.
//!
//! Pure parsing, validation, and diffing — no I/O, no GTK.

use std::collections::HashMap;
use std::fmt;

use serde::Deserialize;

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
            Self::Block => 2,       // steady block
            Self::Bar => 5,         // blinking bar (matches terminal_widget.rs \x1b[5 q)
            Self::Underline => 4,   // steady underline
            Self::BlockHollow => 2, // steady block (outline rendered by us)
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

/// Warning emitted during config parsing or validation.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigWarning {
    /// TOML syntax error -- entire file unparseable.
    InvalidToml {
        /// Line number where the error occurred (1-based, 0 if unknown).
        line: usize,
        /// Column number where the error occurred (1-based, 0 if unknown).
        column: usize,
        /// Error message from the TOML parser.
        message: String,
    },
    /// A field value failed validation (wrong type, out of range).
    InvalidValue {
        /// TOML section (e.g. "font", "terminal").
        section: String,
        /// Field key within the section.
        key: String,
        /// Description of what's wrong.
        message: String,
    },
    /// A color string failed hex parsing.
    InvalidColor {
        /// Dotted key path (e.g. "colors.foreground").
        key: String,
        /// The invalid value that was provided.
        value: String,
    },
    /// A keybinding combo string failed parsing.
    InvalidKeybinding {
        /// The combo string that failed.
        combo: String,
        /// Description of the parsing error.
        message: String,
    },
}

// ---------------------------------------------------------------------------
// Raw serde shadow structs (private)
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawFontConfig {
    family: Option<String>,
    size: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawColorConfig {
    foreground: Option<String>,
    background: Option<String>,
    background_opacity: Option<f64>,
    cursor: Option<String>,
    palette: Option<RawPalette>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawPalette {
    black: Option<String>,
    red: Option<String>,
    green: Option<String>,
    yellow: Option<String>,
    blue: Option<String>,
    magenta: Option<String>,
    cyan: Option<String>,
    white: Option<String>,
    bright_black: Option<String>,
    bright_red: Option<String>,
    bright_green: Option<String>,
    bright_yellow: Option<String>,
    bright_blue: Option<String>,
    bright_magenta: Option<String>,
    bright_cyan: Option<String>,
    bright_white: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawTerminalConfig {
    scrollback_lines: Option<usize>,
    cursor_style: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawShellConfig {
    command: Option<String>,
    working_directory: Option<String>,
}

// ---------------------------------------------------------------------------
// Config::from_toml
// ---------------------------------------------------------------------------

/// Deserialize a TOML section into a typed struct, falling back to default on errors.
///
/// If the section is absent from the table, returns `T::default()`.
/// If the section exists but fails deserialization (e.g. wrong types),
/// emits a warning and returns `T::default()`.
fn extract_section<T: serde::de::DeserializeOwned + Default>(
    table: &toml::Table,
    section: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> T {
    match table.get(section) {
        None => T::default(),
        Some(value) => value
            .clone()
            .try_into()
            .unwrap_or_else(|e: toml::de::Error| {
                warnings.push(ConfigWarning::InvalidValue {
                    section: section.to_string(),
                    key: String::new(),
                    message: e.message().to_string(),
                });
                T::default()
            }),
    }
}

impl Config {
    /// Parse config from a TOML string.
    ///
    /// TOML syntax errors produce a single warning and return all defaults.
    /// Valid TOML with type errors in a section falls back per-section: the
    /// broken section uses defaults while other sections are preserved.
    pub fn from_toml(toml_str: &str) -> (Self, Vec<ConfigWarning>) {
        let mut warnings = Vec::new();

        // First pass: parse into a generic TOML table.
        // This catches syntax errors but accepts any value types.
        let table: toml::Table = match toml::from_str(toml_str) {
            Ok(t) => t,
            Err(e) => {
                let (line, column) = e
                    .span()
                    .map(|s| {
                        let before = &toml_str[..s.start];
                        let line = before.chars().filter(|&c| c == '\n').count() + 1;
                        let col = before.rfind('\n').map_or(s.start, |nl| s.start - nl - 1) + 1;
                        (line, col)
                    })
                    .unwrap_or((0, 0));
                warnings.push(ConfigWarning::InvalidToml {
                    line,
                    column,
                    message: e.message().to_string(),
                });
                return (Self::default(), warnings);
            }
        };

        // Second pass: deserialize each section independently.
        // A type error in one section only affects that section.
        let raw_font: RawFontConfig = extract_section(&table, "font", &mut warnings);
        let raw_colors: RawColorConfig = extract_section(&table, "colors", &mut warnings);
        let raw_terminal: RawTerminalConfig = extract_section(&table, "terminal", &mut warnings);
        let raw_shell: RawShellConfig = extract_section(&table, "shell", &mut warnings);
        let raw_keybindings: HashMap<String, String> =
            extract_section(&table, "keybindings", &mut warnings);

        let defaults = Self::default();

        // Font
        let family = raw_font.family.unwrap_or(defaults.font.family);
        let size = raw_font
            .size
            .map(|s| s.clamp(4.0, 72.0))
            .filter(|s| s.is_finite())
            .unwrap_or(defaults.font.size);

        // Colors
        let foreground = validate_color(
            "colors.foreground",
            &raw_colors.foreground,
            defaults.colors.foreground,
            &mut warnings,
        );
        let background = validate_color(
            "colors.background",
            &raw_colors.background,
            defaults.colors.background,
            &mut warnings,
        );
        let cursor = validate_color(
            "colors.cursor",
            &raw_colors.cursor,
            defaults.colors.cursor,
            &mut warnings,
        );
        let background_opacity = raw_colors
            .background_opacity
            .map(|o| o.clamp(0.0, 1.0))
            .filter(|o| o.is_finite())
            .unwrap_or(defaults.colors.background_opacity);

        // Palette -- each color independently validated
        let palette = if let Some(ref raw_pal) = raw_colors.palette {
            let dp = &defaults.colors.palette;
            [
                validate_color("colors.palette.black", &raw_pal.black, dp[0], &mut warnings),
                validate_color("colors.palette.red", &raw_pal.red, dp[1], &mut warnings),
                validate_color("colors.palette.green", &raw_pal.green, dp[2], &mut warnings),
                validate_color(
                    "colors.palette.yellow",
                    &raw_pal.yellow,
                    dp[3],
                    &mut warnings,
                ),
                validate_color("colors.palette.blue", &raw_pal.blue, dp[4], &mut warnings),
                validate_color(
                    "colors.palette.magenta",
                    &raw_pal.magenta,
                    dp[5],
                    &mut warnings,
                ),
                validate_color("colors.palette.cyan", &raw_pal.cyan, dp[6], &mut warnings),
                validate_color("colors.palette.white", &raw_pal.white, dp[7], &mut warnings),
                validate_color(
                    "colors.palette.bright_black",
                    &raw_pal.bright_black,
                    dp[8],
                    &mut warnings,
                ),
                validate_color(
                    "colors.palette.bright_red",
                    &raw_pal.bright_red,
                    dp[9],
                    &mut warnings,
                ),
                validate_color(
                    "colors.palette.bright_green",
                    &raw_pal.bright_green,
                    dp[10],
                    &mut warnings,
                ),
                validate_color(
                    "colors.palette.bright_yellow",
                    &raw_pal.bright_yellow,
                    dp[11],
                    &mut warnings,
                ),
                validate_color(
                    "colors.palette.bright_blue",
                    &raw_pal.bright_blue,
                    dp[12],
                    &mut warnings,
                ),
                validate_color(
                    "colors.palette.bright_magenta",
                    &raw_pal.bright_magenta,
                    dp[13],
                    &mut warnings,
                ),
                validate_color(
                    "colors.palette.bright_cyan",
                    &raw_pal.bright_cyan,
                    dp[14],
                    &mut warnings,
                ),
                validate_color(
                    "colors.palette.bright_white",
                    &raw_pal.bright_white,
                    dp[15],
                    &mut warnings,
                ),
            ]
        } else {
            defaults.colors.palette
        };

        // Terminal
        let scrollback_lines = raw_terminal
            .scrollback_lines
            .map(|s| s.min(500_000))
            .unwrap_or(defaults.terminal.scrollback_lines);
        let cursor_style = if let Some(ref cs) = raw_terminal.cursor_style {
            CursorStyle::from_config_str(cs).unwrap_or_else(|| {
                warnings.push(ConfigWarning::InvalidValue {
                    section: "terminal".to_string(),
                    key: "cursor_style".to_string(),
                    message: format!("unknown cursor style \"{cs}\", expected block/bar/underline"),
                });
                defaults.terminal.cursor_style
            })
        } else {
            defaults.terminal.cursor_style
        };

        // Shell
        let command = raw_shell.command.unwrap_or(defaults.shell.command);
        let working_directory = raw_shell
            .working_directory
            .unwrap_or(defaults.shell.working_directory);

        // Keybindings -- validate each combo through KeyCombo::from_config_str
        let keybindings = Self::validate_keybindings(raw_keybindings, &mut warnings);

        (
            Config {
                font: FontConfig { family, size },
                colors: ColorConfig {
                    foreground,
                    background,
                    background_opacity,
                    cursor,
                    palette,
                },
                terminal: TerminalConfig {
                    scrollback_lines,
                    cursor_style,
                },
                shell: ShellConfig {
                    command,
                    working_directory,
                },
                keybindings,
            },
            warnings,
        )
    }

    /// Validate keybinding combo strings, skipping invalid ones with warnings.
    ///
    /// Empty-string values (unbinds) are kept as-is. Each key combo must parse
    /// via [`crate::keybinds::KeyCombo::from_config_str`]; invalid combos are
    /// dropped and a [`ConfigWarning::InvalidKeybinding`] is emitted.
    fn validate_keybindings(
        raw: HashMap<String, String>,
        warnings: &mut Vec<ConfigWarning>,
    ) -> HashMap<String, String> {
        use crate::keybinds::KeyCombo;

        let mut validated = HashMap::new();
        for (combo_str, action) in raw {
            if KeyCombo::from_config_str(&combo_str).is_some() {
                validated.insert(combo_str, action);
            } else {
                warnings.push(ConfigWarning::InvalidKeybinding {
                    combo: combo_str,
                    message: "invalid key combination".to_string(),
                });
            }
        }
        validated
    }
}

bitflags::bitflags! {
    /// Flags indicating which config subsystems changed between two configs.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ConfigChange: u32 {
        /// Font family or size changed.
        const FONT        = 0b0000_0001;
        /// Any color setting changed.
        const COLORS      = 0b0000_0010;
        /// Keybinding overrides changed.
        const KEYBINDINGS = 0b0000_0100;
        /// Scrollback lines changed.
        const SCROLLBACK  = 0b0000_1000;
        /// Cursor style changed.
        const CURSOR      = 0b0001_0000;
        /// Shell command or working directory changed.
        const SHELL       = 0b0010_0000;
    }
}

impl Config {
    /// Compare two configs and return which subsystems changed.
    pub fn diff(&self, other: &Config) -> ConfigChange {
        let mut changes = ConfigChange::empty();
        if self.font != other.font {
            changes |= ConfigChange::FONT;
        }
        if self.colors != other.colors {
            changes |= ConfigChange::COLORS;
        }
        if self.keybindings != other.keybindings {
            changes |= ConfigChange::KEYBINDINGS;
        }
        if self.terminal.scrollback_lines != other.terminal.scrollback_lines {
            changes |= ConfigChange::SCROLLBACK;
        }
        if self.terminal.cursor_style != other.terminal.cursor_style {
            changes |= ConfigChange::CURSOR;
        }
        if self.shell != other.shell {
            changes |= ConfigChange::SHELL;
        }
        changes
    }
}

/// Validate a hex color field from config, falling back to default with a warning.
fn validate_color(
    key: &str,
    raw: &Option<String>,
    default: HexColor,
    warnings: &mut Vec<ConfigWarning>,
) -> HexColor {
    match raw {
        Some(s) => HexColor::from_hex(s).unwrap_or_else(|| {
            warnings.push(ConfigWarning::InvalidColor {
                key: key.to_string(),
                value: s.clone(),
            });
            default
        }),
        None => default,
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

    // -----------------------------------------------------------------------
    // Config::from_toml tests
    // -----------------------------------------------------------------------

    #[test]
    fn from_toml_empty_string_equals_default() {
        let (cfg, warnings) = Config::from_toml("");
        assert_eq!(cfg, Config::default());
        assert!(warnings.is_empty());
    }

    #[test]
    fn from_toml_invalid_syntax_returns_defaults() {
        let (cfg, warnings) = Config::from_toml("[broken");
        assert_eq!(cfg, Config::default());
        assert_eq!(warnings.len(), 1);
        assert!(matches!(&warnings[0], ConfigWarning::InvalidToml { .. }));
    }

    #[test]
    fn from_toml_font_override() {
        let (cfg, _) = Config::from_toml(
            r#"
            [font]
            family = "Fira Code"
            size = 14.0
        "#,
        );
        assert_eq!(cfg.font.family, "Fira Code");
        assert_eq!(cfg.font.size, 14.0);
        assert_eq!(cfg.colors, Config::default().colors);
    }

    #[test]
    fn from_toml_font_size_clamped_low() {
        let (cfg, _) = Config::from_toml("[font]\nsize = 1.0");
        assert_eq!(cfg.font.size, 4.0);
    }

    #[test]
    fn from_toml_font_size_clamped_high() {
        let (cfg, _) = Config::from_toml("[font]\nsize = 200.0");
        assert_eq!(cfg.font.size, 72.0);
    }

    #[test]
    fn from_toml_invalid_color_warns_and_defaults() {
        let (cfg, warnings) = Config::from_toml(
            r##"
            [colors]
            foreground = "#xyz"
        "##,
        );
        assert_eq!(cfg.colors.foreground, Config::default().colors.foreground);
        assert!(warnings.iter().any(|w| matches!(
            w,
            ConfigWarning::InvalidColor { key, .. } if key == "colors.foreground"
        )));
    }

    #[test]
    fn from_toml_partial_palette_override() {
        let (cfg, _) = Config::from_toml(
            r##"
            [colors.palette]
            red = "#ff0000"
        "##,
        );
        assert_eq!(cfg.colors.palette[1], HexColor { r: 255, g: 0, b: 0 });
        assert_eq!(cfg.colors.palette[0], Config::default().colors.palette[0]);
    }

    #[test]
    fn from_toml_opacity_clamped() {
        let (cfg, _) = Config::from_toml("[colors]\nbackground_opacity = 1.5");
        assert_eq!(cfg.colors.background_opacity, 1.0);
    }

    #[test]
    fn from_toml_scrollback_clamped() {
        let (cfg, _) = Config::from_toml("[terminal]\nscrollback_lines = 999999999");
        assert_eq!(cfg.terminal.scrollback_lines, 500_000);
    }

    #[test]
    fn from_toml_invalid_cursor_style_warns() {
        let (cfg, warnings) = Config::from_toml(
            r#"
            [terminal]
            cursor_style = "blinky"
        "#,
        );
        assert_eq!(cfg.terminal.cursor_style, CursorStyle::Bar);
        assert!(warnings.iter().any(|w| matches!(
            w,
            ConfigWarning::InvalidValue { key, .. } if key == "cursor_style"
        )));
    }

    #[test]
    fn from_toml_unknown_keys_ignored() {
        let (cfg, warnings) = Config::from_toml(
            r#"
            [font]
            family = "Fira Code"
            nonexistent_key = true
            [completely_unknown_section]
            foo = "bar"
        "#,
        );
        assert_eq!(cfg.font.family, "Fira Code");
        assert!(warnings.is_empty());
    }

    #[test]
    fn from_toml_wrong_type_uses_default() {
        let (cfg, _) = Config::from_toml(
            r#"
            [font]
            size = "not a number"
        "#,
        );
        assert_eq!(cfg.font.size, Config::default().font.size);
    }

    #[test]
    fn from_toml_keybindings() {
        let (cfg, warnings) = Config::from_toml(
            r#"
            [keybindings]
            "ctrl+shift+x" = "terminal.close"
            "ctrl+shift+c" = ""
        "#,
        );
        assert_eq!(
            cfg.keybindings.get("ctrl+shift+x").map(String::as_str),
            Some("terminal.close")
        );
        assert_eq!(
            cfg.keybindings.get("ctrl+shift+c").map(String::as_str),
            Some("")
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn from_toml_wrong_type_preserves_other_sections() {
        let (cfg, _) = Config::from_toml(
            r#"
            [font]
            size = "not a number"
            [colors]
            background_opacity = 0.5
        "#,
        );
        // Font section fell back to defaults because of the type error
        assert_eq!(cfg.font.size, Config::default().font.size);
        // But colors section survived!
        assert!((cfg.colors.background_opacity - 0.5).abs() < f64::EPSILON);
    }

    #[test]
    fn from_toml_invalid_keybinding_warns_and_skips() {
        let (cfg, warnings) = Config::from_toml(
            r#"
            [keybindings]
            "ctrl+shift+zzz" = "some.action"
            "ctrl+shift+c" = "terminal.copy"
        "#,
        );
        // Valid binding kept
        assert_eq!(
            cfg.keybindings.get("ctrl+shift+c").map(String::as_str),
            Some("terminal.copy")
        );
        // Invalid binding skipped
        assert!(!cfg.keybindings.contains_key("ctrl+shift+zzz"));
        // Warning emitted
        assert!(warnings.iter().any(|w| matches!(
            w,
            ConfigWarning::InvalidKeybinding { combo, .. } if combo == "ctrl+shift+zzz"
        )));
    }

    #[test]
    fn from_toml_keybinding_unbind_is_valid() {
        let (cfg, warnings) = Config::from_toml(
            r#"
            [keybindings]
            "ctrl+shift+c" = ""
        "#,
        );
        assert_eq!(
            cfg.keybindings.get("ctrl+shift+c").map(String::as_str),
            Some("")
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn from_toml_nan_font_size_uses_default() {
        let (cfg, _) = Config::from_toml("[font]\nsize = nan");
        assert_eq!(cfg.font.size, Config::default().font.size);
    }

    #[test]
    fn from_toml_inf_opacity_clamped() {
        let (cfg, _) = Config::from_toml("[colors]\nbackground_opacity = inf");
        assert_eq!(cfg.colors.background_opacity, 1.0);
    }

    #[test]
    fn from_toml_nan_opacity_uses_default() {
        let (cfg, _) = Config::from_toml("[colors]\nbackground_opacity = nan");
        assert!((cfg.colors.background_opacity - 0.92).abs() < f64::EPSILON);
    }

    #[test]
    fn cursor_style_decscusr_params() {
        assert_eq!(CursorStyle::Block.decscusr_param(), 2);
        assert_eq!(CursorStyle::Bar.decscusr_param(), 5);
        assert_eq!(CursorStyle::Underline.decscusr_param(), 4);
        assert_eq!(CursorStyle::BlockHollow.decscusr_param(), 2);
    }

    // -----------------------------------------------------------------------
    // Config::diff tests
    // -----------------------------------------------------------------------

    #[test]
    fn diff_identical_configs_is_empty() {
        let cfg = Config::default();
        assert_eq!(cfg.diff(&cfg), ConfigChange::empty());
    }

    #[test]
    fn diff_font_change() {
        let a = Config::default();
        let mut b = a.clone();
        b.font.size = 16.0;
        assert!(a.diff(&b).contains(ConfigChange::FONT));
        assert!(!a.diff(&b).contains(ConfigChange::COLORS));
    }

    #[test]
    fn diff_color_change() {
        let a = Config::default();
        let mut b = a.clone();
        b.colors.foreground = HexColor { r: 0, g: 0, b: 0 };
        let d = a.diff(&b);
        assert!(d.contains(ConfigChange::COLORS));
        assert!(!d.contains(ConfigChange::FONT));
    }

    #[test]
    fn diff_keybinding_change() {
        let a = Config::default();
        let mut b = a.clone();
        b.keybindings
            .insert("ctrl+x".to_string(), "foo".to_string());
        assert!(a.diff(&b).contains(ConfigChange::KEYBINDINGS));
    }

    #[test]
    fn diff_scrollback_change() {
        let a = Config::default();
        let mut b = a.clone();
        b.terminal.scrollback_lines = 5000;
        assert!(a.diff(&b).contains(ConfigChange::SCROLLBACK));
    }

    #[test]
    fn diff_cursor_change() {
        let a = Config::default();
        let mut b = a.clone();
        b.terminal.cursor_style = CursorStyle::Block;
        assert!(a.diff(&b).contains(ConfigChange::CURSOR));
    }

    #[test]
    fn diff_shell_change() {
        let a = Config::default();
        let mut b = a.clone();
        b.shell.command = "/bin/zsh".to_string();
        assert!(a.diff(&b).contains(ConfigChange::SHELL));
    }

    #[test]
    fn diff_multiple_changes() {
        let a = Config::default();
        let mut b = a.clone();
        b.font.size = 16.0;
        b.colors.background_opacity = 0.5;
        let d = a.diff(&b);
        assert!(d.contains(ConfigChange::FONT));
        assert!(d.contains(ConfigChange::COLORS));
        assert!(!d.contains(ConfigChange::KEYBINDINGS));
    }

    #[test]
    fn diff_is_symmetric() {
        let a = Config::default();
        let mut b = a.clone();
        b.font.size = 16.0;
        assert_eq!(a.diff(&b), b.diff(&a));
    }
}

#[cfg(test)]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn hex_color_from_hex_never_panics(s in ".*") {
            let _ = HexColor::from_hex(&s);
        }

        #[test]
        fn hex_color_round_trip_prop(r in 0u8..=255, g in 0u8..=255, b in 0u8..=255) {
            let color = HexColor { r, g, b };
            let hex = color.to_hex();
            let parsed = HexColor::from_hex(&hex).unwrap();
            prop_assert_eq!(color, parsed);
        }

        #[test]
        fn from_toml_never_panics(s in ".*") {
            let _ = Config::from_toml(&s);
        }

        #[test]
        fn diff_self_is_empty(r in 0u8..=255, g in 0u8..=255, b in 0u8..=255) {
            let mut cfg = Config::default();
            cfg.colors.foreground = HexColor { r, g, b };
            prop_assert_eq!(cfg.diff(&cfg), ConfigChange::empty());
        }

        #[test]
        fn diff_is_symmetric(size_a in 4.0f64..=72.0, size_b in 4.0f64..=72.0) {
            let mut a = Config::default();
            let mut b = Config::default();
            a.font.size = size_a;
            b.font.size = size_b;
            prop_assert_eq!(a.diff(&b), b.diff(&a));
        }
    }
}
