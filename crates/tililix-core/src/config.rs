//! TOML configuration model for Tililix.
//!
//! Pure parsing, validation, and diffing — no I/O, no GTK.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;

/// Default maximum scrollback lines.
pub const DEFAULT_MAX_SCROLLBACK: usize = 100_000;

/// Default context tint strength for profiles.
pub const DEFAULT_CONTEXT_TINT: f32 = 0.30;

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
    #[cfg(test)]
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
            Self::Block => 1,       // blinking block
            Self::Bar => 5,         // blinking bar
            Self::Underline => 3,   // blinking underline
            Self::BlockHollow => 2, // steady block (outline rendered by us, unfocused)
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
    /// Cursor color.
    pub cursor: HexColor,
    /// 16 ANSI palette colors (indices 0-15).
    pub palette: [HexColor; 16],
}

impl ColorConfig {
    /// Builds a `ColorConfig` from the bundled default scheme.
    ///
    /// Used as fallback values when parsing user-defined color schemes
    /// with missing fields.
    pub(crate) fn from_default_scheme() -> Self {
        let scheme = crate::color_scheme::bundled_color_schemes()
            .get(crate::color_scheme::DEFAULT_SCHEME)
            .expect("default scheme must always be bundled");
        Self {
            foreground: scheme.foreground,
            background: scheme.background,
            cursor: scheme.cursor,
            palette: scheme.palette,
        }
    }
}

/// Appearance settings that apply globally (not per-profile).
#[derive(Debug, Clone, PartialEq)]
pub struct AppearanceConfig {
    /// Whether to draw a colored border around panes based on context.
    pub context_border: bool,
    /// Background opacity in `[0.0, 1.0]`.
    pub background_opacity: f64,
    /// Text transparency for unfocused panes in `[0.0, 1.0]` (0.0 = fully opaque).
    pub unfocused_text_transparency: f64,
    /// Desaturation strength for unfocused panes in `[0.0, 1.0]` (0.0 = full color).
    pub unfocused_text_desaturation: f64,
}

impl Default for AppearanceConfig {
    /// Returns the default appearance configuration.
    fn default() -> Self {
        Self {
            context_border: true,
            background_opacity: 0.92,
            unfocused_text_transparency: 0.2,
            unfocused_text_desaturation: 0.1,
        }
    }
}

/// Complete application configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Global appearance settings (border, opacity).
    pub appearance: AppearanceConfig,
    /// `[notifications]`: toast placement and routing, shared by every profile.
    pub notifications: crate::notify::GlobalNotificationSettings,
    /// Keybinding overrides (combo string → action name).
    pub keybindings: HashMap<String, String>,
    /// Default profile name for new terminals.
    pub default_profile: String,
    /// Display order for profiles in UI.
    pub profile_order: Vec<String>,
    /// Named profiles owning all per-terminal settings.
    pub profiles: HashMap<String, crate::profile::Profile>,
    /// User-defined color schemes (override bundled by name).
    pub color_schemes: HashMap<String, crate::color_scheme::ColorScheme>,
}

impl Default for Config {
    /// Returns the default application configuration.
    ///
    /// All sub-configs use their own defaults. Keybindings map starts empty.
    fn default() -> Self {
        Self {
            appearance: AppearanceConfig::default(),
            notifications: Default::default(),
            keybindings: HashMap::new(),
            default_profile: "default".to_string(),
            profile_order: Vec::new(),
            profiles: HashMap::new(),
            color_schemes: HashMap::new(),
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
    /// A keybinding names a renamed action; it is bound under the new name.
    DeprecatedAction {
        /// The combo string as written in the file.
        combo: String,
        /// The action name as written in the file.
        old: String,
        /// The name the binding now uses.
        new: String,
    },
    /// A legacy TOML section was consumed and migrated into profiles.
    DeprecatedSection {
        /// Section name (e.g. "font", "terminal", "shell").
        section: String,
        /// Human-readable migration hint.
        message: String,
    },
}

impl fmt::Display for ConfigWarning {
    /// One plain line per problem, as `tililix check` prints it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigWarning::InvalidToml {
                line,
                column,
                message,
            } => {
                write!(f, "config.toml:{line}:{column}: {message}")
            }
            ConfigWarning::InvalidValue {
                section,
                key,
                message,
            } => {
                write!(f, "[{section}] {key}: {message}")
            }
            ConfigWarning::InvalidColor { key, value } => {
                write!(f, "{key}: invalid colour '{value}', expected #rrggbb")
            }
            ConfigWarning::InvalidKeybinding { combo, message } => {
                write!(f, "[keybindings] {combo}: {message}")
            }
            ConfigWarning::DeprecatedAction { combo, old, new } => {
                write!(
                    f,
                    "[keybindings] {combo}: \"{old}\" is deprecated, use \"{new}\""
                )
            }
            ConfigWarning::DeprecatedSection { section, message } => {
                write!(f, "[{section}] is deprecated: {message}")
            }
        }
    }
}

impl ConfigWarning {
    /// Whether `check` fails on this warning: everything but a deprecation notice.
    pub fn is_error(&self) -> bool {
        !matches!(
            self,
            ConfigWarning::DeprecatedSection { .. } | ConfigWarning::DeprecatedAction { .. }
        )
    }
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

/// Parses a `[profiles.<name>.notifications]` table and its `bell`
/// sub-table. A bad value warns and keeps that key's default; unknown keys
/// are ignored. The old `bell = "<mode>"` string is not migrated.
fn parse_notifications(
    table: &toml::Table,
    section: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> crate::notify::NotificationSettings {
    use crate::notify::{NotificationSettings, SoundUse};
    let defaults = NotificationSettings::default();
    let bell = match table.get("bell") {
        None => defaults.bell,
        Some(toml::Value::Table(bell)) => parse_bell(bell, &format!("{section}.bell"), warnings),
        Some(other) => {
            let message = match other.as_str() {
                Some(old) => format!(
                    "bell = {old:?} is no longer supported; use a [{section}.bell] table \
                     with sound, flash and indicator"
                ),
                None => format!("expected a table, got {}", toml_type_name(other)),
            };
            warnings.push(ConfigWarning::InvalidValue {
                section: section.to_string(),
                key: "bell".to_string(),
                message,
            });
            defaults.bell
        }
    };
    NotificationSettings {
        bell,
        sound: parse_sound(table, section, "sound", SoundUse::Notification, warnings),
        desktop: extract_bool(table, section, "desktop", warnings).unwrap_or(defaults.desktop),
        progress: extract_bool(table, section, "progress", warnings).unwrap_or(defaults.progress),
    }
}

/// Parses the global `[notifications]` table. A bad value warns and keeps
/// that key's default; unknown keys are ignored.
fn parse_global_notifications(
    table: &toml::Table,
    warnings: &mut Vec<ConfigWarning>,
) -> crate::notify::GlobalNotificationSettings {
    use crate::notify::{GlobalNotificationSettings, Routing, ToastPosition};
    let defaults = GlobalNotificationSettings::default();
    let toast_position = extract_notification_choice(
        table,
        "toast_position",
        warnings,
        ToastPosition::from_config_str,
        &ToastPosition::ALL.map(ToastPosition::as_config_str),
    )
    .unwrap_or(defaults.toast_position);
    let routing = extract_notification_choice(
        table,
        "routing",
        warnings,
        Routing::from_config_str,
        &Routing::ALL.map(Routing::as_config_str),
    )
    .unwrap_or(defaults.routing);
    GlobalNotificationSettings {
        toast_position,
        routing,
    }
}

/// A `[notifications]` string key that must be one of `spellings`. Anything
/// else warns and yields `None`.
fn extract_notification_choice<T>(
    table: &toml::Table,
    key: &str,
    warnings: &mut Vec<ConfigWarning>,
    parse: fn(&str) -> Option<T>,
    spellings: &[&str],
) -> Option<T> {
    let raw = extract_string(table, "notifications", key, warnings)?;
    let parsed = parse(&raw);
    if parsed.is_none() {
        warnings.push(ConfigWarning::InvalidValue {
            section: "notifications".to_string(),
            key: key.to_string(),
            message: format!(
                "unknown value \"{raw}\", expected one of {}",
                spellings.join(", ")
            ),
        });
    }
    parsed
}

/// Parses a `[profiles.<name>.notifications.bell]` table, key by key.
fn parse_bell(
    table: &toml::Table,
    section: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> crate::notify::BellSettings {
    let defaults = crate::notify::BellSettings::default();
    crate::notify::BellSettings {
        sound: parse_sound(
            table,
            section,
            "sound",
            crate::notify::SoundUse::Bell,
            warnings,
        ),
        flash: extract_bool(table, section, "flash", warnings).unwrap_or(defaults.flash),
        indicator: extract_bool(table, section, "indicator", warnings)
            .unwrap_or(defaults.indicator),
    }
}

/// A `sound` key read as a [`crate::notify::SoundChoice`] for `usage`. An
/// absent key gives that use's default; an invalid one gives the default
/// with a warning.
fn parse_sound(
    table: &toml::Table,
    section: &str,
    key: &str,
    usage: crate::notify::SoundUse,
    warnings: &mut Vec<ConfigWarning>,
) -> crate::notify::SoundChoice {
    extract_string(table, section, key, warnings)
        .and_then(|raw| match crate::notify::SoundChoice::parse(&raw, usage) {
            Ok(choice) => Some(choice),
            Err(e) => {
                warnings.push(ConfigWarning::InvalidValue {
                    section: section.to_string(),
                    key: key.to_string(),
                    message: format!("{raw:?}: {e}"),
                });
                None
            }
        })
        .unwrap_or_else(|| usage.default_choice())
}

impl Config {
    /// Parse config from a TOML string.
    ///
    /// Handles legacy `[font]`, `[terminal]`, `[shell]` sections by migrating
    /// their values into profiles as per-field fallbacks. Precedence per field:
    /// `[profiles.X].field` > legacy section > `Profile::default()`.
    pub fn from_toml(toml_str: &str) -> (Self, Vec<ConfigWarning>) {
        let mut warnings = Vec::new();

        // First pass: parse into a generic TOML table.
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

        let profile_defaults = crate::profile::Profile::default();
        let appearance_defaults = AppearanceConfig::default();

        // -------------------------------------------------------------------
        // Legacy section extraction (each section fetched once to avoid
        // duplicate type-mismatch warnings)
        // -------------------------------------------------------------------

        let font_section = get_section(&table, "font", &mut warnings);
        let terminal_section = get_section(&table, "terminal", &mut warnings);
        let shell_section = get_section(&table, "shell", &mut warnings);

        let legacy_font_family =
            font_section.and_then(|ft| extract_string(ft, "font", "family", &mut warnings));
        let legacy_font_size = font_section.and_then(|ft| {
            extract_f64(ft, "font", "size", &mut warnings)
                .map(|s| s.clamp(4.0, 72.0))
                .filter(|s| s.is_finite())
        });

        let legacy_scrollback = terminal_section.and_then(|tt| {
            extract_usize(tt, "terminal", "scrollback_lines", &mut warnings).map(|s| s.min(500_000))
        });
        let legacy_cursor_style = terminal_section.and_then(|tt| {
            extract_string(tt, "terminal", "cursor_style", &mut warnings).and_then(|cs| {
                CursorStyle::from_config_str(&cs).or_else(|| {
                    warnings.push(ConfigWarning::InvalidValue {
                        section: "terminal".to_string(),
                        key: "cursor_style".to_string(),
                        message: format!(
                            "unknown cursor style \"{cs}\", expected block/bar/underline"
                        ),
                    });
                    None
                })
            })
        });

        let legacy_shell_command =
            shell_section.and_then(|st| extract_string(st, "shell", "command", &mut warnings));
        let legacy_shell_cwd = shell_section
            .and_then(|st| extract_string(st, "shell", "working_directory", &mut warnings));

        // context_tint legacy: was under [appearance] in pre-profile configs
        let appearance_section = get_section(&table, "appearance", &mut warnings);
        let legacy_context_tint = appearance_section.and_then(|at| {
            extract_f64(at, "appearance", "context_tint", &mut warnings)
                .map(|t| (t as f32).clamp(0.0, 1.0))
        });

        // Emit deprecation warnings for consumed legacy sections
        if font_section.is_some() {
            warnings.push(ConfigWarning::DeprecatedSection {
                section: "font".to_string(),
                message: "move font_family/font_size into [profiles.*]".to_string(),
            });
        }
        if terminal_section.is_some() {
            warnings.push(ConfigWarning::DeprecatedSection {
                section: "terminal".to_string(),
                message: "move scrollback_lines/cursor_style into [profiles.*]".to_string(),
            });
        }
        if shell_section.is_some() {
            warnings.push(ConfigWarning::DeprecatedSection {
                section: "shell".to_string(),
                message: "move shell/working_directory into [profiles.*]".to_string(),
            });
        }

        // -------------------------------------------------------------------
        // Appearance — background_opacity from [appearance] or legacy [colors]
        // -------------------------------------------------------------------

        // Extract legacy background_opacity from [colors] (used as fallback)
        let colors_section = get_section(&table, "colors", &mut warnings);
        let legacy_bg_opacity = colors_section
            .and_then(|ct| extract_f64(ct, "colors", "background_opacity", &mut warnings));

        let appearance = {
            // background_opacity: [appearance] first, fall back to legacy [colors]
            let bg_opacity = appearance_section
                .and_then(|at| extract_f64(at, "appearance", "background_opacity", &mut warnings))
                .or(legacy_bg_opacity)
                .map(|o| o.clamp(0.0, 1.0))
                .and_then(|o| {
                    if o.is_finite() {
                        Some(o)
                    } else {
                        warnings.push(ConfigWarning::InvalidValue {
                            section: "appearance".to_string(),
                            key: "background_opacity".to_string(),
                            message: "value must be finite (not NaN or infinity)".to_string(),
                        });
                        None
                    }
                })
                .unwrap_or(appearance_defaults.background_opacity);

            let context_border = appearance_section
                .and_then(|at| extract_bool(at, "appearance", "context_border", &mut warnings))
                .unwrap_or(appearance_defaults.context_border);

            let unfocused_text_transparency = appearance_section
                .and_then(|at| {
                    extract_f64(
                        at,
                        "appearance",
                        "unfocused_text_transparency",
                        &mut warnings,
                    )
                })
                .map(|o| o.clamp(0.0, 1.0))
                .and_then(|o| {
                    if o.is_finite() {
                        Some(o)
                    } else {
                        warnings.push(ConfigWarning::InvalidValue {
                            section: "appearance".to_string(),
                            key: "unfocused_text_transparency".to_string(),
                            message: "value must be finite (not NaN or infinity)".to_string(),
                        });
                        None
                    }
                })
                .unwrap_or(appearance_defaults.unfocused_text_transparency);

            let unfocused_text_desaturation = appearance_section
                .and_then(|at| {
                    extract_f64(
                        at,
                        "appearance",
                        "unfocused_text_desaturation",
                        &mut warnings,
                    )
                })
                .map(|o| o.clamp(0.0, 1.0))
                .and_then(|o| {
                    if o.is_finite() {
                        Some(o)
                    } else {
                        warnings.push(ConfigWarning::InvalidValue {
                            section: "appearance".to_string(),
                            key: "unfocused_text_desaturation".to_string(),
                            message: "value must be finite (not NaN or infinity)".to_string(),
                        });
                        None
                    }
                })
                .unwrap_or(appearance_defaults.unfocused_text_desaturation);

            AppearanceConfig {
                context_border,
                background_opacity: bg_opacity,
                unfocused_text_transparency,
                unfocused_text_desaturation,
            }
        };

        let notifications = get_section(&table, "notifications", &mut warnings)
            .map(|t| parse_global_notifications(t, &mut warnings))
            .unwrap_or_default();

        // -------------------------------------------------------------------
        // Keybindings
        // -------------------------------------------------------------------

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

        // -------------------------------------------------------------------
        // Top-level scalars
        // -------------------------------------------------------------------

        let default_profile = table
            .get("default_profile")
            .and_then(|v| v.as_str())
            .unwrap_or("default")
            .to_string();

        let profile_order: Vec<String> = table
            .get("profile_order")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        // -------------------------------------------------------------------
        // Profiles — per-field precedence: profile > legacy > builtin
        // -------------------------------------------------------------------

        let profiles = if let Some(pt) = get_section(&table, "profiles", &mut warnings) {
            let mut map = HashMap::new();
            for (name, value) in pt {
                if let Some(profile_table) = value.as_table() {
                    let section = format!("profiles.{name}");

                    let color_scheme =
                        extract_string(profile_table, &section, "color_scheme", &mut warnings)
                            .unwrap_or_else(|| profile_defaults.color_scheme.clone());

                    let font_family =
                        extract_string(profile_table, &section, "font_family", &mut warnings)
                            .or_else(|| legacy_font_family.clone())
                            .unwrap_or_else(|| profile_defaults.font_family.clone());

                    let font_size =
                        extract_f64(profile_table, &section, "font_size", &mut warnings)
                            .map(|s| s.clamp(4.0, 72.0))
                            .filter(|s| s.is_finite())
                            .or(legacy_font_size)
                            .unwrap_or(profile_defaults.font_size);

                    let cursor_style =
                        extract_string(profile_table, &section, "cursor_style", &mut warnings)
                            .and_then(|cs| {
                                CursorStyle::from_config_str(&cs).or_else(|| {
                                    warnings.push(ConfigWarning::InvalidValue {
                                        section: section.clone(),
                                        key: "cursor_style".to_string(),
                                        message: format!(
                                    "unknown cursor style \"{cs}\", expected block/bar/underline"
                                ),
                                    });
                                    None
                                })
                            })
                            .or(legacy_cursor_style)
                            .unwrap_or(profile_defaults.cursor_style);

                    let scrollback_lines =
                        extract_usize(profile_table, &section, "scrollback_lines", &mut warnings)
                            .map(|s| s.min(500_000))
                            .or(legacy_scrollback)
                            .unwrap_or(profile_defaults.scrollback_lines);

                    let shell = extract_string(profile_table, &section, "shell", &mut warnings)
                        .or_else(|| legacy_shell_command.clone())
                        .unwrap_or_else(|| profile_defaults.shell.clone());

                    let working_directory =
                        extract_string(profile_table, &section, "working_directory", &mut warnings)
                            .or_else(|| legacy_shell_cwd.clone())
                            .unwrap_or_else(|| profile_defaults.working_directory.clone());

                    let context_tint =
                        extract_f64(profile_table, &section, "context_tint", &mut warnings)
                            .map(|t| (t as f32).clamp(0.0, 1.0))
                            .or(legacy_context_tint)
                            .unwrap_or(profile_defaults.context_tint);

                    let icon = extract_string(profile_table, &section, "icon", &mut warnings);

                    let notifications_section = format!("{section}.notifications");
                    let notifications = match profile_table.get("notifications") {
                        None => profile_defaults.notifications.clone(),
                        Some(v) => match v.as_table() {
                            Some(nt) => {
                                parse_notifications(nt, &notifications_section, &mut warnings)
                            }
                            None => {
                                warnings.push(ConfigWarning::InvalidValue {
                                    section: notifications_section,
                                    key: String::new(),
                                    message: format!("expected a table, got {}", toml_type_name(v)),
                                });
                                profile_defaults.notifications.clone()
                            }
                        },
                    };

                    map.insert(
                        name.clone(),
                        crate::profile::Profile {
                            color_scheme,
                            font_family,
                            font_size,
                            cursor_style,
                            scrollback_lines,
                            shell,
                            working_directory,
                            context_tint,
                            icon,
                            notifications,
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
            // No [profiles.*] section — synthesize a "default" profile from
            // legacy sections + builtins.
            let mut map = HashMap::new();
            map.insert(
                "default".to_string(),
                crate::profile::Profile {
                    color_scheme: profile_defaults.color_scheme.clone(),
                    font_family: legacy_font_family
                        .unwrap_or_else(|| profile_defaults.font_family.clone()),
                    font_size: legacy_font_size.unwrap_or(profile_defaults.font_size),
                    cursor_style: legacy_cursor_style.unwrap_or(profile_defaults.cursor_style),
                    scrollback_lines: legacy_scrollback
                        .unwrap_or(profile_defaults.scrollback_lines),
                    shell: legacy_shell_command.unwrap_or_else(|| profile_defaults.shell.clone()),
                    working_directory: legacy_shell_cwd
                        .unwrap_or_else(|| profile_defaults.working_directory.clone()),
                    context_tint: legacy_context_tint.unwrap_or(profile_defaults.context_tint),
                    icon: None,
                    notifications: profile_defaults.notifications.clone(),
                },
            );
            map
        };

        // -------------------------------------------------------------------
        // Color schemes — iterate sub-tables
        // -------------------------------------------------------------------

        let color_schemes = if let Some(cs_table) =
            get_section(&table, "color_schemes", &mut warnings)
        {
            let mut map = HashMap::new();
            let scheme_color_defaults = ColorConfig::from_default_scheme();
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
                        scheme_color_defaults.foreground,
                        &mut warnings,
                    );
                    let background = validate_color(
                        &format!("{section}.background"),
                        &bg_str,
                        scheme_color_defaults.background,
                        &mut warnings,
                    );
                    let cursor = validate_color(
                        &format!("{section}.cursor"),
                        &cursor_str,
                        scheme_color_defaults.cursor,
                        &mut warnings,
                    );

                    let palette = if let Some(pt) =
                        scheme_table.get("palette").and_then(|v| v.as_table())
                    {
                        let dp = &scheme_color_defaults.palette;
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
                        scheme_color_defaults.palette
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

        // If the named default doesn't exist in the profiles map, fall back
        // to the first profile (alphabetically) so the invariant holds.
        let default_profile = if profiles.contains_key(&default_profile) {
            default_profile
        } else if let Some(first) = profiles.keys().min().cloned() {
            warnings.push(ConfigWarning::InvalidValue {
                section: "config".to_string(),
                key: "default_profile".to_string(),
                message: format!(
                    "default profile \"{default_profile}\" not found, using \"{first}\""
                ),
            });
            first
        } else {
            default_profile
        };

        (
            Config {
                appearance,
                notifications,
                keybindings,
                default_profile,
                profile_order,
                profiles,
                color_schemes,
            },
            warnings,
        )
    }

    /// Validate keybinding combo strings and canonicalize their key representation.
    ///
    /// Empty-string values (unbinds) are kept as-is. Each key combo must parse
    /// via [`crate::keybinds::KeyCombo::from_config_str`]; invalid combos are
    /// dropped and a [`ConfigWarning::InvalidKeybinding`] is emitted.
    /// Valid combos are stored under their canonical form from
    /// [`crate::keybinds::KeyCombo::to_config_str`]. An action listed in
    /// [`crate::keybinds::RENAMED_ACTIONS`] is stored under its new name, with
    /// a [`ConfigWarning::DeprecatedAction`].
    fn validate_keybindings(
        raw: HashMap<String, String>,
        warnings: &mut Vec<ConfigWarning>,
    ) -> HashMap<String, String> {
        use crate::keybinds::KeyCombo;

        let mut validated = HashMap::new();
        for (combo_str, mut action) in raw {
            match KeyCombo::from_config_str(&combo_str) {
                Some(combo) => {
                    if let Some(&(_, new)) = crate::keybinds::RENAMED_ACTIONS
                        .iter()
                        .find(|(old, _)| *old == action)
                    {
                        warnings.push(ConfigWarning::DeprecatedAction {
                            combo: combo_str.clone(),
                            old: std::mem::replace(&mut action, new.to_string()),
                            new: new.to_string(),
                        });
                    }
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
        /// Keybinding overrides changed.
        const KEYBINDINGS   = 0b0000_0100;
        /// Profile definitions changed (including per-profile font/cursor/shell/scrollback).
        const PROFILES      = 0b0100_0000;
        /// Color scheme definitions changed.
        const COLOR_SCHEMES = 0b1000_0000;
        /// Global appearance settings changed (opacity, context border).
        const APPEARANCE    = 0b0001_0000_0000;
        /// A profile's notification settings changed (bell, desktop, progress, sound).
        const NOTIFICATIONS = 0b0010_0000_0000;
        /// The global `[notifications]` table changed (toast position, routing).
        const NOTIFICATIONS_GLOBAL = 0b0100_0000_0000;
    }
}

impl Config {
    /// Compare two configs and return which subsystems changed.
    pub fn diff(&self, other: &Config) -> ConfigChange {
        let mut changes = ConfigChange::empty();
        if self.keybindings != other.keybindings {
            changes |= ConfigChange::KEYBINDINGS;
        }
        if profiles_without_notifications(&self.profiles)
            != profiles_without_notifications(&other.profiles)
            || self.default_profile != other.default_profile
            || self.profile_order != other.profile_order
        {
            changes |= ConfigChange::PROFILES;
        }
        if notifications_by_profile(&self.profiles) != notifications_by_profile(&other.profiles)
            || self.default_profile != other.default_profile
        {
            changes |= ConfigChange::NOTIFICATIONS;
        }
        if self.color_schemes != other.color_schemes {
            changes |= ConfigChange::COLOR_SCHEMES;
        }
        if self.appearance != other.appearance {
            changes |= ConfigChange::APPEARANCE;
        }
        if self.notifications != other.notifications {
            changes |= ConfigChange::NOTIFICATIONS_GLOBAL;
        }
        changes
    }
}

/// Profiles with their notification settings reset, so that a notification
/// switch alone does not count as a profile (recolour) change.
fn profiles_without_notifications(
    profiles: &HashMap<String, crate::profile::Profile>,
) -> HashMap<&str, crate::profile::Profile> {
    profiles
        .iter()
        .map(|(name, p)| {
            let mut p = p.clone();
            p.notifications = crate::notify::NotificationSettings::default();
            (name.as_str(), p)
        })
        .collect()
}

/// Each profile's notification settings, by name.
fn notifications_by_profile(
    profiles: &HashMap<String, crate::profile::Profile>,
) -> HashMap<&str, crate::notify::NotificationSettings> {
    profiles
        .iter()
        .map(|(name, p)| (name.as_str(), p.notifications.clone()))
        .collect()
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

// ---------------------------------------------------------------------------
// TOML serialization
// ---------------------------------------------------------------------------

/// Escape a string for TOML basic string representation.
///
/// Backslashes and double-quotes are escaped. Newlines become `\n`.
fn toml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

/// The name of the table `line` opens (`[name]`, quotes, inner spaces and a
/// trailing comment allowed), or `None` when `line` opens none. An
/// array-of-tables header yields a name that never matches a plain table.
fn table_header(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix('[')?;
    let (name, _) = rest.split_once(']')?;
    Some(name.trim().trim_matches('"'))
}

/// `existing_toml` without the table `name`, followed by `[name]` and `body`
/// when `body` is not empty. Every other line is kept.
fn replace_table(existing_toml: &str, name: &str, body: &str) -> String {
    let mut out = String::new();
    let mut in_table = false;
    for line in existing_toml.lines() {
        if let Some(header) = table_header(line) {
            in_table = header == name;
        }
        if !in_table {
            out.push_str(line);
            out.push('\n');
        }
    }
    let kept = out.trim_end().len();
    out.truncate(kept);
    if !body.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!("[{name}]\n"));
        out.push_str(body);
    } else if !out.is_empty() {
        out.push('\n');
    }
    out
}

impl Config {
    /// Serialize profiles, default_profile, and profile_order back into a TOML string.
    ///
    /// Preserves the rest of `existing_toml`: top-level lines first, then the
    /// profile scalars, then the other tables, then the profiles. Only writes
    /// profile fields that differ from `Profile::default()` to keep the output
    /// minimal.
    pub fn write_profiles_to_toml(
        existing_toml: &str,
        default_profile: &str,
        profile_order: &[String],
        profiles: &HashMap<String, crate::profile::Profile>,
    ) -> String {
        let profile_defaults = crate::profile::Profile::default();

        // Keep every line outside `[profiles.*]` and `[colors]`, minus the two
        // top-level keys written below. Lines before the first table header
        // stay top-level; the rest are tables, which must follow the top-level
        // keys, or those keys would land in the last table.
        let mut preamble = String::new();
        let mut tables = String::new();
        let mut in_table = false;
        let mut in_profiles_section = false;
        let mut in_colors_section = false;
        for line in existing_toml.lines() {
            let trimmed = line.trim();

            // Detect section headers
            if trimmed.starts_with('[') {
                in_table = true;
                in_profiles_section = trimmed.starts_with("[profiles");
                in_colors_section = trimmed == "[colors]" || trimmed.starts_with("[colors.");
            }

            // Skip everything inside [profiles.*] or [colors]/[colors.*]
            if in_profiles_section || in_colors_section {
                continue;
            }

            // Skip top-level profile-related keys
            if trimmed.starts_with("default_profile")
                && (trimmed == "default_profile"
                    || trimmed.starts_with("default_profile ")
                    || trimmed.starts_with("default_profile="))
            {
                continue;
            }
            if trimmed.starts_with("profile_order")
                && (trimmed == "profile_order"
                    || trimmed.starts_with("profile_order ")
                    || trimmed.starts_with("profile_order="))
            {
                continue;
            }

            let kept = if in_table { &mut tables } else { &mut preamble };
            kept.push_str(line);
            kept.push('\n');
        }

        let mut out = preamble.trim_end().to_owned();
        if !out.is_empty() {
            out.push_str("\n\n");
        }

        // Write top-level scalars
        out.push_str(&format!(
            "default_profile = \"{}\"\n",
            toml_escape(default_profile)
        ));

        if !profile_order.is_empty() {
            let items: Vec<String> = profile_order
                .iter()
                .map(|s| format!("\"{}\"", toml_escape(s)))
                .collect();
            out.push_str(&format!("profile_order = [{}]\n", items.join(", ")));
        }

        let tables = tables.trim_end();
        if !tables.is_empty() {
            out.push('\n');
            out.push_str(tables);
            out.push('\n');
        }

        // Iterate profiles in deterministic order: profile_order first, then
        // remaining keys sorted alphabetically.
        let ordered_set: std::collections::HashSet<&str> =
            profile_order.iter().map(|s| s.as_str()).collect();
        let mut sorted_remaining: Vec<&String> = profiles
            .keys()
            .filter(|k| !ordered_set.contains(k.as_str()))
            .collect();
        sorted_remaining.sort();
        let name_order: Vec<&str> = profile_order
            .iter()
            .filter(|n| profiles.contains_key(n.as_str()))
            .map(|s| s.as_str())
            .chain(sorted_remaining.into_iter().map(|s| s.as_str()))
            .collect();

        // Write each profile
        for name in name_order {
            let profile = match profiles.get(name) {
                Some(p) => p,
                None => continue,
            };
            out.push_str(&format!("\n[profiles.\"{}\"]\n", toml_escape(name)));

            // color_scheme — always write
            out.push_str(&format!(
                "color_scheme = \"{}\"\n",
                toml_escape(&profile.color_scheme)
            ));

            // font_family — write when different from default
            if profile.font_family != profile_defaults.font_family {
                out.push_str(&format!(
                    "font_family = \"{}\"\n",
                    toml_escape(&profile.font_family)
                ));
            }

            // font_size — write when different from default
            if (profile.font_size - profile_defaults.font_size).abs() > f64::EPSILON {
                out.push_str(&format!("font_size = {}\n", profile.font_size));
            }

            // cursor_style — write when different from default
            if profile.cursor_style != profile_defaults.cursor_style {
                let style_str = match profile.cursor_style {
                    CursorStyle::Block | CursorStyle::BlockHollow => "block",
                    CursorStyle::Bar => "bar",
                    CursorStyle::Underline => "underline",
                };
                out.push_str(&format!("cursor_style = \"{style_str}\"\n"));
            }

            // scrollback_lines — write when different from default
            if profile.scrollback_lines != profile_defaults.scrollback_lines {
                out.push_str(&format!(
                    "scrollback_lines = {}\n",
                    profile.scrollback_lines
                ));
            }

            // shell — write when non-empty
            if !profile.shell.is_empty() {
                out.push_str(&format!("shell = \"{}\"\n", toml_escape(&profile.shell)));
            }

            // working_directory — write when non-empty
            if !profile.working_directory.is_empty() {
                out.push_str(&format!(
                    "working_directory = \"{}\"\n",
                    toml_escape(&profile.working_directory)
                ));
            }

            // context_tint — write when different from default
            if (profile.context_tint - profile_defaults.context_tint).abs() > f32::EPSILON {
                out.push_str(&format!("context_tint = {}\n", profile.context_tint));
            }

            // icon — write when present
            if let Some(ref icon) = profile.icon {
                out.push_str(&format!("icon = \"{}\"\n", toml_escape(icon)));
            }

            // notifications — a sub-table and its bell table, each written
            // only when it differs from the defaults
            let notifications = &profile.notifications;
            let defaults = &profile_defaults.notifications;
            if notifications.desktop != defaults.desktop
                || notifications.progress != defaults.progress
                || notifications.sound != defaults.sound
            {
                out.push_str(&format!(
                    "\n[profiles.\"{}\".notifications]\n",
                    toml_escape(name)
                ));
                if notifications.desktop != defaults.desktop {
                    out.push_str(&format!("desktop = {}\n", notifications.desktop));
                }
                if notifications.progress != defaults.progress {
                    out.push_str(&format!("progress = {}\n", notifications.progress));
                }
                if notifications.sound != defaults.sound {
                    out.push_str(&format!(
                        "sound = \"{}\"\n",
                        toml_escape(&notifications.sound.to_config_string())
                    ));
                }
            }
            let (bell, bell_defaults) = (&notifications.bell, &defaults.bell);
            if bell != bell_defaults {
                out.push_str(&format!(
                    "\n[profiles.\"{}\".notifications.bell]\n",
                    toml_escape(name)
                ));
                if bell.sound != bell_defaults.sound {
                    out.push_str(&format!(
                        "sound = \"{}\"\n",
                        toml_escape(&bell.sound.to_config_string())
                    ));
                }
                if bell.flash != bell_defaults.flash {
                    out.push_str(&format!("flash = {}\n", bell.flash));
                }
                if bell.indicator != bell_defaults.indicator {
                    out.push_str(&format!("indicator = {}\n", bell.indicator));
                }
            }
        }

        out
    }

    /// Rewrites the global `[notifications]` table of `existing_toml`. The
    /// old table is dropped. A new one is appended with the keys that differ
    /// from the defaults, or none when nothing differs. Every other line,
    /// `[profiles.*.notifications]` included, is kept as it was.
    pub fn write_notifications_to_toml(
        existing_toml: &str,
        settings: &crate::notify::GlobalNotificationSettings,
    ) -> String {
        let defaults = crate::notify::GlobalNotificationSettings::default();
        let mut table = String::new();
        if settings.toast_position != defaults.toast_position {
            table.push_str(&format!(
                "toast_position = \"{}\"\n",
                settings.toast_position.as_config_str()
            ));
        }
        if settings.routing != defaults.routing {
            table.push_str(&format!(
                "routing = \"{}\"\n",
                settings.routing.as_config_str()
            ));
        }
        replace_table(existing_toml, "notifications", &table)
    }

    /// Rewrites the `[appearance]` table of `existing_toml`. The old table is
    /// dropped. A new one is appended with the keys that differ from the
    /// defaults, or none when nothing differs. Every other line is kept.
    ///
    /// A legacy `context_tint` in the old table is dropped too. Loading
    /// already copied it into each profile, and the profile writer saves it
    /// there.
    pub fn write_appearance_to_toml(existing_toml: &str, appearance: &AppearanceConfig) -> String {
        let defaults = AppearanceConfig::default();
        let mut table = String::new();
        if appearance.context_border != defaults.context_border {
            table.push_str(&format!("context_border = {}\n", appearance.context_border));
        }
        // `{}` prints the shortest text that parses back to the same f64.
        for (key, value, default) in [
            (
                "background_opacity",
                appearance.background_opacity,
                defaults.background_opacity,
            ),
            (
                "unfocused_text_transparency",
                appearance.unfocused_text_transparency,
                defaults.unfocused_text_transparency,
            ),
            (
                "unfocused_text_desaturation",
                appearance.unfocused_text_desaturation,
                defaults.unfocused_text_desaturation,
            ),
        ] {
            if value != default {
                table.push_str(&format!("{key} = {value}\n"));
            }
        }
        replace_table(existing_toml, "appearance", &table)
    }
}

// ---------------------------------------------------------------------------
// Profile CRUD methods
// ---------------------------------------------------------------------------

impl Config {
    /// Add a new named profile. Rejects empty names and duplicates.
    ///
    /// If no valid default profile exists yet, the new profile becomes
    /// the default automatically.
    pub fn add_profile(
        &mut self,
        name: String,
        profile: crate::profile::Profile,
    ) -> Result<(), String> {
        if name.is_empty() {
            return Err("profile name must not be empty".to_string());
        }
        if self.profiles.contains_key(&name) {
            return Err(format!("profile \"{name}\" already exists"));
        }
        let adopt_as_default = !self.profiles.contains_key(&self.default_profile);
        self.profiles.insert(name.clone(), profile);
        self.profile_order.push(name.clone());
        if adopt_as_default {
            self.default_profile = name;
        }
        Ok(())
    }

    /// Generate a unique profile name by appending a numeric suffix.
    ///
    /// `"base"` -> `"base 2"` -> `"base 3"` until no collision exists.
    pub fn unique_profile_name(&self, base: &str) -> String {
        if !self.profiles.contains_key(base) {
            return base.to_string();
        }
        let mut n = 2u32;
        loop {
            let candidate = format!("{base} {n}");
            if !self.profiles.contains_key(&candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    /// Clone an existing profile under a new unique name derived from the source.
    ///
    /// Returns the chosen name on success.
    pub fn clone_profile(&mut self, source: &str) -> Result<String, String> {
        let profile = self
            .profiles
            .get(source)
            .ok_or_else(|| format!("source profile \"{source}\" not found"))?
            .clone();
        let new_name = self.unique_profile_name(&format!("{source} (copy)"));
        self.profiles.insert(new_name.clone(), profile);
        self.profile_order.push(new_name.clone());
        Ok(new_name)
    }

    /// Delete a profile by name. Refuses to delete the current default profile.
    pub fn delete_profile(&mut self, name: &str) -> Result<(), String> {
        if name == self.default_profile {
            return Err("cannot delete the default profile".to_string());
        }
        if self.profiles.remove(name).is_none() {
            return Err(format!("profile \"{name}\" not found"));
        }
        self.profile_order.retain(|n| n != name);
        Ok(())
    }

    /// Set a different profile as the default. The profile must already exist.
    pub fn set_default_profile(&mut self, name: &str) -> Result<(), String> {
        if !self.profiles.contains_key(name) {
            return Err(format!("profile \"{name}\" not found"));
        }
        self.default_profile = name.to_string();
        Ok(())
    }

    /// Rename a profile. Updates the profiles map, default_profile if it was
    /// the default, and the profile_order entry.
    pub fn rename_profile_config(&mut self, old: &str, new: &str) -> Result<(), String> {
        if new.is_empty() {
            return Err("new profile name must not be empty".to_string());
        }
        if old == new {
            return Ok(());
        }
        if self.profiles.contains_key(new) {
            return Err(format!("profile \"{new}\" already exists"));
        }
        let profile = self
            .profiles
            .remove(old)
            .ok_or_else(|| format!("profile \"{old}\" not found"))?;
        self.profiles.insert(new.to_string(), profile);
        if self.default_profile == old {
            self.default_profile = new.to_string();
        }
        for entry in &mut self.profile_order {
            if entry == old {
                *entry = new.to_string();
            }
        }
        Ok(())
    }

    /// Replace the profile display order.
    #[cfg(test)]
    pub fn set_profile_order(&mut self, order: Vec<String>) {
        self.profile_order = order;
    }

    /// Return profile names respecting `profile_order`, then remaining
    /// profiles sorted alphabetically.
    pub fn ordered_profile_names(&self) -> Vec<String> {
        let mut result: Vec<String> = self
            .profile_order
            .iter()
            .filter(|n| self.profiles.contains_key(n.as_str()))
            .cloned()
            .collect();
        let ordered_set: std::collections::HashSet<&str> =
            result.iter().map(|s| s.as_str()).collect();
        let mut remaining: Vec<String> = self
            .profiles
            .keys()
            .filter(|k| !ordered_set.contains(k.as_str()))
            .cloned()
            .collect();
        remaining.sort();
        result.extend(remaining);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -----------------------------------------------------------------------
    // HexColor tests
    // -----------------------------------------------------------------------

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
    fn cursor_style_decscusr_params() {
        assert_eq!(CursorStyle::Block.decscusr_param(), 1);
        assert_eq!(CursorStyle::Bar.decscusr_param(), 5);
        assert_eq!(CursorStyle::Underline.decscusr_param(), 3);
        assert_eq!(CursorStyle::BlockHollow.decscusr_param(), 2);
    }

    // -----------------------------------------------------------------------
    // Config defaults (profile-aware)
    // -----------------------------------------------------------------------

    #[test]
    fn config_default_opacity_matches_renderer() {
        let cfg = Config::default();
        assert!((cfg.appearance.background_opacity - 0.92).abs() < f64::EPSILON);
    }

    #[test]
    fn config_default_keybindings_empty() {
        let cfg = Config::default();
        assert!(cfg.keybindings.is_empty());
    }

    #[test]
    fn config_default_has_no_profiles() {
        let cfg = Config::default();
        assert!(cfg.profiles.is_empty());
        assert!(cfg.profile_order.is_empty());
        assert_eq!(cfg.default_profile, "default");
    }

    #[test]
    fn profile_default_font_and_cursor() {
        let p = crate::profile::Profile::default();
        assert_eq!(p.font_family, "monospace");
        assert_eq!(p.font_size, 12.0);
        assert_eq!(p.cursor_style, CursorStyle::Bar);
        assert_eq!(p.scrollback_lines, DEFAULT_MAX_SCROLLBACK);
    }

    // -----------------------------------------------------------------------
    // Config::from_toml tests
    // -----------------------------------------------------------------------

    #[test]
    fn from_toml_empty_string_equals_default() {
        let (cfg, warnings) = Config::from_toml("");
        // Empty TOML synthesizes a "default" profile from builtins
        assert!(warnings.is_empty());
        assert_eq!(cfg.default_profile, "default");
        assert_eq!(cfg.appearance, Config::default().appearance);
        assert!(cfg.keybindings.is_empty());
        let def = cfg
            .profiles
            .get("default")
            .expect("synthesized default profile");
        assert_eq!(*def, crate::profile::Profile::default());
    }

    #[test]
    fn from_toml_invalid_syntax_returns_defaults() {
        let (cfg, warnings) = Config::from_toml("[broken");
        assert_eq!(cfg, Config::default());
        assert_eq!(warnings.len(), 1);
        assert!(matches!(&warnings[0], ConfigWarning::InvalidToml { .. }));
    }

    #[test]
    fn from_toml_font_override_seeds_default_profile() {
        let (cfg, _) = Config::from_toml(
            r#"
            [font]
            family = "Fira Code"
            size = 14.0
        "#,
        );
        let def = cfg
            .profiles
            .get("default")
            .expect("legacy font section should synthesize default profile");
        assert_eq!(def.font_family, "Fira Code");
        assert_eq!(def.font_size, 14.0);
    }

    #[test]
    fn from_toml_font_size_clamped_low() {
        let (cfg, _) = Config::from_toml("[font]\nsize = 1.0");
        let def = cfg.profiles.get("default").expect("default profile");
        assert_eq!(def.font_size, 4.0);
    }

    #[test]
    fn from_toml_font_size_clamped_high() {
        let (cfg, _) = Config::from_toml("[font]\nsize = 200.0");
        let def = cfg.profiles.get("default").expect("default profile");
        assert_eq!(def.font_size, 72.0);
    }

    #[test]
    fn from_toml_opacity_clamped() {
        let (cfg, _) = Config::from_toml("[colors]\nbackground_opacity = 1.5");
        assert_eq!(cfg.appearance.background_opacity, 1.0);
    }

    #[test]
    fn from_toml_scrollback_clamped() {
        let (cfg, _) = Config::from_toml("[terminal]\nscrollback_lines = 999999999");
        let def = cfg.profiles.get("default").expect("default profile");
        assert_eq!(def.scrollback_lines, 500_000);
    }

    #[test]
    fn from_toml_invalid_cursor_style_warns() {
        let (cfg, warnings) = Config::from_toml(
            r#"
            [terminal]
            cursor_style = "blinky"
        "#,
        );
        let def = cfg.profiles.get("default").expect("default profile");
        assert_eq!(def.cursor_style, CursorStyle::Bar);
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
        let def = cfg.profiles.get("default").expect("default profile");
        assert_eq!(def.font_family, "Fira Code");
        // Only deprecation warning for legacy [font] section
        assert!(warnings
            .iter()
            .all(|w| matches!(w, ConfigWarning::DeprecatedSection { .. })));
    }

    #[test]
    fn from_toml_wrong_type_uses_default() {
        let (cfg, _) = Config::from_toml(
            r#"
            [font]
            size = "not a number"
        "#,
        );
        let profile_defaults = crate::profile::Profile::default();
        let def = cfg.profiles.get("default").expect("default profile");
        assert_eq!(def.font_size, profile_defaults.font_size);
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
            [appearance]
            background_opacity = 0.5
        "#,
        );
        let profile_defaults = crate::profile::Profile::default();
        // Font section fell back to defaults because of the type error
        let def = cfg.profiles.get("default").expect("default profile");
        assert_eq!(def.font_size, profile_defaults.font_size);
        // But appearance section survived
        assert!((cfg.appearance.background_opacity - 0.5).abs() < f64::EPSILON);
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
        let profile_defaults = crate::profile::Profile::default();
        let def = cfg.profiles.get("default").expect("default profile");
        // family survived despite size being wrong type
        assert_eq!(def.font_family, "Fira Code");
        // size fell back to default
        assert_eq!(def.font_size, profile_defaults.font_size);
        // warning was emitted for the bad field
        assert!(warnings
            .iter()
            .any(|w| matches!(w, ConfigWarning::InvalidValue { key, .. } if key == "size")));
    }

    #[test]
    fn from_toml_renamed_action_binds_the_new_name_with_a_deprecation() {
        let (cfg, warnings) = Config::from_toml(
            r#"
            [keybindings]
            "ctrl+shift+m" = "session.toggle-zoom"
        "#,
        );
        assert_eq!(
            cfg.keybindings.get("ctrl+shift+m").map(String::as_str),
            Some("tab.toggle-maximize")
        );
        assert_eq!(warnings.len(), 1);
        assert!(!warnings[0].is_error(), "a rename never fails `check`");
        assert_eq!(
            warnings[0].to_string(),
            "[keybindings] ctrl+shift+m: \"session.toggle-zoom\" is deprecated, \
             use \"tab.toggle-maximize\""
        );
    }

    #[test]
    fn from_toml_every_renamed_action_binds_its_new_name_with_a_deprecation() {
        for &(old, new) in crate::keybinds::RENAMED_ACTIONS {
            let (cfg, warnings) =
                Config::from_toml(&format!("[keybindings]\n\"ctrl+shift+m\" = \"{old}\"\n"));
            assert_eq!(
                cfg.keybindings.get("ctrl+shift+m").map(String::as_str),
                Some(new),
                "{old}"
            );
            assert_eq!(
                warnings,
                vec![ConfigWarning::DeprecatedAction {
                    combo: "ctrl+shift+m".into(),
                    old: old.into(),
                    new: new.into(),
                }],
                "{old}"
            );
        }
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
        assert_eq!(
            cfg.keybindings.get("ctrl+shift+c").map(String::as_str),
            Some("terminal.copy")
        );
        assert!(!cfg.keybindings.contains_key("ctrl+shift+zzz"));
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
        let profile_defaults = crate::profile::Profile::default();
        let def = cfg.profiles.get("default").expect("default profile");
        // NaN is silently dropped (filtered by is_finite), falls back to default
        assert_eq!(def.font_size, profile_defaults.font_size);
    }

    #[test]
    fn from_toml_inf_opacity_clamped() {
        let (cfg, _) = Config::from_toml("[colors]\nbackground_opacity = inf");
        assert_eq!(cfg.appearance.background_opacity, 1.0);
    }

    #[test]
    fn from_toml_nan_opacity_uses_default_and_warns() {
        let (cfg, warnings) = Config::from_toml("[colors]\nbackground_opacity = nan");
        assert!((cfg.appearance.background_opacity - 0.92).abs() < f64::EPSILON);
        assert!(warnings.iter().any(|w| matches!(
            w,
            ConfigWarning::InvalidValue { section, key, .. }
                if (section == "colors" || section == "appearance")
                    && key == "background_opacity"
        )));
    }

    #[test]
    fn from_toml_negative_scrollback_warns() {
        let (cfg, warnings) = Config::from_toml("[terminal]\nscrollback_lines = -5");
        let profile_defaults = crate::profile::Profile::default();
        let def = cfg.profiles.get("default").expect("default profile");
        assert_eq!(def.scrollback_lines, profile_defaults.scrollback_lines);
        assert!(warnings.iter().any(
            |w| matches!(w, ConfigWarning::InvalidValue { key, .. } if key == "scrollback_lines")
        ));
    }

    #[test]
    fn from_toml_inf_font_size_clamped() {
        let (cfg, _) = Config::from_toml("[font]\nsize = inf");
        let def = cfg.profiles.get("default").expect("default profile");
        assert_eq!(def.font_size, 72.0);
    }

    #[test]
    fn from_toml_section_wrong_type_warns() {
        let (cfg, warnings) = Config::from_toml("font = 42");
        // With wrong section type, no legacy values are extracted --
        // synthesized default profile gets Profile::default() values.
        let def = cfg.profiles.get("default").expect("default profile");
        assert_eq!(
            def.font_family,
            crate::profile::Profile::default().font_family
        );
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
"##;
        let (cfg, warnings) = Config::from_toml(toml);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(cfg.default_profile, "dev");
        let dev = cfg.profiles.get("dev").expect("dev profile should exist");
        assert_eq!(dev.color_scheme, "dracula");
        assert_eq!(dev.shell, "/bin/zsh");
        assert_eq!(dev.icon.as_deref(), Some("code-symbolic"));
    }

    #[test]
    fn from_toml_ignores_a_leftover_auto_switch_table() {
        // Configs written before auto-switch was put aside may still carry
        // these tables; they must load cleanly and leave the profile intact.
        let toml = r##"
default_profile = "dev"

[profiles.dev]
color_scheme = "dracula"

[profiles.dev.auto_switch]
hostname = "prod-.*"
cwd = ".*/Projects/.*"
"##;
        let (cfg, warnings) = Config::from_toml(toml);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        let dev = cfg.profiles.get("dev").expect("dev profile should exist");
        assert_eq!(dev.color_scheme, "dracula");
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
        // Empty input synthesizes a "default" profile from builtins
        assert!(cfg.profiles.contains_key("default"));
        assert!(cfg.color_schemes.is_empty());
    }

    // -----------------------------------------------------------------------
    // Legacy migration tests
    // -----------------------------------------------------------------------

    #[test]
    fn legacy_font_section_seeds_default_profile() {
        let (cfg, _) = Config::from_toml(
            r#"
            [font]
            family = "JetBrains Mono"
            size = 16.0
        "#,
        );
        let def = cfg
            .profiles
            .get("default")
            .expect("legacy [font] should synthesize default profile");
        assert_eq!(def.font_family, "JetBrains Mono");
        assert_eq!(def.font_size, 16.0);
        // Other fields get Profile defaults
        assert_eq!(def.cursor_style, CursorStyle::Bar);
        assert_eq!(def.scrollback_lines, DEFAULT_MAX_SCROLLBACK);
    }

    #[test]
    fn legacy_terminal_section_seeds_default_profile() {
        let (cfg, _) = Config::from_toml(
            r#"
            [terminal]
            scrollback_lines = 50000
            cursor_style = "block"
        "#,
        );
        let def = cfg
            .profiles
            .get("default")
            .expect("legacy [terminal] should synthesize default profile");
        assert_eq!(def.scrollback_lines, 50_000);
        assert_eq!(def.cursor_style, CursorStyle::Block);
    }

    #[test]
    fn partial_profile_with_legacy_fallback() {
        let (cfg, _) = Config::from_toml(
            r#"
            [font]
            family = "Source Code Pro"

            [profiles.dev]
            color_scheme = "dracula"
        "#,
        );
        let dev = cfg.profiles.get("dev").expect("dev profile");
        // Profile inherits legacy font_family as fallback
        assert_eq!(dev.font_family, "Source Code Pro");
        // But gets Profile default for fields not in legacy
        assert_eq!(dev.cursor_style, CursorStyle::Bar);
    }

    #[test]
    fn profile_field_overrides_legacy() {
        let (cfg, _) = Config::from_toml(
            r#"
            [font]
            family = "Fira Code"
            size = 14.0

            [profiles.custom]
            color_scheme = "aci"
            font_family = "Hack"
            font_size = 18.0
        "#,
        );
        let custom = cfg.profiles.get("custom").expect("custom profile");
        // Profile's own values win over legacy
        assert_eq!(custom.font_family, "Hack");
        assert_eq!(custom.font_size, 18.0);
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

    #[test]
    fn diff_profile_font_change() {
        let a = Config::default();
        let mut b = a.clone();
        b.profiles.insert(
            "default".to_string(),
            crate::profile::Profile {
                font_size: 16.0,
                ..crate::profile::Profile::default()
            },
        );
        assert!(a.diff(&b).contains(ConfigChange::PROFILES));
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
    fn diff_profile_scrollback_change() {
        let a = Config::default();
        let mut b = a.clone();
        b.profiles.insert(
            "default".to_string(),
            crate::profile::Profile {
                scrollback_lines: 5000,
                ..crate::profile::Profile::default()
            },
        );
        assert!(a.diff(&b).contains(ConfigChange::PROFILES));
    }

    #[test]
    fn diff_profile_cursor_change() {
        let a = Config::default();
        let mut b = a.clone();
        b.profiles.insert(
            "default".to_string(),
            crate::profile::Profile {
                cursor_style: CursorStyle::Block,
                ..crate::profile::Profile::default()
            },
        );
        assert!(a.diff(&b).contains(ConfigChange::PROFILES));
    }

    #[test]
    fn diff_profile_shell_change() {
        let a = Config::default();
        let mut b = a.clone();
        b.profiles.insert(
            "default".to_string(),
            crate::profile::Profile {
                shell: "/bin/zsh".to_string(),
                ..crate::profile::Profile::default()
            },
        );
        assert!(a.diff(&b).contains(ConfigChange::PROFILES));
    }

    #[test]
    fn diff_appearance_change() {
        let a = Config::default();
        let mut b = a.clone();
        b.appearance.background_opacity = 0.5;
        let d = a.diff(&b);
        assert!(d.contains(ConfigChange::APPEARANCE));
        assert!(!d.contains(ConfigChange::KEYBINDINGS));
    }

    #[test]
    fn diff_multiple_changes() {
        let a = Config::default();
        let mut b = a.clone();
        b.profiles.insert(
            "default".to_string(),
            crate::profile::Profile {
                font_size: 16.0,
                ..crate::profile::Profile::default()
            },
        );
        b.appearance.background_opacity = 0.5;
        let d = a.diff(&b);
        assert!(d.contains(ConfigChange::PROFILES));
        assert!(d.contains(ConfigChange::APPEARANCE));
        assert!(!d.contains(ConfigChange::KEYBINDINGS));
    }

    #[test]
    fn diff_is_symmetric() {
        let a = Config::default();
        let mut b = a.clone();
        b.profiles.insert(
            "default".to_string(),
            crate::profile::Profile {
                font_size: 16.0,
                ..crate::profile::Profile::default()
            },
        );
        assert_eq!(a.diff(&b), b.diff(&a));
    }

    // -----------------------------------------------------------------------
    // Profile CRUD tests
    // -----------------------------------------------------------------------

    #[test]
    fn add_profile_success() {
        let mut cfg = Config::default();
        let p = crate::profile::Profile::default();
        assert!(cfg.add_profile("server".to_string(), p).is_ok());
        assert!(cfg.profiles.contains_key("server"));
        assert!(cfg.profile_order.contains(&"server".to_string()));
    }

    #[test]
    fn add_profile_duplicate_fails() {
        let mut cfg = Config::default();
        let p = crate::profile::Profile::default();
        cfg.add_profile("server".to_string(), p.clone()).unwrap();
        assert!(cfg.add_profile("server".to_string(), p).is_err());
    }

    #[test]
    fn add_profile_empty_name_fails() {
        let mut cfg = Config::default();
        assert!(cfg
            .add_profile(String::new(), crate::profile::Profile::default())
            .is_err());
    }

    #[test]
    fn clone_profile_creates_copy() {
        let mut cfg = Config::default();
        let p = crate::profile::Profile {
            font_size: 20.0,
            ..Default::default()
        };
        cfg.add_profile("source".to_string(), p).unwrap();
        let new_name = cfg.clone_profile("source").unwrap();
        assert!(cfg.profiles.contains_key(&new_name));
        assert_eq!(cfg.profiles[&new_name].font_size, 20.0);
        assert_ne!(new_name, "source");
    }

    #[test]
    fn clone_nonexistent_profile_fails() {
        let mut cfg = Config::default();
        assert!(cfg.clone_profile("nonexistent").is_err());
    }

    #[test]
    fn delete_default_profile_fails() {
        let mut cfg = Config::default();
        let p = crate::profile::Profile::default();
        cfg.add_profile("default".to_string(), p).unwrap();
        cfg.set_default_profile("default").unwrap();
        assert!(cfg.delete_profile("default").is_err());
    }

    #[test]
    fn delete_profile_removes_from_order() {
        let mut cfg = Config::default();
        cfg.add_profile("a".to_string(), crate::profile::Profile::default())
            .unwrap();
        cfg.add_profile("b".to_string(), crate::profile::Profile::default())
            .unwrap();
        cfg.set_default_profile("a").unwrap();
        cfg.delete_profile("b").unwrap();
        assert!(!cfg.profiles.contains_key("b"));
        assert!(!cfg.profile_order.contains(&"b".to_string()));
    }

    #[test]
    fn rename_profile_updates_default_and_order() {
        let mut cfg = Config::default();
        cfg.add_profile("old".to_string(), crate::profile::Profile::default())
            .unwrap();
        cfg.set_default_profile("old").unwrap();
        cfg.rename_profile_config("old", "new").unwrap();
        assert!(!cfg.profiles.contains_key("old"));
        assert!(cfg.profiles.contains_key("new"));
        assert_eq!(cfg.default_profile, "new");
        assert!(cfg.profile_order.contains(&"new".to_string()));
        assert!(!cfg.profile_order.contains(&"old".to_string()));
    }

    #[test]
    fn rename_to_same_name_is_noop() {
        let mut cfg = Config::default();
        cfg.add_profile("keep".to_string(), crate::profile::Profile::default())
            .unwrap();
        assert!(cfg.rename_profile_config("keep", "keep").is_ok());
    }

    #[test]
    fn rename_to_existing_name_fails() {
        let mut cfg = Config::default();
        cfg.add_profile("a".to_string(), crate::profile::Profile::default())
            .unwrap();
        cfg.add_profile("b".to_string(), crate::profile::Profile::default())
            .unwrap();
        assert!(cfg.rename_profile_config("a", "b").is_err());
    }

    #[test]
    fn set_default_profile_nonexistent_fails() {
        let mut cfg = Config::default();
        assert!(cfg.set_default_profile("nonexistent").is_err());
    }

    #[test]
    fn ordered_profile_names_respects_order() {
        let mut cfg = Config::default();
        cfg.add_profile("charlie".to_string(), crate::profile::Profile::default())
            .unwrap();
        cfg.add_profile("alpha".to_string(), crate::profile::Profile::default())
            .unwrap();
        cfg.add_profile("bravo".to_string(), crate::profile::Profile::default())
            .unwrap();
        // profile_order reflects insertion order: charlie, alpha, bravo
        let names = cfg.ordered_profile_names();
        assert_eq!(names, vec!["charlie", "alpha", "bravo"]);
    }

    #[test]
    fn ordered_profile_names_appends_unordered_sorted() {
        let mut cfg = Config::default();
        cfg.profiles
            .insert("zulu".to_string(), crate::profile::Profile::default());
        cfg.profiles
            .insert("alpha".to_string(), crate::profile::Profile::default());
        cfg.set_profile_order(vec!["zulu".to_string()]);
        let names = cfg.ordered_profile_names();
        // zulu first (in order), then alpha (sorted remainder)
        assert_eq!(names, vec!["zulu", "alpha"]);
    }

    #[test]
    fn unique_profile_name_appends_counter() {
        let mut cfg = Config::default();
        cfg.add_profile("base".to_string(), crate::profile::Profile::default())
            .unwrap();
        let name = cfg.unique_profile_name("base");
        assert_eq!(name, "base 2");
        cfg.add_profile(name, crate::profile::Profile::default())
            .unwrap();
        assert_eq!(cfg.unique_profile_name("base"), "base 3");
    }

    #[test]
    fn unique_profile_name_returns_base_if_free() {
        let cfg = Config::default();
        assert_eq!(cfg.unique_profile_name("fresh"), "fresh");
    }

    // -----------------------------------------------------------------------
    // Unfocused text appearance tests
    // -----------------------------------------------------------------------

    #[test]
    fn parse_unfocused_text_appearance() {
        let toml = r#"
[appearance]
unfocused_text_transparency = 0.4
unfocused_text_desaturation = 0.8
"#;
        let (config, warnings) = Config::from_toml(toml);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert!((config.appearance.unfocused_text_transparency - 0.4).abs() < f64::EPSILON);
        assert!((config.appearance.unfocused_text_desaturation - 0.8).abs() < f64::EPSILON);
    }

    #[test]
    fn unfocused_text_defaults() {
        let config = Config::default();
        assert!((config.appearance.unfocused_text_transparency - 0.2).abs() < f64::EPSILON);
        assert!((config.appearance.unfocused_text_desaturation - 0.1).abs() < f64::EPSILON);
    }

    #[test]
    fn unfocused_text_clamped() {
        let toml = r#"
[appearance]
unfocused_text_transparency = 1.5
unfocused_text_desaturation = -0.3
"#;
        let (config, _warnings) = Config::from_toml(toml);
        assert!((config.appearance.unfocused_text_transparency - 1.0).abs() < f64::EPSILON);
        assert!(config.appearance.unfocused_text_desaturation.abs() < f64::EPSILON);
    }

    #[test]
    fn diff_unfocused_text_change() {
        let a = Config::default();
        let mut b = a.clone();
        b.appearance.unfocused_text_transparency = 0.5;
        assert!(a.diff(&b).contains(ConfigChange::APPEARANCE));
    }

    // -----------------------------------------------------------------------
    // Profile roundtrip via TOML
    // -----------------------------------------------------------------------

    #[test]
    fn fresh_install_profile_roundtrip() {
        let mut cfg = Config::default();
        assert!(cfg.profiles.is_empty());

        let default = crate::profile::Profile::default();
        let name = cfg.unique_profile_name("Profile");
        cfg.add_profile(name.clone(), default).unwrap();

        assert_eq!(cfg.default_profile, name, "first profile becomes default");

        let toml_str = Config::write_profiles_to_toml(
            "",
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        );
        let (parsed, warnings) = Config::from_toml(&toml_str);
        assert!(warnings.is_empty(), "clean roundtrip: {warnings:?}");
        assert!(parsed.profiles.contains_key(&name));
        assert_eq!(parsed.default_profile, name);
        assert_eq!(
            parsed.profiles.get(&name).unwrap().color_scheme,
            crate::color_scheme::DEFAULT_SCHEME
        );
    }

    #[test]
    fn profile_order_roundtrip_toml() {
        let mut cfg = Config {
            default_profile: "alpha".to_string(),
            ..Default::default()
        };
        cfg.add_profile(
            "bravo".to_string(),
            crate::profile::Profile {
                color_scheme: "dracula".to_string(),
                ..crate::profile::Profile::default()
            },
        )
        .unwrap();
        cfg.add_profile(
            "alpha".to_string(),
            crate::profile::Profile {
                color_scheme: "nord".to_string(),
                ..crate::profile::Profile::default()
            },
        )
        .unwrap();
        cfg.set_profile_order(vec!["bravo".to_string(), "alpha".to_string()]);

        let toml_str = Config::write_profiles_to_toml(
            "",
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        );

        let (cfg2, warnings) = Config::from_toml(&toml_str);
        assert!(warnings.is_empty(), "roundtrip warnings: {warnings:?}");
        assert_eq!(cfg2.profile_order, vec!["bravo", "alpha"]);
        assert_eq!(cfg2.profiles.get("bravo").unwrap().color_scheme, "dracula");
        assert_eq!(cfg2.profiles.get("alpha").unwrap().color_scheme, "nord");
    }

    #[test]
    fn profile_names_with_spaces_roundtrip() {
        let mut cfg = Config::default();
        cfg.add_profile("My Profile".to_string(), crate::profile::Profile::default())
            .unwrap();
        cfg.default_profile = "My Profile".to_string();
        cfg.add_profile(
            "Profile 2".to_string(),
            crate::profile::Profile {
                color_scheme: "nord".to_string(),
                ..crate::profile::Profile::default()
            },
        )
        .unwrap();

        let toml_str = Config::write_profiles_to_toml(
            "",
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        );
        let (parsed, warnings) = Config::from_toml(&toml_str);
        assert!(warnings.is_empty(), "roundtrip warnings: {warnings:?}");
        assert!(parsed.profiles.contains_key("My Profile"));
        assert_eq!(
            parsed.profiles.get("Profile 2").unwrap().color_scheme,
            "nord"
        );
    }

    #[test]
    fn top_level_keys_stay_top_level_when_a_table_ends_the_file() {
        let mut cfg = Config::default();
        for name in ["alpha", "dev"] {
            cfg.add_profile(name.to_string(), crate::profile::Profile::default())
                .unwrap();
        }
        cfg.set_default_profile("dev").unwrap();
        let text = Config::write_profiles_to_toml(
            "[appearance]\ncontext_border = false\n",
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        );
        let (parsed, warnings) = Config::from_toml(&text);
        assert!(warnings.is_empty(), "{warnings:?}\n{text}");
        assert_eq!(parsed.default_profile, "dev", "{text}");
        assert!(!parsed.appearance.context_border, "the table is kept");
    }

    // -----------------------------------------------------------------------
    // Notification settings
    // -----------------------------------------------------------------------

    use crate::notify::{BellSettings, NotificationSettings, SoundChoice, SoundUse};

    #[test]
    fn from_toml_parses_profile_notifications() {
        let (cfg, warnings) = Config::from_toml(
            r#"
            default_profile = "dev"
            [profiles.dev]
            color_scheme = "nord"
            [profiles.dev.notifications]
            desktop = false
            progress = false
            sound = "theme:complete"
            [profiles.dev.notifications.bell]
            sound = "/srv/u/bell.wav"
            flash = true
            indicator = false
            "#,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            cfg.profiles["dev"].notifications,
            NotificationSettings {
                bell: BellSettings {
                    sound: SoundChoice::File("/srv/u/bell.wav".into()),
                    flash: true,
                    indicator: false,
                },
                desktop: false,
                progress: false,
                sound: SoundChoice::Theme("complete".into()),
            }
        );
    }

    #[test]
    fn an_old_bell_mode_string_falls_back_to_the_defaults_with_a_warning() {
        for old in ["system", "visual", "none"] {
            let (cfg, warnings) =
                Config::from_toml(&format!("[profiles.dev.notifications]\nbell = \"{old}\""));
            assert_eq!(
                cfg.profiles["dev"].notifications.bell,
                BellSettings::default()
            );
            assert!(
                warnings.iter().any(|w| matches!(w,
                    ConfigWarning::InvalidValue { section, key, message }
                        if section == "profiles.dev.notifications"
                            && key == "bell"
                            && message.contains("no longer supported"))),
                "{old}: {warnings:?}"
            );
        }
    }

    #[test]
    fn notifications_default_when_absent() {
        let (cfg, _) = Config::from_toml("[profiles.dev]\ncolor_scheme = \"nord\"");
        assert_eq!(
            cfg.profiles["dev"].notifications,
            NotificationSettings::default()
        );
        let (cfg, _) = Config::from_toml("");
        assert_eq!(
            cfg.profiles["default"].notifications,
            NotificationSettings::default()
        );
    }

    #[test]
    fn invalid_notification_values_warn_and_default() {
        let (cfg, warnings) = Config::from_toml(
            "[profiles.dev.notifications]\nsound = \"desktop-bell\"\ndesktop = \"yes\"\n\
             [profiles.dev.notifications.bell]\nsound = \"theme:../x\"\nflash = \"yes\"\nindicator = false",
        );
        let n = &cfg.profiles["dev"].notifications;
        assert_eq!(n.sound, SoundUse::Notification.default_choice());
        assert!(n.desktop);
        assert_eq!(
            n.bell,
            BellSettings {
                indicator: false,
                ..Default::default()
            }
        );
        let warned = |sec: &str, k: &str| {
            warnings.iter().any(|w| {
                matches!(w,
                ConfigWarning::InvalidValue { section, key, .. } if section == sec && key == k)
            })
        };
        for (sec, key) in [
            ("profiles.dev.notifications", "sound"),
            ("profiles.dev.notifications", "desktop"),
            ("profiles.dev.notifications.bell", "sound"),
            ("profiles.dev.notifications.bell", "flash"),
        ] {
            assert!(warned(sec, key), "{sec}.{key}: {warnings:?}");
        }
        let (_, warnings) = Config::from_toml("[profiles.dev.notifications]\nbell = 3");
        assert!(warnings.iter().any(|w| matches!(w,
            ConfigWarning::InvalidValue { section, key, .. }
                if section == "profiles.dev.notifications" && key == "bell")));
        let (_, warnings) = Config::from_toml("[profiles.dev]\nnotifications = 3");
        assert!(warnings.iter().any(|w| matches!(w,
            ConfigWarning::InvalidValue { section, .. } if section == "profiles.dev.notifications")));
    }

    #[test]
    fn notifications_round_trip_through_the_writer() {
        let mut cfg = Config::default();
        let quiet = crate::profile::Profile {
            notifications: NotificationSettings {
                bell: BellSettings {
                    sound: SoundChoice::None,
                    flash: true,
                    indicator: false,
                },
                progress: false,
                ..Default::default()
            },
            ..crate::profile::Profile::default()
        };
        let bell_only = crate::profile::Profile {
            notifications: NotificationSettings {
                bell: BellSettings {
                    sound: SoundChoice::Theme("bell".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
            ..crate::profile::Profile::default()
        };
        cfg.add_profile("Quiet One".to_string(), quiet).unwrap();
        cfg.add_profile("bell only".to_string(), bell_only).unwrap();
        cfg.add_profile("plain".to_string(), crate::profile::Profile::default())
            .unwrap();
        let toml_str = Config::write_profiles_to_toml(
            "",
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        );
        for needle in [
            "[profiles.\"Quiet One\".notifications]",
            "[profiles.\"Quiet One\".notifications.bell]",
            "[profiles.\"bell only\".notifications.bell]",
            "sound = \"none\"",
            "flash = true",
            "indicator = false",
            "sound = \"theme:bell\"",
        ] {
            assert!(toml_str.contains(needle), "{needle}\n{toml_str}");
        }
        assert!(!toml_str.contains("desktop ="), "defaults are not written");
        assert_eq!(
            toml_str.matches(".notifications]").count(),
            1,
            "only a non-bell change writes the notifications table"
        );
        let (parsed, warnings) = Config::from_toml(&toml_str);
        assert!(warnings.is_empty(), "{warnings:?}\n{toml_str}");
        for name in ["Quiet One", "bell only", "plain"] {
            assert_eq!(
                parsed.profiles[name].notifications, cfg.profiles[name].notifications,
                "{name}"
            );
        }
    }

    #[test]
    fn notification_sound_parses_each_spelling() {
        let parse = |raw: &str| {
            let (cfg, warnings) = Config::from_toml(&format!(
                "default_profile = \"dev\"\n[profiles.dev.notifications]\nsound = '{raw}'"
            ));
            (cfg.profiles["dev"].notifications.sound.clone(), warnings)
        };
        assert_eq!(parse("none"), (SoundChoice::None, vec![]));
        assert_eq!(
            parse("theme:complete"),
            (SoundChoice::Theme("complete".into()), vec![])
        );
        assert_eq!(
            parse("/srv/u/ding.OGA"),
            (SoundChoice::File("/srv/u/ding.OGA".into()), vec![])
        );
        for bad in [
            "system",
            "desktop-bell",
            "theme:../x",
            "ding.ogg",
            "~/ding.ogg",
            "",
        ] {
            let (sound, warnings) = parse(bad);
            assert_eq!(sound, SoundUse::Notification.default_choice(), "{bad:?}");
            assert!(
                warnings.iter().any(|w| matches!(w,
                    ConfigWarning::InvalidValue { section, key, .. }
                        if section == "profiles.dev.notifications" && key == "sound")),
                "{bad:?}: {warnings:?}"
            );
        }
    }

    #[test]
    fn notification_sound_round_trips_through_the_writer() {
        for sound in [
            SoundChoice::None,
            SoundChoice::Theme("complete".into()),
            SoundChoice::File("/srv/u/My \"Sounds\"/ding\\1.wav".into()),
        ] {
            let mut cfg = Config::default();
            let profile = crate::profile::Profile {
                notifications: NotificationSettings {
                    sound: sound.clone(),
                    ..Default::default()
                },
                ..Default::default()
            };
            cfg.add_profile("p".to_string(), profile).unwrap();
            let text = Config::write_profiles_to_toml(
                "",
                &cfg.default_profile,
                &cfg.profile_order,
                &cfg.profiles,
            );
            let (parsed, warnings) = Config::from_toml(&text);
            assert!(warnings.is_empty(), "{warnings:?}\n{text}");
            assert_eq!(parsed.profiles["p"].notifications.sound, sound, "{text}");
        }
        let defaults = Config::default();
        let text = Config::write_profiles_to_toml(
            "",
            &defaults.default_profile,
            &defaults.profile_order,
            &defaults.profiles,
        );
        assert!(
            !text.contains("sound ="),
            "the message sound is the default and is not written"
        );
    }

    #[test]
    fn a_hand_written_sound_survives_a_config_write() {
        let (cfg, _) =
            Config::from_toml("[profiles.dev.notifications]\nsound = \"/srv/u/ding.ogg\"");
        let text = Config::write_profiles_to_toml(
            "[profiles.dev.notifications]\nsound = \"/srv/u/ding.ogg\"\n",
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        );
        assert!(text.contains("sound = \"/srv/u/ding.ogg\""), "{text}");
    }

    #[test]
    fn a_notification_edit_sets_only_the_notifications_flag() {
        let a = Config::from_toml("[profiles.default]\ncolor_scheme = \"nord\"").0;
        let mut b = Config::from_toml("[profiles.default]\ncolor_scheme = \"nord\"").0;
        b.profiles.get_mut("default").unwrap().notifications.desktop = false;
        let d = a.diff(&b);
        assert!(d.contains(ConfigChange::NOTIFICATIONS));
        assert!(
            !d.contains(ConfigChange::PROFILES),
            "no recolour for a notification switch"
        );
    }

    #[test]
    fn a_profile_edit_does_not_set_the_notifications_flag() {
        let a = Config::from_toml("[profiles.default]\ncolor_scheme = \"nord\"").0;
        let b = Config::from_toml("[profiles.default]\ncolor_scheme = \"dracula\"").0;
        let d = a.diff(&b);
        assert!(d.contains(ConfigChange::PROFILES));
        assert!(!d.contains(ConfigChange::NOTIFICATIONS));
    }

    // -----------------------------------------------------------------------
    // Global notification settings
    // -----------------------------------------------------------------------

    use crate::notify::{GlobalNotificationSettings, Routing, ToastPosition};

    #[test]
    fn global_notifications_parse_and_default() {
        let (cfg, warnings) = Config::from_toml(
            "[notifications]\ntoast_position = \"bottom-center\"\nrouting = \"system-only\"",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            cfg.notifications,
            GlobalNotificationSettings {
                toast_position: ToastPosition::BottomCenter,
                routing: Routing::SystemOnly,
            }
        );
        assert_eq!(Config::from_toml("").0.notifications, Default::default());
    }

    #[test]
    fn invalid_global_notification_values_warn_and_default() {
        let warned = |warnings: &[ConfigWarning], key: &str| {
            warnings.iter().any(|w| {
                matches!(w,
                ConfigWarning::InvalidValue { section, key: k, .. }
                    if section == "notifications" && k == key)
            })
        };
        for (key, raw) in [
            ("toast_position", "top_right"),
            ("toast_position", "Top-Right"),
            ("toast_position", "left"),
            ("routing", "auto"),
            ("routing", "System-Only"),
            ("routing", ""),
        ] {
            let (cfg, warnings) = Config::from_toml(&format!("[notifications]\n{key} = '{raw}'"));
            assert_eq!(cfg.notifications, Default::default(), "{key} = {raw:?}");
            assert!(warned(&warnings, key), "{key} = {raw:?}: {warnings:?}");
        }
        let (cfg, warnings) = Config::from_toml("[notifications]\nrouting = 3");
        assert_eq!(cfg.notifications.routing, Routing::Automatic);
        assert!(warned(&warnings, "routing"), "{warnings:?}");
        let (_, warnings) = Config::from_toml("notifications = 3");
        assert!(warnings.iter().any(|w| matches!(w,
            ConfigWarning::InvalidValue { section, .. } if section == "notifications")));
    }

    #[test]
    fn a_profile_notifications_table_is_not_the_global_one() {
        let (cfg, warnings) = Config::from_toml(
            "default_profile = \"dev\"\n[profiles.dev.notifications]\ndesktop = false\n",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(cfg.notifications, Default::default());
        assert!(!cfg.profiles["dev"].notifications.desktop);
    }

    #[test]
    fn global_notifications_round_trip_through_the_writer() {
        let existing =
            "# mine\ndefault_profile = \"dev\"\n[appearance]\ncontext_border = false\n\n\
                        [notifications]\nrouting = \"automatic\"\n\n\
                        [profiles.dev.notifications]\ndesktop = false\n";
        for toast_position in ToastPosition::ALL {
            for routing in Routing::ALL {
                let settings = GlobalNotificationSettings {
                    toast_position,
                    routing,
                };
                let text = Config::write_notifications_to_toml(existing, &settings);
                let (parsed, warnings) = Config::from_toml(&text);
                assert!(warnings.is_empty(), "{warnings:?}\n{text}");
                assert_eq!(parsed.notifications, settings, "{text}");
                assert!(!parsed.appearance.context_border, "other tables are kept");
                assert!(
                    !parsed.profiles["dev"].notifications.desktop,
                    "a profile's table is not the global one"
                );
                assert!(text.contains("# mine"));
                assert!(text.matches("[notifications]").count() <= 1, "{text}");
                assert_eq!(
                    Config::write_notifications_to_toml(&text, &settings),
                    text,
                    "idempotent"
                );
            }
        }
        let text = Config::write_notifications_to_toml(existing, &Default::default());
        assert!(
            !text.contains("[notifications]"),
            "defaults write no table: {text}"
        );
        assert!(text.contains("[profiles.dev.notifications]"));
    }

    #[test]
    fn the_profile_and_notification_writers_keep_each_others_output() {
        let mut cfg = Config::default();
        cfg.add_profile("dev".to_string(), crate::profile::Profile::default())
            .unwrap();
        cfg.notifications.routing = Routing::SystemOnly;
        let write = |existing: &str| {
            Config::write_notifications_to_toml(
                &Config::write_profiles_to_toml(
                    existing,
                    &cfg.default_profile,
                    &cfg.profile_order,
                    &cfg.profiles,
                ),
                &cfg.notifications,
            )
        };
        let once = write("");
        let twice = write(&once);
        for text in [&once, &twice] {
            let (parsed, warnings) = Config::from_toml(text);
            assert!(warnings.is_empty(), "{warnings:?}\n{text}");
            assert_eq!(parsed.default_profile, "dev", "{text}");
            assert_eq!(parsed.notifications, cfg.notifications, "{text}");
        }
        assert_eq!(once, twice, "a second save changes nothing");
    }

    #[test]
    fn a_global_notification_edit_sets_only_its_flag() {
        let a = Config::default();
        let mut b = a.clone();
        b.notifications.toast_position = ToastPosition::BottomCenter;
        assert_eq!(a.diff(&b), ConfigChange::NOTIFICATIONS_GLOBAL);
        b.notifications.routing = Routing::PreferInWindow;
        assert_eq!(a.diff(&b), ConfigChange::NOTIFICATIONS_GLOBAL);
    }

    #[test]
    fn appearance_round_trips_through_its_writer() {
        let existing = "# mine\n[appearance]\ncontext_border = true\nbackground_opacity = 0.5\n\n\
                        [future]\nkey = 1\n\n[profiles.dev]\ncolor_scheme = \"nord\"\n";
        let edited = AppearanceConfig {
            context_border: false,
            background_opacity: 0.73,
            unfocused_text_transparency: 0.35,
            unfocused_text_desaturation: 1.0,
        };
        let text = Config::write_appearance_to_toml(existing, &edited);
        let (parsed, _) = Config::from_toml(&text);
        assert_eq!(parsed.appearance, edited, "{text}");
        assert!(
            text.contains("# mine") && text.contains("[future]"),
            "{text}"
        );
        assert_eq!(parsed.profiles["dev"].color_scheme, "nord", "{text}");
        assert_eq!(text.matches("[appearance]").count(), 1, "{text}");
        assert_eq!(
            Config::write_appearance_to_toml(&text, &edited),
            text,
            "idempotent"
        );
        let text = Config::write_appearance_to_toml(existing, &AppearanceConfig::default());
        assert!(
            !text.contains("[appearance]"),
            "defaults write no table: {text}"
        );
        assert_eq!(
            Config::from_toml(&text).0.appearance,
            AppearanceConfig::default()
        );
    }

    #[test]
    fn a_save_moves_the_legacy_appearance_tint_into_every_profile() {
        // The app saves profiles, notifications and appearance in one pass;
        // the appearance writer drops the legacy key only because the
        // profile writer has already stored it per profile.
        for existing in [
            "[appearance]\ncontext_tint = 0.4\n",
            "[appearance]\ncontext_tint = 0.4\n\n[profiles.dev]\ncolor_scheme = \"nord\"\n\n\
             [profiles.ops]\ncolor_scheme = \"nord\"\ncontext_tint = 0.9\n",
        ] {
            let (cfg, _) = Config::from_toml(existing);
            let text = Config::write_appearance_to_toml(
                &Config::write_notifications_to_toml(
                    &Config::write_profiles_to_toml(
                        existing,
                        &cfg.default_profile,
                        &cfg.profile_order,
                        &cfg.profiles,
                    ),
                    &cfg.notifications,
                ),
                &cfg.appearance,
            );
            assert!(!text.contains("[appearance]"), "{text}");
            let (saved, _) = Config::from_toml(&text);
            assert_eq!(saved.profiles.len(), cfg.profiles.len(), "{text}");
            for (name, profile) in &cfg.profiles {
                assert_eq!(
                    saved.profiles[name].context_tint, profile.context_tint,
                    "{name}: {text}"
                );
            }
        }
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
        fn diff_self_is_empty(opacity in 0.0f64..=1.0) {
            let mut cfg = Config::default();
            cfg.appearance.background_opacity = opacity;
            prop_assert_eq!(cfg.diff(&cfg), ConfigChange::empty());
        }

        #[test]
        fn diff_is_symmetric(opacity_a in 0.0f64..=1.0, opacity_b in 0.0f64..=1.0) {
            let mut a = Config::default();
            let mut b = Config::default();
            a.appearance.background_opacity = opacity_a;
            b.appearance.background_opacity = opacity_b;
            prop_assert_eq!(a.diff(&b), b.diff(&a));
        }
    }
}
