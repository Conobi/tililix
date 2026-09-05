//! TOML configuration model for Tililix.
//!
//! Pure parsing, validation, and diffing — no I/O, no GTK.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;

/// Default maximum scrollback lines, matching the previous hardcoded value.
pub const DEFAULT_MAX_SCROLLBACK: usize = 10_000;

/// Parsed RGB color from a hex string like `"#cdd6f4"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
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
    /// Returns the default color configuration (Aci palette from Gogh).
    fn default() -> Self {
        Self {
            foreground: HexColor {
                r: 0xb4,
                g: 0xe1,
                b: 0xfd,
            },
            background: HexColor {
                r: 0x0d,
                g: 0x19,
                b: 0x26,
            },
            background_opacity: 0.92,
            cursor: HexColor {
                r: 0xb4,
                g: 0xe1,
                b: 0xfd,
            },
            palette: [
                // 0: black
                HexColor {
                    r: 0x36,
                    g: 0x36,
                    b: 0x36,
                },
                // 1: red
                HexColor {
                    r: 0xff,
                    g: 0x08,
                    b: 0x83,
                },
                // 2: green
                HexColor {
                    r: 0x83,
                    g: 0xff,
                    b: 0x08,
                },
                // 3: yellow
                HexColor {
                    r: 0xff,
                    g: 0x83,
                    b: 0x08,
                },
                // 4: blue
                HexColor {
                    r: 0x08,
                    g: 0x83,
                    b: 0xff,
                },
                // 5: magenta
                HexColor {
                    r: 0x83,
                    g: 0x08,
                    b: 0xff,
                },
                // 6: cyan
                HexColor {
                    r: 0x08,
                    g: 0xff,
                    b: 0x83,
                },
                // 7: white
                HexColor {
                    r: 0xb6,
                    g: 0xb6,
                    b: 0xb6,
                },
                // 8: bright black
                HexColor {
                    r: 0x42,
                    g: 0x42,
                    b: 0x42,
                },
                // 9: bright red
                HexColor {
                    r: 0xff,
                    g: 0x1e,
                    b: 0x8e,
                },
                // 10: bright green
                HexColor {
                    r: 0x8e,
                    g: 0xff,
                    b: 0x1e,
                },
                // 11: bright yellow
                HexColor {
                    r: 0xff,
                    g: 0x8e,
                    b: 0x1e,
                },
                // 12: bright blue
                HexColor {
                    r: 0x1e,
                    g: 0x8e,
                    b: 0xff,
                },
                // 13: bright magenta
                HexColor {
                    r: 0x8e,
                    g: 0x1e,
                    b: 0xff,
                },
                // 14: bright cyan
                HexColor {
                    r: 0x1e,
                    g: 0xff,
                    b: 0x8e,
                },
                // 15: bright white
                HexColor {
                    r: 0xc2,
                    g: 0xc2,
                    b: 0xc2,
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
    /// Scrollback: [`DEFAULT_MAX_SCROLLBACK`] lines, cursor style: `Bar`.
    fn default() -> Self {
        Self {
            scrollback_lines: DEFAULT_MAX_SCROLLBACK,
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

/// Default strength of the context tint on a pane background.
///
/// Chosen by eye across dark and light schemes: strong enough to name a pane's
/// context at a glance, weak enough that the colour scheme still reads as
/// itself.
pub const DEFAULT_CONTEXT_TINT: f32 = 0.30;

/// Appearance settings controlling visual chrome.
#[derive(Debug, Clone, PartialEq)]
pub struct AppearanceConfig {
    /// Show 1px context-colored inner border on panes with a context.
    pub context_border: bool,
    /// How strongly a context colour tints the background of the panes showing
    /// it, in `0.0..=1.0`. `0.0` leaves backgrounds alone.
    pub context_tint: f32,
}

impl Default for AppearanceConfig {
    /// Returns the default appearance configuration.
    fn default() -> Self {
        Self {
            context_border: true,
            context_tint: DEFAULT_CONTEXT_TINT,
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
    /// Default profile name for new terminals.
    pub default_profile: String,
    /// Named profiles (color scheme ref, shell, icon, badge).
    pub profiles: HashMap<String, crate::profile::Profile>,
    /// User-defined color schemes (override bundled by name).
    pub color_schemes: HashMap<String, crate::color_scheme::ColorScheme>,
    /// Appearance settings (visual chrome).
    pub appearance: AppearanceConfig,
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
            default_profile: "default".to_string(),
            profiles: HashMap::new(),
            color_schemes: HashMap::new(),
            appearance: AppearanceConfig::default(),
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
// Per-field extraction helpers (private)
// ---------------------------------------------------------------------------

/// Returns a human-readable name for a TOML value's type.
fn toml_type_name(value: &toml::Value) -> &'static str {
    match value {
        toml::Value::String(_) => "string",
        toml::Value::Integer(_) => "integer",
        toml::Value::Float(_) => "float",
        toml::Value::Boolean(_) => "boolean",
        toml::Value::Datetime(_) => "datetime",
        toml::Value::Array(_) => "array",
        toml::Value::Table(_) => "table",
    }
}

/// Extract a section as a sub-table, or return `None` if missing or not a table.
fn get_section<'a>(
    table: &'a toml::Table,
    section: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> Option<&'a toml::Table> {
    let value = table.get(section)?;
    match value.as_table() {
        Some(t) => Some(t),
        None => {
            warnings.push(ConfigWarning::InvalidValue {
                section: section.to_string(),
                key: String::new(),
                message: format!("expected a table, got {}", toml_type_name(value)),
            });
            None
        }
    }
}

/// Extract a string field, warning if the key exists but is not a string.
fn extract_string(
    section_table: &toml::Table,
    section: &str,
    key: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> Option<String> {
    let value = section_table.get(key)?;
    match value.as_str() {
        Some(s) => Some(s.to_string()),
        None => {
            warnings.push(ConfigWarning::InvalidValue {
                section: section.to_string(),
                key: key.to_string(),
                message: format!("expected a string, got {}", toml_type_name(value)),
            });
            None
        }
    }
}

/// Extract an `f64` field, warning if the key exists but is not numeric.
///
/// TOML integers are also accepted as floats.
fn extract_f64(
    section_table: &toml::Table,
    section: &str,
    key: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> Option<f64> {
    let value = section_table.get(key)?;
    if let Some(f) = value.as_float() {
        return Some(f);
    }
    // TOML integers should also be accepted as floats.
    if let Some(i) = value.as_integer() {
        return Some(i as f64);
    }
    warnings.push(ConfigWarning::InvalidValue {
        section: section.to_string(),
        key: key.to_string(),
        message: format!("expected a number, got {}", toml_type_name(value)),
    });
    None
}

/// Extract a `usize` field, warning if the key exists but is not a non-negative integer.
fn extract_usize(
    section_table: &toml::Table,
    section: &str,
    key: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> Option<usize> {
    let value = section_table.get(key)?;
    match value.as_integer() {
        Some(i) if i >= 0 => Some(i as usize),
        Some(i) => {
            warnings.push(ConfigWarning::InvalidValue {
                section: section.to_string(),
                key: key.to_string(),
                message: format!("value must be non-negative, got {i}"),
            });
            None
        }
        None => {
            warnings.push(ConfigWarning::InvalidValue {
                section: section.to_string(),
                key: key.to_string(),
                message: format!(
                    "expected a non-negative integer, got {}",
                    toml_type_name(value)
                ),
            });
            None
        }
    }
}

/// Extract a `bool` field, warning if the key exists but is not a boolean.
fn extract_bool(
    section_table: &toml::Table,
    section: &str,
    key: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> Option<bool> {
    let value = section_table.get(key)?;
    match value.as_bool() {
        Some(b) => Some(b),
        None => {
            warnings.push(ConfigWarning::InvalidValue {
                section: section.to_string(),
                key: key.to_string(),
                message: format!("expected a boolean, got {}", toml_type_name(value)),
            });
            None
        }
    }
}

/// Extract a palette color: string field from the palette sub-table, then validate as hex.
fn extract_palette_color(
    palette_table: &toml::Table,
    key: &str,
    default: HexColor,
    warnings: &mut Vec<ConfigWarning>,
) -> HexColor {
    let raw = extract_string(palette_table, "colors.palette", key, warnings);
    validate_color(&format!("colors.palette.{key}"), &raw, default, warnings)
}

/// Extract a palette color with a configurable section prefix for warnings.
///
/// Used for color scheme palette parsing where the section name varies
/// per scheme (e.g. `"color_schemes.custom.palette"`).
fn extract_scheme_palette_color(
    palette_table: &toml::Table,
    section: &str,
    key: &str,
    default: HexColor,
    warnings: &mut Vec<ConfigWarning>,
) -> HexColor {
    let raw = extract_string(palette_table, section, key, warnings);
    validate_color(&format!("{section}.{key}"), &raw, default, warnings)
}

impl Config {
    /// Parse config from a TOML string.
    ///
    /// TOML syntax errors produce a single warning and return all defaults.
    /// Valid TOML with type errors in individual fields falls back per-field:
    /// only the broken field uses its default while sibling fields are preserved.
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

        let defaults = Self::default();

        // Font — per-field extraction
        let font = if let Some(ft) = get_section(&table, "font", &mut warnings) {
            FontConfig {
                family: extract_string(ft, "font", "family", &mut warnings)
                    .unwrap_or(defaults.font.family),
                size: extract_f64(ft, "font", "size", &mut warnings)
                    .map(|s| s.clamp(4.0, 72.0))
                    .and_then(|s| {
                        if s.is_finite() {
                            Some(s)
                        } else {
                            warnings.push(ConfigWarning::InvalidValue {
                                section: "font".to_string(),
                                key: "size".to_string(),
                                message: "value must be finite (not NaN or infinity)".to_string(),
                            });
                            None
                        }
                    })
                    .unwrap_or(defaults.font.size),
            }
        } else {
            defaults.font
        };

        // Colors — per-field extraction
        let colors = if let Some(ct) = get_section(&table, "colors", &mut warnings) {
            let fg_str = extract_string(ct, "colors", "foreground", &mut warnings);
            let bg_str = extract_string(ct, "colors", "background", &mut warnings);
            let cursor_str = extract_string(ct, "colors", "cursor", &mut warnings);

            let foreground = validate_color(
                "colors.foreground",
                &fg_str,
                defaults.colors.foreground,
                &mut warnings,
            );
            let background = validate_color(
                "colors.background",
                &bg_str,
                defaults.colors.background,
                &mut warnings,
            );
            let cursor = validate_color(
                "colors.cursor",
                &cursor_str,
                defaults.colors.cursor,
                &mut warnings,
            );

            let background_opacity = extract_f64(ct, "colors", "background_opacity", &mut warnings)
                .map(|o| o.clamp(0.0, 1.0))
                .and_then(|o| {
                    if o.is_finite() {
                        Some(o)
                    } else {
                        warnings.push(ConfigWarning::InvalidValue {
                            section: "colors".to_string(),
                            key: "background_opacity".to_string(),
                            message: "value must be finite (not NaN or infinity)".to_string(),
                        });
                        None
                    }
                })
                .unwrap_or(defaults.colors.background_opacity);

            // Palette — each color independently validated
            let palette = if let Some(pt) = ct.get("palette").and_then(|v| v.as_table()) {
                let dp = &defaults.colors.palette;
                [
                    extract_palette_color(pt, "black", dp[0], &mut warnings),
                    extract_palette_color(pt, "red", dp[1], &mut warnings),
                    extract_palette_color(pt, "green", dp[2], &mut warnings),
                    extract_palette_color(pt, "yellow", dp[3], &mut warnings),
                    extract_palette_color(pt, "blue", dp[4], &mut warnings),
                    extract_palette_color(pt, "magenta", dp[5], &mut warnings),
                    extract_palette_color(pt, "cyan", dp[6], &mut warnings),
                    extract_palette_color(pt, "white", dp[7], &mut warnings),
                    extract_palette_color(pt, "bright_black", dp[8], &mut warnings),
                    extract_palette_color(pt, "bright_red", dp[9], &mut warnings),
                    extract_palette_color(pt, "bright_green", dp[10], &mut warnings),
                    extract_palette_color(pt, "bright_yellow", dp[11], &mut warnings),
                    extract_palette_color(pt, "bright_blue", dp[12], &mut warnings),
                    extract_palette_color(pt, "bright_magenta", dp[13], &mut warnings),
                    extract_palette_color(pt, "bright_cyan", dp[14], &mut warnings),
                    extract_palette_color(pt, "bright_white", dp[15], &mut warnings),
                ]
            } else {
                defaults.colors.palette
            };

            ColorConfig {
                foreground,
                background,
                background_opacity,
                cursor,
                palette,
            }
        } else {
            defaults.colors
        };

        // Terminal — per-field extraction
        let terminal = if let Some(tt) = get_section(&table, "terminal", &mut warnings) {
            let scrollback_lines = extract_usize(tt, "terminal", "scrollback_lines", &mut warnings)
                .map(|s| s.min(500_000))
                .unwrap_or(defaults.terminal.scrollback_lines);

            let cursor_style =
                if let Some(cs) = extract_string(tt, "terminal", "cursor_style", &mut warnings) {
                    CursorStyle::from_config_str(&cs).unwrap_or_else(|| {
                        warnings.push(ConfigWarning::InvalidValue {
                            section: "terminal".to_string(),
                            key: "cursor_style".to_string(),
                            message: format!(
                                "unknown cursor style \"{cs}\", expected block/bar/underline"
                            ),
                        });
                        defaults.terminal.cursor_style
                    })
                } else {
                    defaults.terminal.cursor_style
                };

            TerminalConfig {
                scrollback_lines,
                cursor_style,
            }
        } else {
            defaults.terminal
        };

        // Shell — per-field extraction
        let shell = if let Some(st) = get_section(&table, "shell", &mut warnings) {
            ShellConfig {
                command: extract_string(st, "shell", "command", &mut warnings)
                    .unwrap_or(defaults.shell.command),
                working_directory: extract_string(st, "shell", "working_directory", &mut warnings)
                    .unwrap_or(defaults.shell.working_directory),
            }
        } else {
            defaults.shell
        };

        // Keybindings — iterate table entries, skip non-string values with warning
        let keybindings = if let Some(kb) = get_section(&table, "keybindings", &mut warnings) {
            let mut raw = HashMap::new();
            for (combo_str, value) in kb {
                match value.as_str() {
                    Some(action) => {
                        raw.insert(combo_str.clone(), action.to_string());
                    }
                    None => {
                        warnings.push(ConfigWarning::InvalidValue {
                            section: "keybindings".to_string(),
                            key: combo_str.clone(),
                            message: format!(
                                "expected a string action, got {}",
                                toml_type_name(value)
                            ),
                        });
                    }
                }
            }
            Self::validate_keybindings(raw, &mut warnings)
        } else {
            HashMap::new()
        };

        // Default profile — top-level string
        let default_profile = table
            .get("default_profile")
            .and_then(|v| v.as_str())
            .unwrap_or("default")
            .to_string();

        // Profiles — iterate sub-tables
        let profiles = if let Some(pt) = get_section(&table, "profiles", &mut warnings) {
            let mut map = HashMap::new();
            for (name, value) in pt {
                if let Some(profile_table) = value.as_table() {
                    let section = format!("profiles.{name}");

                    let color_scheme =
                        extract_string(profile_table, &section, "color_scheme", &mut warnings)
                            .unwrap_or_else(|| "aci".to_string());

                    let shell = extract_string(profile_table, &section, "shell", &mut warnings);
                    let working_directory =
                        extract_string(profile_table, &section, "working_directory", &mut warnings);
                    let icon = extract_string(profile_table, &section, "icon", &mut warnings);

                    let badge_color =
                        extract_string(profile_table, &section, "badge_color", &mut warnings)
                            .and_then(|s| {
                                HexColor::from_hex(&s).or_else(|| {
                                    warnings.push(ConfigWarning::InvalidColor {
                                        key: format!("{section}.badge_color"),
                                        value: s,
                                    });
                                    None
                                })
                            });

                    // Clamped rather than refused, as the global key is: the
                    // meaning of an out-of-range strength is unambiguous.
                    let context_tint =
                        extract_f64(profile_table, &section, "context_tint", &mut warnings)
                            .map(|v| v.clamp(0.0, 1.0) as f32);

                    let auto_switch = profile_table.get("auto_switch").and_then(|v| {
                        let auto_section = format!("{section}.auto_switch");
                        match v.as_table() {
                            Some(at) => {
                                let hostname =
                                    extract_string(at, &auto_section, "hostname", &mut warnings);
                                let username =
                                    extract_string(at, &auto_section, "username", &mut warnings);
                                let cwd = extract_string(at, &auto_section, "cwd", &mut warnings);
                                Some(crate::profile::AutoSwitchRules {
                                    hostname,
                                    username,
                                    cwd,
                                })
                            }
                            None => {
                                warnings.push(ConfigWarning::InvalidValue {
                                    section: auto_section,
                                    key: String::new(),
                                    message: format!("expected a table, got {}", toml_type_name(v)),
                                });
                                None
                            }
                        }
                    });

                    map.insert(
                        name.clone(),
                        crate::profile::Profile {
                            color_scheme,
                            shell,
                            working_directory,
                            icon,
                            badge_color,
                            auto_switch,
                            context_tint,
                        },
                    );
                } else {
                    warnings.push(ConfigWarning::InvalidValue {
                        section: "profiles".to_string(),
                        key: name.clone(),
                        message: format!("expected a table, got {}", toml_type_name(value)),
                    });
                }
            }
            map
        } else {
            HashMap::new()
        };

        // Color schemes — iterate sub-tables
        let color_schemes = if let Some(cs_table) =
            get_section(&table, "color_schemes", &mut warnings)
        {
            let mut map = HashMap::new();
            let color_defaults = ColorConfig::default();
            for (name, value) in cs_table {
                if let Some(scheme_table) = value.as_table() {
                    let section = format!("color_schemes.{name}");

                    let fg_str =
                        extract_string(scheme_table, &section, "foreground", &mut warnings);
                    let bg_str =
                        extract_string(scheme_table, &section, "background", &mut warnings);
                    let cursor_str =
                        extract_string(scheme_table, &section, "cursor", &mut warnings);

                    let foreground = validate_color(
                        &format!("{section}.foreground"),
                        &fg_str,
                        color_defaults.foreground,
                        &mut warnings,
                    );
                    let background = validate_color(
                        &format!("{section}.background"),
                        &bg_str,
                        color_defaults.background,
                        &mut warnings,
                    );
                    let cursor = validate_color(
                        &format!("{section}.cursor"),
                        &cursor_str,
                        color_defaults.cursor,
                        &mut warnings,
                    );

                    let palette = if let Some(pt) =
                        scheme_table.get("palette").and_then(|v| v.as_table())
                    {
                        let dp = &color_defaults.palette;
                        let ps = format!("{section}.palette");
                        [
                            extract_scheme_palette_color(pt, &ps, "black", dp[0], &mut warnings),
                            extract_scheme_palette_color(pt, &ps, "red", dp[1], &mut warnings),
                            extract_scheme_palette_color(pt, &ps, "green", dp[2], &mut warnings),
                            extract_scheme_palette_color(pt, &ps, "yellow", dp[3], &mut warnings),
                            extract_scheme_palette_color(pt, &ps, "blue", dp[4], &mut warnings),
                            extract_scheme_palette_color(pt, &ps, "magenta", dp[5], &mut warnings),
                            extract_scheme_palette_color(pt, &ps, "cyan", dp[6], &mut warnings),
                            extract_scheme_palette_color(pt, &ps, "white", dp[7], &mut warnings),
                            extract_scheme_palette_color(
                                pt,
                                &ps,
                                "bright_black",
                                dp[8],
                                &mut warnings,
                            ),
                            extract_scheme_palette_color(
                                pt,
                                &ps,
                                "bright_red",
                                dp[9],
                                &mut warnings,
                            ),
                            extract_scheme_palette_color(
                                pt,
                                &ps,
                                "bright_green",
                                dp[10],
                                &mut warnings,
                            ),
                            extract_scheme_palette_color(
                                pt,
                                &ps,
                                "bright_yellow",
                                dp[11],
                                &mut warnings,
                            ),
                            extract_scheme_palette_color(
                                pt,
                                &ps,
                                "bright_blue",
                                dp[12],
                                &mut warnings,
                            ),
                            extract_scheme_palette_color(
                                pt,
                                &ps,
                                "bright_magenta",
                                dp[13],
                                &mut warnings,
                            ),
                            extract_scheme_palette_color(
                                pt,
                                &ps,
                                "bright_cyan",
                                dp[14],
                                &mut warnings,
                            ),
                            extract_scheme_palette_color(
                                pt,
                                &ps,
                                "bright_white",
                                dp[15],
                                &mut warnings,
                            ),
                        ]
                    } else {
                        color_defaults.palette
                    };

                    map.insert(
                        name.clone(),
                        crate::color_scheme::ColorScheme {
                            name: name.clone(),
                            foreground,
                            background,
                            cursor,
                            palette,
                        },
                    );
                } else {
                    warnings.push(ConfigWarning::InvalidValue {
                        section: "color_schemes".to_string(),
                        key: name.clone(),
                        message: format!("expected a table, got {}", toml_type_name(value)),
                    });
                }
            }
            map
        } else {
            HashMap::new()
        };

        // Appearance — per-field extraction
        let appearance = if let Some(at) = get_section(&table, "appearance", &mut warnings) {
            AppearanceConfig {
                context_border: extract_bool(at, "appearance", "context_border", &mut warnings)
                    .unwrap_or(defaults.appearance.context_border),
                // Out-of-range values clamp rather than being refused: the
                // meaning of "more than full strength" is unambiguous, and a
                // rejected file is worse than a saturated tint.
                context_tint: extract_f64(at, "appearance", "context_tint", &mut warnings)
                    .map(|v| v.clamp(0.0, 1.0) as f32)
                    .unwrap_or(defaults.appearance.context_tint),
            }
        } else {
            defaults.appearance
        };

        (
            Config {
                font,
                colors,
                terminal,
                shell,
                keybindings,
                default_profile,
                profiles,
                color_schemes,
                appearance,
            },
            warnings,
        )
    }

    /// Write profiles back into an existing TOML document, preserving formatting.
    ///
    /// Parses `existing_toml` with `toml_edit`, sets `default_profile`, and
    /// completely replaces the `[profiles]` table with one rebuilt from
    /// `profiles` (sorted by name for deterministic output). All other
    /// sections — including comments and formatting — are left untouched.
    ///
    /// Each profile table gets `color_scheme` plus, when present, `shell`,
    /// `working_directory`, `icon`, `badge_color` (as `#rrggbb`), and an
    /// `[profiles.<name>.auto_switch]` sub-table with any of `hostname`,
    /// `username`, `cwd`.
    ///
    /// Returns the serialized document. If `existing_toml` fails to parse,
    /// starts from an empty document instead of propagating the error, since
    /// this is meant to always succeed as a "best effort" write-back.
    pub fn write_profiles_to_toml(
        existing_toml: &str,
        default_profile: &str,
        profiles: &HashMap<String, crate::profile::Profile>,
    ) -> String {
        let mut doc = existing_toml
            .parse::<toml_edit::DocumentMut>()
            .unwrap_or_default();

        doc["default_profile"] = toml_edit::value(default_profile);

        // Remove the old [profiles] section entirely, then rebuild it.
        doc.remove("profiles");

        let mut profiles_table = toml_edit::Table::new();
        let mut names: Vec<&String> = profiles.keys().collect();
        names.sort();

        for name in names {
            let profile = &profiles[name];
            let mut profile_table = toml_edit::Table::new();

            profile_table["color_scheme"] = toml_edit::value(profile.color_scheme.as_str());
            if let Some(shell) = &profile.shell {
                profile_table["shell"] = toml_edit::value(shell.as_str());
            }
            if let Some(working_directory) = &profile.working_directory {
                profile_table["working_directory"] = toml_edit::value(working_directory.as_str());
            }
            if let Some(icon) = &profile.icon {
                profile_table["icon"] = toml_edit::value(icon.as_str());
            }
            if let Some(badge_color) = &profile.badge_color {
                profile_table["badge_color"] = toml_edit::value(badge_color.to_hex());
            }
            if let Some(context_tint) = profile.context_tint {
                profile_table["context_tint"] = toml_edit::value(f64::from(context_tint));
            }
            if let Some(auto_switch) = &profile.auto_switch {
                let mut auto_switch_table = toml_edit::Table::new();
                if let Some(hostname) = &auto_switch.hostname {
                    auto_switch_table["hostname"] = toml_edit::value(hostname.as_str());
                }
                if let Some(username) = &auto_switch.username {
                    auto_switch_table["username"] = toml_edit::value(username.as_str());
                }
                if let Some(cwd) = &auto_switch.cwd {
                    auto_switch_table["cwd"] = toml_edit::value(cwd.as_str());
                }
                profile_table["auto_switch"] = toml_edit::Item::Table(auto_switch_table);
            }

            profiles_table[name.as_str()] = toml_edit::Item::Table(profile_table);
        }

        doc["profiles"] = toml_edit::Item::Table(profiles_table);

        doc.to_string()
    }

    /// Validate keybinding combo strings and canonicalize their key representation.
    ///
    /// Empty-string values (unbinds) are kept as-is. Each key combo must parse
    /// via [`crate::keybinds::KeyCombo::from_config_str`]; invalid combos are
    /// dropped and a [`ConfigWarning::InvalidKeybinding`] is emitted.
    /// Valid combos are stored under their canonical form from
    /// [`crate::keybinds::KeyCombo::to_config_str`].
    fn validate_keybindings(
        raw: HashMap<String, String>,
        warnings: &mut Vec<ConfigWarning>,
    ) -> HashMap<String, String> {
        use crate::keybinds::KeyCombo;

        let mut validated = HashMap::new();
        for (combo_str, action) in raw {
            match KeyCombo::from_config_str(&combo_str) {
                Some(combo) => {
                    let canonical = combo.to_config_str();
                    if validated.contains_key(&canonical) {
                        warnings.push(ConfigWarning::InvalidKeybinding {
                            combo: combo_str,
                            message: format!(
                                "duplicate binding for \"{canonical}\" (different spelling)"
                            ),
                        });
                    }
                    validated.insert(canonical, action);
                }
                None => {
                    warnings.push(ConfigWarning::InvalidKeybinding {
                        combo: combo_str,
                        message: "invalid key combination".to_string(),
                    });
                }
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
        /// Profile definitions changed.
        const PROFILES      = 0b0100_0000;
        /// Color scheme definitions changed.
        const COLOR_SCHEMES = 0b1000_0000;
        /// Appearance settings changed.
        const APPEARANCE    = 0b1_0000_0000;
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
        if self.profiles != other.profiles || self.default_profile != other.default_profile {
            changes |= ConfigChange::PROFILES;
        }
        if self.color_schemes != other.color_schemes {
            changes |= ConfigChange::COLOR_SCHEMES;
        }
        if self.appearance != other.appearance {
            changes |= ConfigChange::APPEARANCE;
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
        assert_eq!(cfg.terminal.scrollback_lines, DEFAULT_MAX_SCROLLBACK);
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
    fn from_toml_wrong_type_field_level_recovery() {
        let (cfg, warnings) = Config::from_toml(
            r#"
            [font]
            family = "Fira Code"
            size = "not a number"
        "#,
        );
        // family survived despite size being wrong type
        assert_eq!(cfg.font.family, "Fira Code");
        // size fell back to default
        assert_eq!(cfg.font.size, Config::default().font.size);
        // warning was emitted for the bad field
        assert!(warnings
            .iter()
            .any(|w| matches!(w, ConfigWarning::InvalidValue { key, .. } if key == "size")));
    }

    #[test]
    fn from_toml_keybinding_canonicalized() {
        let (cfg, warnings) = Config::from_toml(
            r#"
            [keybindings]
            "Shift+Ctrl+c" = "terminal.copy"
        "#,
        );
        assert!(warnings.is_empty());
        // Stored in canonical form, not the raw string
        assert_eq!(
            cfg.keybindings.get("ctrl+shift+c").map(String::as_str),
            Some("terminal.copy")
        );
        assert!(!cfg.keybindings.contains_key("Shift+Ctrl+c"));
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
    fn from_toml_nan_font_size_uses_default_and_warns() {
        let (cfg, warnings) = Config::from_toml("[font]\nsize = nan");
        assert_eq!(cfg.font.size, Config::default().font.size);
        assert!(warnings.iter().any(|w| matches!(
            w,
            ConfigWarning::InvalidValue { section, key, .. }
                if section == "font" && key == "size"
        )));
    }

    #[test]
    fn from_toml_inf_opacity_clamped() {
        let (cfg, _) = Config::from_toml("[colors]\nbackground_opacity = inf");
        assert_eq!(cfg.colors.background_opacity, 1.0);
    }

    #[test]
    fn from_toml_nan_opacity_uses_default_and_warns() {
        let (cfg, warnings) = Config::from_toml("[colors]\nbackground_opacity = nan");
        assert!((cfg.colors.background_opacity - 0.92).abs() < f64::EPSILON);
        assert!(warnings.iter().any(|w| matches!(
            w,
            ConfigWarning::InvalidValue { section, key, .. }
                if section == "colors" && key == "background_opacity"
        )));
    }

    #[test]
    fn cursor_style_decscusr_params() {
        assert_eq!(CursorStyle::Block.decscusr_param(), 2);
        assert_eq!(CursorStyle::Bar.decscusr_param(), 5);
        assert_eq!(CursorStyle::Underline.decscusr_param(), 4);
        assert_eq!(CursorStyle::BlockHollow.decscusr_param(), 2);
    }

    #[test]
    fn from_toml_negative_scrollback_warns() {
        let (cfg, warnings) = Config::from_toml("[terminal]\nscrollback_lines = -5");
        assert_eq!(
            cfg.terminal.scrollback_lines,
            Config::default().terminal.scrollback_lines
        );
        assert!(warnings.iter().any(
            |w| matches!(w, ConfigWarning::InvalidValue { key, .. } if key == "scrollback_lines")
        ));
    }

    #[test]
    fn from_toml_inf_font_size_clamped() {
        let (cfg, _) = Config::from_toml("[font]\nsize = inf");
        assert_eq!(cfg.font.size, 72.0);
    }

    #[test]
    fn from_toml_section_wrong_type_warns() {
        let (cfg, warnings) = Config::from_toml("font = 42");
        assert_eq!(cfg.font, FontConfig::default());
        assert!(warnings.iter().any(
            |w| matches!(w, ConfigWarning::InvalidValue { section, .. } if section == "font")
        ));
    }

    // -----------------------------------------------------------------------
    // Profile and color scheme parsing tests
    // -----------------------------------------------------------------------

    #[test]
    fn from_toml_parses_profiles() {
        let toml = r##"
default_profile = "dev"

[profiles.dev]
color_scheme = "dracula"
shell = "/bin/zsh"
icon = "code-symbolic"
badge_color = "#ff0000"

[profiles.dev.auto_switch]
cwd = ".*/Projects/.*"
"##;
        let (cfg, warnings) = Config::from_toml(toml);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(cfg.default_profile, "dev");
        let dev = cfg.profiles.get("dev").expect("dev profile should exist");
        assert_eq!(dev.color_scheme, "dracula");
        assert_eq!(dev.shell.as_deref(), Some("/bin/zsh"));
        assert_eq!(dev.icon.as_deref(), Some("code-symbolic"));
        assert_eq!(dev.badge_color.expect("badge_color should exist").r, 0xff);
        let rules = dev.auto_switch.as_ref().expect("auto_switch should exist");
        assert_eq!(rules.cwd.as_deref(), Some(".*/Projects/.*"));
        assert!(rules.hostname.is_none());
    }

    #[test]
    fn from_toml_parses_color_schemes() {
        let toml = r##"
[color_schemes.custom]
foreground = "#c0c5ce"
background = "#2b303b"
cursor = "#c0c5ce"

[color_schemes.custom.palette]
black = "#2b303b"
red = "#bf616a"
green = "#a3be8c"
yellow = "#ebcb8b"
blue = "#8fa1b3"
magenta = "#b48ead"
cyan = "#96b5b4"
white = "#c0c5ce"
bright_black = "#65737e"
bright_red = "#bf616a"
bright_green = "#a3be8c"
bright_yellow = "#ebcb8b"
bright_blue = "#8fa1b3"
bright_magenta = "#b48ead"
bright_cyan = "#96b5b4"
bright_white = "#eff1f5"
"##;
        let (cfg, warnings) = Config::from_toml(toml);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        let custom = cfg
            .color_schemes
            .get("custom")
            .expect("custom scheme should exist");
        assert_eq!(
            custom.foreground,
            HexColor {
                r: 0xc0,
                g: 0xc5,
                b: 0xce
            }
        );
        assert_eq!(custom.palette[1].r, 0xbf); // red
    }

    #[test]
    fn from_toml_default_profile_defaults_to_default() {
        let (cfg, _) = Config::from_toml("");
        assert_eq!(cfg.default_profile, "default");
        assert!(cfg.profiles.is_empty());
        assert!(cfg.color_schemes.is_empty());
    }

    #[test]
    fn diff_detects_profile_changes() {
        let a = Config::default();
        let mut b = Config::default();
        assert!(a.diff(&b).is_empty());

        b.default_profile = "server".to_string();
        assert!(a.diff(&b).contains(ConfigChange::PROFILES));

        b.default_profile = a.default_profile.clone();
        b.profiles
            .insert("new".to_string(), crate::profile::Profile::default());
        assert!(a.diff(&b).contains(ConfigChange::PROFILES));
    }

    #[test]
    fn diff_detects_color_scheme_changes() {
        let a = Config::default();
        let mut b = Config::default();

        b.color_schemes.insert(
            "custom".to_string(),
            crate::color_scheme::ColorScheme {
                name: "custom".to_string(),
                foreground: HexColor { r: 0, g: 0, b: 0 },
                background: HexColor {
                    r: 0xff,
                    g: 0xff,
                    b: 0xff,
                },
                cursor: HexColor { r: 0, g: 0, b: 0 },
                palette: [HexColor { r: 0, g: 0, b: 0 }; 16],
            },
        );
        assert!(a.diff(&b).contains(ConfigChange::COLOR_SCHEMES));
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

    // -----------------------------------------------------------------------
    // Appearance tests
    // -----------------------------------------------------------------------

    #[test]
    fn profile_context_tint_is_optional_clamped_and_survives_a_write_back() {
        let (cfg, warnings) = Config::from_toml(
            r#"
[profiles.plain]
color_scheme = "nord"

[profiles.loud]
color_scheme = "nord"
context_tint = 0.75

[profiles.silly]
color_scheme = "nord"
context_tint = 9.0
"#,
        );
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(
            cfg.profiles["plain"].context_tint, None,
            "absent means global"
        );
        assert_eq!(cfg.profiles["loud"].context_tint, Some(0.75));
        assert_eq!(cfg.profiles["silly"].context_tint, Some(1.0), "clamped");

        // The write-back rebuilds the whole [profiles] section, so an override
        // it forgot to serialize would be silently dropped the next time the
        // user renamed a profile.
        let written = Config::write_profiles_to_toml("", &cfg.default_profile, &cfg.profiles);
        let (round_tripped, _) = Config::from_toml(&written);
        assert_eq!(round_tripped.profiles["loud"].context_tint, Some(0.75));
        assert_eq!(round_tripped.profiles["plain"].context_tint, None);
    }

    #[test]
    fn appearance_context_tint_defaults_and_clamps() {
        let (config, _) = Config::from_toml("");
        assert_eq!(config.appearance.context_tint, DEFAULT_CONTEXT_TINT);

        let (config, _) = Config::from_toml("[appearance]\ncontext_tint = 0.5\n");
        assert_eq!(config.appearance.context_tint, 0.5);

        // An integer is a valid TOML float here, and out-of-range values clamp
        // rather than making the whole file unloadable.
        let (config, _) = Config::from_toml("[appearance]\ncontext_tint = 4\n");
        assert_eq!(config.appearance.context_tint, 1.0);
        let (config, _) = Config::from_toml("[appearance]\ncontext_tint = -2.0\n");
        assert_eq!(config.appearance.context_tint, 0.0);
    }

    #[test]
    fn appearance_defaults_to_context_border_true() {
        let cfg = Config::default();
        assert!(cfg.appearance.context_border);
    }

    #[test]
    fn appearance_parses_from_toml() {
        let toml = r#"
[appearance]
context_border = false
"#;
        let (cfg, warnings) = Config::from_toml(toml);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert!(!cfg.appearance.context_border);
    }

    #[test]
    fn appearance_missing_uses_defaults() {
        let toml = "";
        let (cfg, _) = Config::from_toml(toml);
        assert!(cfg.appearance.context_border);
    }

    #[test]
    fn appearance_diff_detects_context_border_change() {
        let a = Config::default();
        let mut b = Config::default();
        b.appearance.context_border = false;
        assert!(a.diff(&b).contains(ConfigChange::APPEARANCE));
    }

    // -----------------------------------------------------------------------
    // Config::write_profiles_to_toml tests
    // -----------------------------------------------------------------------

    #[test]
    fn write_profiles_round_trips() {
        let mut profiles = HashMap::new();
        profiles.insert(
            "server".to_string(),
            crate::profile::Profile {
                color_scheme: "solarized-dark".to_string(),
                shell: Some("/bin/bash".to_string()),
                working_directory: Some("/var/log".to_string()),
                icon: Some("server-symbolic".to_string()),
                badge_color: Some(HexColor {
                    r: 0xf3,
                    g: 0x8b,
                    b: 0xa8,
                }),
                auto_switch: Some(crate::profile::AutoSwitchRules {
                    hostname: Some("prod-.*".to_string()),
                    username: None,
                    cwd: Some("/var/log.*".to_string()),
                }),
                context_tint: Some(0.4),
            },
        );
        let existing_toml = r#"
# My config
[font]
size = 14
"#;
        let result = Config::write_profiles_to_toml(existing_toml, "server", &profiles);
        let (reparsed, warnings) = Config::from_toml(&result);
        assert!(warnings.is_empty(), "warnings: {warnings:?}");
        assert_eq!(reparsed.profiles.len(), 1);
        let p = &reparsed.profiles["server"];
        assert_eq!(p.color_scheme, "solarized-dark");
        assert_eq!(p.shell.as_deref(), Some("/bin/bash"));
        assert_eq!(p.working_directory.as_deref(), Some("/var/log"));
        assert_eq!(p.icon.as_deref(), Some("server-symbolic"));
        assert!(p.badge_color.is_some());
        let auto = p.auto_switch.as_ref().unwrap();
        assert_eq!(auto.hostname.as_deref(), Some("prod-.*"));
        assert!(auto.username.is_none());
        assert_eq!(auto.cwd.as_deref(), Some("/var/log.*"));
    }

    #[test]
    fn write_profiles_preserves_comments() {
        let existing_toml = r#"# Global settings
[font]
size = 14

# Shell settings
[shell]
command = "/bin/zsh"
"#;
        let profiles = HashMap::new();
        let result = Config::write_profiles_to_toml(existing_toml, "default", &profiles);
        assert!(result.contains("# Global settings"));
        assert!(result.contains("# Shell settings"));
        assert!(result.contains("size = 14"));
    }

    #[test]
    fn write_profiles_sets_default_profile() {
        let profiles = HashMap::new();
        let result = Config::write_profiles_to_toml("", "myprofile", &profiles);
        assert!(result.contains("default_profile"));
        let (reparsed, _) = Config::from_toml(&result);
        assert_eq!(reparsed.default_profile, "myprofile");
    }

    #[test]
    fn write_profiles_removes_absent_profiles() {
        let existing = r#"
[profiles.old]
color_scheme = "dracula"

[profiles.keep]
color_scheme = "nord"
"#;
        let mut profiles = HashMap::new();
        profiles.insert(
            "keep".to_string(),
            crate::profile::Profile {
                color_scheme: "nord".to_string(),
                ..crate::profile::Profile::default()
            },
        );
        let result = Config::write_profiles_to_toml(existing, "default", &profiles);
        let (reparsed, _) = Config::from_toml(&result);
        assert_eq!(reparsed.profiles.len(), 1);
        assert!(reparsed.profiles.contains_key("keep"));
        assert!(!reparsed.profiles.contains_key("old"));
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
            let (cfg, _) = Config::from_toml(&s);
            prop_assert_eq!(cfg.diff(&cfg), ConfigChange::empty());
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
