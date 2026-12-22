//! TOML configuration model for Tililix.
//!
//! Pure parsing, validation, and diffing — no I/O, no GTK.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use tililix_i18n::{gettext_f, gettext_in, gettext_in_f, Lang};

use crate::text::{escape_for_display, EscapeMode};

use crate::profile::{
    FeatureTag, ShaderAnimation, ShaderPath, MAX_FONT_FEATURES, MAX_FONT_SIZE, MAX_FONT_WEIGHT,
    MAX_SHADERS, MIN_FONT_SIZE, MIN_FONT_WEIGHT,
};

/// Default maximum scrollback lines.
pub const DEFAULT_MAX_SCROLLBACK: usize = 100_000;

/// Default context tint strength for profiles.
pub const DEFAULT_CONTEXT_TINT: f32 = 0.60;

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

/// Appearance settings that apply globally (not per-profile).
#[derive(Debug, Clone, PartialEq)]
pub struct AppearanceConfig {
    /// Whether to draw a colored border around panes based on context.
    pub context_border: bool,
    /// Background opacity in `[0.0, 1.0]`.
    pub background_opacity: f64,
    /// Ask the compositor to blur what shows through a translucent window.
    /// Ignored at full opacity, and a no-op off Wayland or where the
    /// compositor lacks `ext-background-effect-v1` blur.
    pub background_blur: bool,
    /// Text transparency for unfocused panes in `[0.0, 1.0]` (0.0 = fully opaque).
    pub unfocused_text_transparency: f64,
    /// Desaturation strength for unfocused panes in `[0.0, 1.0]` (0.0 = full color).
    pub unfocused_text_desaturation: f64,
    /// Briefly show a pane's columns and rows (and zoom) when they change.
    pub size_hint: bool,
    /// Briefly show a "Copied to clipboard" toast in the window a copy came from.
    pub copy_toast: bool,
    /// Show the target of the OSC 8 link under the pointer in a corner pill.
    pub link_target: bool,
}

impl Default for AppearanceConfig {
    /// Returns the default appearance configuration.
    fn default() -> Self {
        Self {
            context_border: true,
            background_opacity: 0.90,
            background_blur: true,
            unfocused_text_transparency: 0.2,
            unfocused_text_desaturation: 0.1,
            size_hint: true,
            copy_toast: true,
            link_target: true,
        }
    }
}

/// `[behavior]`: how the application acts, for every profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BehaviorConfig {
    /// Ask before closing a pane, tab or window whose shell is running a
    /// command (Tilix's `prompt-on-close-process`).
    pub prompt_on_close_process: bool,
    /// Ask before closing a window that holds two tabs or more, even with
    /// nothing running (Tilix's `prompt-on-close`).
    pub prompt_on_close_multiple_tabs: bool,
    /// Ctrl+Tab switches tabs in recently used order; off keeps tab-bar
    /// order. Read when the shortcut runs, so a change needs no re-apply.
    pub cycle_tabs_by_recent_use: bool,
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            prompt_on_close_process: true,
            prompt_on_close_multiple_tabs: true,
            cycle_tabs_by_recent_use: true,
        }
    }
}

/// Complete application configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Global appearance settings (border, opacity).
    pub appearance: AppearanceConfig,
    /// `[behavior]`: global behaviour switches.
    pub behavior: BehaviorConfig,
    /// `[notifications]`: toast placement and routing, shared by every profile.
    pub notifications: crate::notify::GlobalNotificationSettings,
    /// `[clipboard]`: what programs may do with the clipboard, for every profile.
    pub clipboard: crate::clipboard::ClipboardConfig,
    /// Keybinding overrides (combo string → action name).
    pub keybindings: HashMap<String, String>,
    /// Default profile name for new terminals.
    pub default_profile: String,
    /// Display order for profiles in UI.
    pub profile_order: Vec<String>,
    /// Named profiles owning all per-terminal settings.
    pub profiles: HashMap<String, crate::profile::Profile>,
}

impl Default for Config {
    /// Returns the default application configuration.
    ///
    /// All sub-configs use their own defaults. Keybindings map starts empty.
    fn default() -> Self {
        Self {
            appearance: AppearanceConfig::default(),
            behavior: BehaviorConfig::default(),
            notifications: Default::default(),
            clipboard: Default::default(),
            keybindings: HashMap::new(),
            default_profile: "default".to_string(),
            profile_order: Vec::new(),
            profiles: HashMap::new(),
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
    /// A value out of range was clamped and the config still applies; `check` reports it but
    /// passes.
    ReplacedValue {
        /// TOML section (e.g. "profiles.dev").
        section: String,
        /// Field key within the section.
        key: String,
        /// The value given and the value used.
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
            }
            | ConfigWarning::ReplacedValue {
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
    /// Whether `check` fails on this warning: everything but a deprecation notice or a
    /// clamped value.
    pub fn is_error(&self) -> bool {
        !matches!(
            self,
            ConfigWarning::DeprecatedSection { .. }
                | ConfigWarning::DeprecatedAction { .. }
                | ConfigWarning::ReplacedValue { .. }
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

/// A font weight key: an integer, clamped to 100–1000 with a `ReplacedValue` warning (not an
/// error) when it had to be; any other type is an `InvalidValue` and reads as unset.
fn extract_font_weight(
    section_table: &toml::Table,
    section: &str,
    key: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> Option<u16> {
    let value = section_table.get(key)?;
    let Some(raw) = value.as_integer() else {
        warnings.push(ConfigWarning::InvalidValue {
            section: section.to_string(),
            key: key.to_string(),
            message: format!("expected an integer weight, got {}", toml_type_name(value)),
        });
        return None;
    };
    let weight = raw.clamp(i64::from(MIN_FONT_WEIGHT), i64::from(MAX_FONT_WEIGHT));
    if weight != raw {
        warnings.push(ConfigWarning::ReplacedValue {
            section: section.to_string(),
            key: key.to_string(),
            message: format!(
                "{raw} is outside {MIN_FONT_WEIGHT}–{MAX_FONT_WEIGHT}, using {weight}"
            ),
        });
    }
    u16::try_from(weight).ok()
}

/// A font size key in points: a number clamped to `MIN_FONT_SIZE`–`MAX_FONT_SIZE` with a
/// `ReplacedValue` warning when it had to be (infinity included); NaN or any other type is an
/// `InvalidValue` and reads as unset.
fn extract_font_size(
    section_table: &toml::Table,
    section: &str,
    key: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> Option<f64> {
    let raw = extract_f64(section_table, section, key, warnings)?;
    if raw.is_nan() {
        warnings.push(ConfigWarning::InvalidValue {
            section: section.to_string(),
            key: key.to_string(),
            message: "expected a number, got nan".to_string(),
        });
        return None;
    }
    let size = raw.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
    if size != raw {
        warnings.push(ConfigWarning::ReplacedValue {
            section: section.to_string(),
            key: key.to_string(),
            message: format!("{raw} is outside {MIN_FONT_SIZE}–{MAX_FONT_SIZE}, using {size}"),
        });
    }
    Some(size)
}

/// `family` unless it holds a NUL, which no font name has and which Pango's bindings cannot
/// hand to C (they panic): then a warning and `None`, so the default applies.
fn family_without_nul(
    family: Option<String>,
    section: &str,
    key: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> Option<String> {
    let family = family?;
    if !family.contains('\0') {
        return Some(family);
    }
    warnings.push(ConfigWarning::InvalidValue {
        section: section.to_string(),
        key: key.to_string(),
        message: "a font family cannot contain a NUL character".to_string(),
    });
    None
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
        in_window_sound: extract_bool(table, section, "in_window_sound", warnings)
            .unwrap_or(defaults.in_window_sound),
    }
}

/// Parses `[profiles.<name>.font_features]` (`ss01 = true`). A key that is not
/// a feature tag, or a value that is not a boolean, warns and is dropped. Past
/// [`MAX_FONT_FEATURES`] the first switches by tag order are kept, with one
/// warning. Keys are raw file text, so a warning shows them escaped.
fn parse_font_features(
    value: &toml::Value,
    section: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> BTreeMap<FeatureTag, bool> {
    let Some(table) = value.as_table() else {
        warnings.push(ConfigWarning::InvalidValue {
            section: section.to_string(),
            key: String::new(),
            message: format!("expected a table, got {}", toml_type_name(value)),
        });
        return BTreeMap::new();
    };
    let mut features = BTreeMap::new();
    for key in table.keys() {
        let Some(tag) = FeatureTag::parse(key) else {
            warnings.push(ConfigWarning::InvalidValue {
                section: section.to_string(),
                key: key.escape_debug().to_string(),
                message: "not a feature tag (4 letters or digits)".to_string(),
            });
            continue;
        };
        if let Some(on) = extract_bool(table, section, key, warnings) {
            features.insert(tag, on);
        }
    }
    let extras: Vec<FeatureTag> = features.keys().skip(MAX_FONT_FEATURES).copied().collect();
    if !extras.is_empty() {
        for tag in &extras {
            features.remove(tag);
        }
        let names: Vec<&str> = extras.iter().map(FeatureTag::as_str).collect();
        warnings.push(ConfigWarning::InvalidValue {
            section: section.to_string(),
            key: String::new(),
            message: format!(
                "at most {MAX_FONT_FEATURES} switches apply; ignored {}",
                names.join(", ")
            ),
        });
    }
    features
}

/// Parses `custom_shaders`: a string or an array of strings, each a
/// [`ShaderPath`]. A bad entry warns (by position, never echoing its text)
/// and is dropped; past [`MAX_SHADERS`] the first ones are kept, with one
/// warning. Paths are not resolved here: no environment, no file system.
fn parse_custom_shaders(
    value: &toml::Value,
    section: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> Vec<ShaderPath> {
    let warn = |warnings: &mut Vec<ConfigWarning>, message: String| {
        warnings.push(ConfigWarning::InvalidValue {
            section: section.to_string(),
            key: "custom_shaders".to_string(),
            message,
        });
    };
    let items: Vec<&toml::Value> = match value {
        toml::Value::String(_) => vec![value],
        toml::Value::Array(items) => items.iter().collect(),
        other => {
            warn(
                warnings,
                format!(
                    "expected a string or an array of strings, got {}",
                    toml_type_name(other)
                ),
            );
            return Vec::new();
        }
    };
    let mut shaders = Vec::new();
    for (index, item) in items.into_iter().enumerate() {
        let entry = index + 1;
        match item.as_str().map(ShaderPath::parse) {
            Some(Ok(path)) => shaders.push(path),
            Some(Err(error)) => warn(warnings, format!("entry {entry}: {error}")),
            None => warn(
                warnings,
                format!(
                    "entry {entry}: expected a string, got {}",
                    toml_type_name(item)
                ),
            ),
        }
    }
    if shaders.len() > MAX_SHADERS {
        let ignored = shaders.len() - MAX_SHADERS;
        shaders.truncate(MAX_SHADERS);
        warn(
            warnings,
            format!("at most {MAX_SHADERS} shaders apply; ignored the last {ignored}"),
        );
    }
    shaders
}

/// Parses `custom_shader_animation`: `true` (when focused), `false` or
/// `"always"`. Anything else warns and keeps the default.
fn parse_shader_animation(
    value: &toml::Value,
    section: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> ShaderAnimation {
    match value {
        toml::Value::Boolean(true) => ShaderAnimation::Focused,
        toml::Value::Boolean(false) => ShaderAnimation::Off,
        toml::Value::String(s) if s == "always" => ShaderAnimation::Always,
        other => {
            warnings.push(ConfigWarning::InvalidValue {
                section: section.to_string(),
                key: "custom_shader_animation".to_string(),
                message: format!(
                    "expected true, false or \"always\", got {}",
                    toml_type_name(other)
                ),
            });
            ShaderAnimation::default()
        }
    }
}

/// Parses the hidden `kitty_file_mediums` switch. A non-boolean warns and
/// keeps the default (off): a typo must never open file access.
fn parse_kitty_file_mediums(
    value: &toml::Value,
    section: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> bool {
    value.as_bool().unwrap_or_else(|| {
        warnings.push(ConfigWarning::InvalidValue {
            section: section.to_string(),
            key: "kitty_file_mediums".to_string(),
            message: format!("expected true or false, got {}", toml_type_name(value)),
        });
        false
    })
}

/// Parses the global `[notifications]` table. A bad value warns and keeps
/// that key's default; unknown keys are ignored.
fn parse_global_notifications(
    table: &toml::Table,
    warnings: &mut Vec<ConfigWarning>,
) -> crate::notify::GlobalNotificationSettings {
    use crate::notify::{AccentColor, GlobalNotificationSettings, Routing, ToastPosition};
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
    let accent_color = extract_notification_choice(
        table,
        "accent_color",
        warnings,
        AccentColor::from_config_str,
        &AccentColor::ALL.map(AccentColor::as_config_str),
    )
    .unwrap_or(defaults.accent_color);
    GlobalNotificationSettings {
        toast_position,
        routing,
        accent_color,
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

/// Parses the `[clipboard]` table. A bad value warns and keeps that key's
/// default; unknown keys are ignored.
fn parse_clipboard(
    table: &toml::Table,
    warnings: &mut Vec<ConfigWarning>,
) -> crate::clipboard::ClipboardConfig {
    use crate::clipboard::{ClipboardConfig, ClipboardPolicy};
    let defaults = ClipboardConfig::default();
    let mut policy = |key: &str, default: ClipboardPolicy| {
        let Some(raw) = extract_string(table, "clipboard", key, warnings) else {
            return default;
        };
        ClipboardPolicy::from_config_str(&raw).unwrap_or_else(|| {
            warnings.push(ConfigWarning::InvalidValue {
                section: "clipboard".to_string(),
                key: key.to_string(),
                message: format!(
                    "unknown value \"{raw}\", expected one of {}",
                    ClipboardPolicy::ALL
                        .map(ClipboardPolicy::as_config_str)
                        .join(", ")
                ),
            });
            default
        })
    };
    ClipboardConfig {
        write: policy("write", defaults.write),
        read: policy("read", defaults.read),
    }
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
        let legacy_font_family =
            family_without_nul(legacy_font_family, "font", "family", &mut warnings);
        let legacy_font_size =
            font_section.and_then(|ft| extract_font_size(ft, "font", "size", &mut warnings));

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

            let background_blur = appearance_section
                .and_then(|at| extract_bool(at, "appearance", "background_blur", &mut warnings))
                .unwrap_or(appearance_defaults.background_blur);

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

            let size_hint = appearance_section
                .and_then(|at| extract_bool(at, "appearance", "size_hint", &mut warnings))
                .unwrap_or(appearance_defaults.size_hint);
            let copy_toast = appearance_section
                .and_then(|at| extract_bool(at, "appearance", "copy_toast", &mut warnings))
                .unwrap_or(appearance_defaults.copy_toast);
            let link_target = appearance_section
                .and_then(|at| extract_bool(at, "appearance", "link_target", &mut warnings))
                .unwrap_or(appearance_defaults.link_target);

            AppearanceConfig {
                context_border,
                background_opacity: bg_opacity,
                background_blur,
                unfocused_text_transparency,
                unfocused_text_desaturation,
                size_hint,
                copy_toast,
                link_target,
            }
        };

        let notifications = get_section(&table, "notifications", &mut warnings)
            .map(|t| parse_global_notifications(t, &mut warnings))
            .unwrap_or_default();
        let clipboard = get_section(&table, "clipboard", &mut warnings)
            .map(|t| parse_clipboard(t, &mut warnings))
            .unwrap_or_default();
        let behavior_defaults = BehaviorConfig::default();
        let behavior_section = get_section(&table, "behavior", &mut warnings);
        let mut behavior_bool = |key: &str, default: bool| {
            behavior_section
                .and_then(|t| extract_bool(t, "behavior", key, &mut warnings))
                .unwrap_or(default)
        };
        let behavior = BehaviorConfig {
            prompt_on_close_process: behavior_bool(
                "prompt_on_close_process",
                behavior_defaults.prompt_on_close_process,
            ),
            prompt_on_close_multiple_tabs: behavior_bool(
                "prompt_on_close_multiple_tabs",
                behavior_defaults.prompt_on_close_multiple_tabs,
            ),
            cycle_tabs_by_recent_use: behavior_bool(
                "cycle_tabs_by_recent_use",
                behavior_defaults.cycle_tabs_by_recent_use,
            ),
        };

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
                    let section = format!("profiles.{}", name.escape_debug());

                    let color_scheme =
                        extract_string(profile_table, &section, "color_scheme", &mut warnings)
                            .unwrap_or_else(|| profile_defaults.color_scheme.clone());

                    let font_family = family_without_nul(
                        extract_string(profile_table, &section, "font_family", &mut warnings),
                        &section,
                        "font_family",
                        &mut warnings,
                    )
                    .or_else(|| legacy_font_family.clone())
                    .unwrap_or_else(|| profile_defaults.font_family.clone());

                    let font_size =
                        extract_font_size(profile_table, &section, "font_size", &mut warnings)
                            .or(legacy_font_size)
                            .unwrap_or(profile_defaults.font_size);

                    let font_weight =
                        extract_font_weight(profile_table, &section, "font_weight", &mut warnings)
                            .or(profile_defaults.font_weight);
                    let font_bold_weight = extract_font_weight(
                        profile_table,
                        &section,
                        "font_bold_weight",
                        &mut warnings,
                    )
                    .or(profile_defaults.font_bold_weight);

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
                    let ligatures =
                        extract_bool(profile_table, &section, "ligatures", &mut warnings)
                            .unwrap_or(profile_defaults.ligatures);
                    let font_features = profile_table
                        .get("font_features")
                        .map(|v| {
                            parse_font_features(
                                v,
                                &format!("{section}.font_features"),
                                &mut warnings,
                            )
                        })
                        .unwrap_or_else(|| profile_defaults.font_features.clone());
                    let custom_shaders = profile_table
                        .get("custom_shaders")
                        .map(|v| parse_custom_shaders(v, &section, &mut warnings))
                        .unwrap_or_else(|| profile_defaults.custom_shaders.clone());
                    let custom_shader_animation = profile_table
                        .get("custom_shader_animation")
                        .map(|v| parse_shader_animation(v, &section, &mut warnings))
                        .unwrap_or(profile_defaults.custom_shader_animation);
                    let kitty_file_mediums = profile_table
                        .get("kitty_file_mediums")
                        .map(|v| parse_kitty_file_mediums(v, &section, &mut warnings))
                        .unwrap_or(profile_defaults.kitty_file_mediums);

                    map.insert(
                        name.clone(),
                        crate::profile::Profile {
                            color_scheme,
                            font_family,
                            font_size,
                            font_weight,
                            font_bold_weight,
                            cursor_style,
                            scrollback_lines,
                            shell,
                            working_directory,
                            context_tint,
                            icon,
                            notifications,
                            ligatures,
                            font_features,
                            custom_shaders,
                            custom_shader_animation,
                            kitty_file_mediums,
                        },
                    );
                } else {
                    warnings.push(ConfigWarning::InvalidValue {
                        section: "profiles".to_string(),
                        key: name.escape_debug().to_string(),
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
                    font_weight: profile_defaults.font_weight,
                    font_bold_weight: profile_defaults.font_bold_weight,
                    cursor_style: legacy_cursor_style.unwrap_or(profile_defaults.cursor_style),
                    scrollback_lines: legacy_scrollback
                        .unwrap_or(profile_defaults.scrollback_lines),
                    shell: legacy_shell_command.unwrap_or_else(|| profile_defaults.shell.clone()),
                    working_directory: legacy_shell_cwd
                        .unwrap_or_else(|| profile_defaults.working_directory.clone()),
                    context_tint: legacy_context_tint.unwrap_or(profile_defaults.context_tint),
                    icon: None,
                    notifications: profile_defaults.notifications.clone(),
                    ligatures: profile_defaults.ligatures,
                    font_features: profile_defaults.font_features.clone(),
                    custom_shaders: profile_defaults.custom_shaders.clone(),
                    custom_shader_animation: profile_defaults.custom_shader_animation,
                    kitty_file_mediums: profile_defaults.kitty_file_mediums,
                },
            );
            map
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
                behavior,
                notifications,
                clipboard,
                keybindings,
                default_profile,
                profile_order,
                profiles,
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
        /// Profile definitions changed (font, ligatures and font features, custom shaders, cursor, shell, scrollback).
        const PROFILES      = 0b0100_0000;
        /// The themes folder's library changed. Set by the application's theme reload, never
        /// by [`Config::diff`]: themes are not part of `config.toml`.
        const COLOR_SCHEMES = 0b1000_0000;
        /// Global appearance settings changed (opacity, context border).
        const APPEARANCE    = 0b0001_0000_0000;
        /// A profile's notification settings changed (bell, desktop, progress, sound).
        const NOTIFICATIONS = 0b0010_0000_0000;
        /// The global `[notifications]` table changed (toast position, routing).
        const NOTIFICATIONS_GLOBAL = 0b0100_0000_0000;
        /// The `[clipboard]` table changed (write and read settings).
        const CLIPBOARD = 0b1000_0000_0000;
        /// Only `profile_order` changed. Lists of profiles read it when they
        /// are shown, so nothing is redrawn; the change is only persisted.
        const PROFILE_ORDER = 0b0001_0000_0000_0000;
        /// The `[behavior]` table changed. Its switches are read when they
        /// act, so nothing is applied; the change is only persisted.
        const BEHAVIOR = 0b0010_0000_0000_0000;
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
        {
            changes |= ConfigChange::PROFILES;
        }
        if self.profile_order != other.profile_order {
            changes |= ConfigChange::PROFILE_ORDER;
        }
        if notifications_by_profile(&self.profiles) != notifications_by_profile(&other.profiles)
            || self.default_profile != other.default_profile
        {
            changes |= ConfigChange::NOTIFICATIONS;
        }
        if self.appearance != other.appearance {
            changes |= ConfigChange::APPEARANCE;
        }
        if self.notifications != other.notifications {
            changes |= ConfigChange::NOTIFICATIONS_GLOBAL;
        }
        if self.clipboard != other.clipboard {
            changes |= ConfigChange::CLIPBOARD;
        }
        if self.behavior != other.behavior {
            changes |= ConfigChange::BEHAVIOR;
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

// ---------------------------------------------------------------------------
// TOML serialization
// ---------------------------------------------------------------------------

/// Why a profile rename was refused; `message` is shown above the name field.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RenameProfileError {
    /// The name is empty (the dialog trims it first, so also blank).
    Empty,
    /// Another profile already uses the requested name.
    Taken(String),
    /// The profile being renamed does not exist (any more).
    NotFound(String),
}

impl RenameProfileError {
    /// The sentence the Preferences dialog shows above the name field, in `lang`. `shown`
    /// turns the stored name, untrusted user text, into what the sentence may hold: the GUI
    /// passes its clean-then-bidi-isolate helper, [`Display`](fmt::Display) escapes it.
    pub fn message(&self, lang: Lang, shown: impl Fn(&str) -> String) -> String {
        match self {
            // Translators: [error] Preferences › Profile › Name. Shown above the name field while it is empty.
            Self::Empty => gettext_in(lang, "A profile needs a name."),
            Self::Taken(name) => gettext_in_f(
                lang,
                // Translators: [error] Preferences › Profile › Name. The typed name is already another profile's. {name}: the typed name, e.g. `work`.
                "Another profile is already called “{name}”.",
                &[("name", &shown(name))],
            ),
            Self::NotFound(name) => gettext_in_f(
                lang,
                // Translators: [error] Preferences › Profile › Name. The profile was deleted while being renamed. {name}: its old name, e.g. `work`.
                "There is no profile called “{name}”.",
                &[("name", &shown(name))],
            ),
        }
    }
}

impl fmt::Display for RenameProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let escaped = |name: &str| escape_for_display(name, EscapeMode::Inline);
        f.write_str(&self.message(Lang::English, escaped))
    }
}

/// Why a config writer refused to edit `config.toml`. The caller must then
/// leave the file as it is: any text it wrote could lose what the user had.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigWriteError {
    /// The loader cannot read the file, so it ran on defaults; saving those
    /// over the file would wipe the user's settings.
    #[error("config.toml is not valid TOML ({0}); leaving it untouched")]
    InvalidExisting(String),
    /// A key Tililix writes into holds something other than a table.
    #[error("`{0}` in config.toml is not a table; leaving the file untouched")]
    NotATable(String),
}

impl ConfigWriteError {
    /// Why the save failed, for the user in the session language, as a
    /// lowercase fragment (after the banner's headline, or alone as the
    /// toast's body): no Rust debug output, and only the first line of a parser
    /// message (the rest is a source snippet, left in English).
    pub fn plain_reason(&self) -> String {
        match self {
            Self::InvalidExisting(message) => {
                let first = message.lines().next().unwrap_or_default().trim();
                gettext_f(
                    // Translators: [error] Preferences › Save failure banner; terminal window › Save failure toast. Follows “Settings couldn't be saved: ” in the banner, and is the whole body of the toast titled “Settings couldn't be saved”: a sentence fragment starting in lowercase. Keep config.toml and TOML as written. {detail}: the TOML parser's message, in English, e.g. `expected '='`.
                    "config.toml is not valid TOML ({detail})",
                    &[("detail", &first)],
                )
            }
            Self::NotATable(path) => gettext_f(
                // Translators: [error] Preferences › Save failure banner; terminal window › Save failure toast. Follows “Settings couldn't be saved: ” in the banner, and is the whole body of the toast titled “Settings couldn't be saved”: a sentence fragment starting in lowercase. Keep config.toml as written. {key}: a config key, e.g. `profiles.work.notifications`.
                "config.toml has an unexpected value for {key} (a table was expected)",
                &[("key", path)],
            ),
        }
    }
}

/// Parses `existing_toml` for an in-place edit. The loader's parser must
/// accept it too: `toml_edit` also reads TOML 1.1 syntax that the loader
/// rejects, and a rejected file was loaded as defaults.
fn parse_for_edit(existing_toml: &str) -> Result<toml_edit::DocumentMut, ConfigWriteError> {
    toml::from_str::<toml::Table>(existing_toml)
        .map_err(|e| ConfigWriteError::InvalidExisting(e.message().to_owned()))?;
    existing_toml
        .parse()
        .map_err(|e: toml_edit::TomlError| ConfigWriteError::InvalidExisting(e.to_string()))
}

/// The table `key` of `parent`, created in `parent`'s style when missing: a
/// dotted parent gets dotted keys, an inline one an inline table, any other a
/// `[header]` shown only once it holds a key.
fn child_table<'a>(
    parent: &'a mut toml_edit::Item,
    key: &str,
    path: &str,
) -> Result<&'a mut toml_edit::Item, ConfigWriteError> {
    use toml_edit::{InlineTable, Item, Table, Value};
    let fresh = match parent {
        Item::Table(table) => {
            let mut child = Table::new();
            child.set_implicit(true);
            child.set_dotted(table.is_dotted());
            Item::Table(child)
        }
        _ => Item::Value(Value::InlineTable(InlineTable::new())),
    };
    let not_a_table = || ConfigWriteError::NotATable(path.to_owned());
    let parent = parent.as_table_like_mut().ok_or_else(not_a_table)?;
    if parent.get(key).is_none() {
        parent.insert(key, fresh);
    }
    match parent.get_mut(key) {
        Some(child) if child.is_table_like() => Ok(child),
        _ => Err(not_a_table()),
    }
}

/// Whether `decor` carries a comment the user wrote.
fn has_comment(decor: &toml_edit::Decor) -> bool {
    [decor.prefix(), decor.suffix()]
        .into_iter()
        .flatten()
        .any(|raw| raw.as_str().is_some_and(|s| s.contains('#')))
}

/// Whether two values read the same to the loader, which takes an integer
/// where it wants a float.
fn same_value(a: &toml_edit::Value, b: &toml_edit::Value) -> bool {
    use toml_edit::Value;
    match (a, b) {
        (Value::String(a), Value::String(b)) => a.value() == b.value(),
        (Value::Integer(a), Value::Integer(b)) => a.value() == b.value(),
        (Value::Float(a), Value::Float(b)) => a.value() == b.value(),
        (Value::Integer(a), Value::Float(b)) => *a.value() as f64 == *b.value(),
        (Value::Boolean(a), Value::Boolean(b)) => a.value() == b.value(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| same_value(a, b))
        }
        _ => false,
    }
}

/// Stores `value` under `key` of the table `item`, or drops the key when
/// `value` is the default. An unchanged value keeps its spelling, a changed
/// one its comments, and a default one stays written while it has a comment.
fn put(item: &mut toml_edit::Item, key: &str, value: toml_edit::Value, is_default: bool) {
    let Some(table) = item.as_table_like_mut() else {
        return;
    };
    let commented = table.key(key).is_some_and(|k| has_comment(k.leaf_decor()))
        || table
            .get(key)
            .and_then(toml_edit::Item::as_value)
            .is_some_and(|v| has_comment(v.decor()));
    if is_default && !commented {
        table.remove(key);
        return;
    }
    let mut value = value;
    match table.get_mut(key).and_then(toml_edit::Item::as_value_mut) {
        Some(old) if same_value(old, &value) => {}
        Some(old) => {
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        None if is_default => {}
        None => {
            table.insert(key, toml_edit::Item::Value(value));
        }
    }
}

/// [`put`] for an optional weight: written whenever set, even to 400 or 700, since an explicit
/// weight beats a style word in the family; removed, comment included, when unset.
fn put_weight(item: &mut toml_edit::Item, key: &str, weight: Option<u16>) {
    match (weight, item.as_table_like_mut()) {
        (Some(weight), _) => put(item, key, i64::from(weight).into(), false),
        (None, Some(table)) => {
            table.remove(key);
        }
        (None, None) => {}
    }
}

/// Removes the old `bell = "<mode>"` string from `notifications`, returning
/// the comment written above it and after it, one `#` line each, if any.
fn take_old_bell_string(notifications: &mut toml_edit::Item) -> Option<String> {
    let table = notifications.as_table_like_mut()?;
    if table.get("bell").is_none_or(|b| b.as_str().is_none()) {
        return None;
    }
    let above = table
        .key("bell")
        .and_then(|k| k.leaf_decor().prefix())
        .and_then(|raw| raw.as_str())
        .unwrap_or_default()
        .to_owned();
    let after = table
        .get("bell")
        .and_then(toml_edit::Item::as_value)
        .and_then(|v| v.decor().suffix())
        .and_then(|raw| raw.as_str())
        .unwrap_or_default()
        .to_owned();
    table.remove("bell");
    let comment: String = above
        .lines()
        .chain(after.lines())
        .map(str::trim)
        .filter(|line| line.starts_with('#'))
        .map(|line| format!("{line}\n"))
        .collect();
    (!comment.is_empty()).then_some(comment)
}

/// The comment above a dropped table's header, with that header's position,
/// waiting for [`rehome_comments`] to put it back in place.
type Orphan = (isize, String);

/// [`put`] for a float. A NaN or infinite `value` would load back as an
/// error, so it is skipped with a warning and the key keeps what it held.
fn put_float(item: &mut toml_edit::Item, path: &str, key: &str, value: f64, is_default: bool) {
    if value.is_finite() {
        put(item, key, value.into(), is_default);
    } else {
        log::warn!("not saving {path}.{key} = {value}: not a finite number");
    }
}

/// Drops the table `key` of `parent` once it holds nothing, so a reset to the
/// defaults leaves no empty header behind. A comment above the header goes
/// to `orphans`.
fn drop_if_empty(parent: &mut toml_edit::Item, key: &str, orphans: &mut Vec<Orphan>) {
    use toml_edit::{Item, Value};
    let Some(parent) = parent.as_table_like_mut() else {
        return;
    };
    let empty = match parent.get(key) {
        Some(Item::Table(t)) => t.is_empty(),
        Some(Item::Value(Value::InlineTable(t))) => t.is_empty(),
        _ => false,
    };
    if !empty {
        return;
    }
    if let Some(Item::Table(table)) = parent.remove(key) {
        let prefix = table.decor().prefix().and_then(|raw| raw.as_str());
        if let (Some(position), Some(prefix)) = (table.position(), prefix) {
            if prefix.contains('#') {
                orphans.push((position, prefix.to_owned()));
            }
        }
    }
}

/// Puts each orphaned comment above the first header that followed its
/// dropped table, or at the end of the file, so it stays where it was.
fn rehome_comments(doc: &mut toml_edit::DocumentMut, orphans: Vec<Orphan>) {
    use toml_edit::{Item, Table};

    /// The smallest header position under `table` that is past `after`.
    fn next_position(table: &Table, after: isize) -> Option<isize> {
        let here = table.position().filter(|&p| p > after);
        table
            .iter()
            .flat_map(|(_, item)| match item {
                Item::Table(child) => vec![next_position(child, after)],
                Item::ArrayOfTables(array) => {
                    array.iter().map(|t| next_position(t, after)).collect()
                }
                _ => vec![],
            })
            .chain([here])
            .flatten()
            .min()
    }

    /// The header table under `table` at `position`.
    fn at_position(table: &mut Table, position: isize) -> Option<&mut Table> {
        if table.position() == Some(position) {
            return Some(table);
        }
        table.iter_mut().find_map(|(_, item)| match item {
            Item::Table(child) => at_position(child, position),
            Item::ArrayOfTables(array) => array
                .iter_mut()
                .find_map(|child| at_position(child, position)),
            _ => None,
        })
    }

    for (position, comment) in orphans {
        let root = doc.as_table_mut();
        let next = next_position(root, position).and_then(|p| at_position(root, p));
        match next {
            Some(table) => {
                let rest = table.decor().prefix().and_then(|raw| raw.as_str());
                let prefix = format!("{comment}{}", rest.unwrap_or_default());
                table.decor_mut().set_prefix(prefix);
            }
            None => {
                let trailing = doc.trailing().as_str().unwrap_or_default();
                let trailing = format!("{trailing}{comment}");
                doc.set_trailing(trailing);
            }
        }
    }
}

/// `x` as the f64 printed the way `{}` prints the f32, so 0.4 stays `0.4`.
fn f32_as_written(x: f32) -> f64 {
    x.to_string().parse().unwrap_or(f64::from(x))
}

/// Removes `key` from `table` without losing the user's comments: those
/// above the key or after its value move to the key that follows, or, for
/// the last key, to `orphans` at `position` (above the next header).
fn remove_keeping_comments(
    table: &mut toml_edit::Table,
    key: &str,
    position: isize,
    orphans: &mut Vec<Orphan>,
) {
    let index = table.iter().position(|(k, _)| k == key);
    let mut comment = table
        .key(key)
        .and_then(|k| k.leaf_decor().prefix())
        .and_then(|raw| raw.as_str())
        .filter(|text| text.contains('#'))
        .unwrap_or_default()
        .to_owned();
    if let Some(after) = table
        .get(key)
        .and_then(toml_edit::Item::as_value)
        .and_then(|v| v.decor().suffix())
        .and_then(|raw| raw.as_str())
        .filter(|text| text.contains('#'))
    {
        comment.push_str(after.trim_start());
        comment.push('\n');
    }
    table.remove(key);
    if comment.is_empty() {
        return;
    }
    let next = index.and_then(|i| table.iter().nth(i).map(|(k, _)| k.to_owned()));
    match next.and_then(|k| table.key_mut(&k)) {
        Some(mut next) => {
            let decor = next.leaf_decor_mut();
            let prefix = decor
                .prefix()
                .and_then(|raw| raw.as_str())
                .unwrap_or_default();
            let prefix = format!("{comment}{prefix}");
            decor.set_prefix(prefix);
        }
        None => orphans.push((position, comment)),
    }
}

/// Makes the profile `item`'s `font_features` table hold exactly `features`.
/// Only boolean switches under a tag are Tililix's: those missing from
/// `features` go, their comments kept. Any other key or value (the loader
/// warns about them) stays as written; an emptied table goes. A value that
/// is not a table is left alone while there is nothing to write, so it does
/// not make every save fail.
fn write_font_features(
    item: &mut toml_edit::Item,
    path: &str,
    features: &BTreeMap<FeatureTag, bool>,
    orphans: &mut Vec<Orphan>,
) -> Result<(), ConfigWriteError> {
    let holds_a_table = item
        .get("font_features")
        .is_none_or(toml_edit::Item::is_table_like);
    if features.is_empty() && !holds_a_table {
        return Ok(());
    }
    let profile_position = item.as_table().and_then(toml_edit::Table::position);
    let table = child_table(item, "font_features", &format!("{path}.font_features"))?;
    let stale: Vec<String> = table
        .as_table_like()
        .map(|entries| {
            entries
                .iter()
                .filter(|(key, value)| {
                    value.as_bool().is_some()
                        && FeatureTag::parse(key).is_some_and(|t| !features.contains_key(&t))
                })
                .map(|(key, _)| key.to_owned())
                .collect()
        })
        .unwrap_or_default();
    match &mut *table {
        toml_edit::Item::Table(entries) => {
            // Past every header when neither table has one: the end of the file.
            let position = entries
                .position()
                .or(profile_position)
                .unwrap_or(isize::MAX);
            for key in stale {
                remove_keeping_comments(entries, &key, position, orphans);
            }
        }
        // An inline table holds no comments.
        inline => {
            if let Some(entries) = inline.as_table_like_mut() {
                for key in stale {
                    entries.remove(&key);
                }
            }
        }
    }
    for (tag, on) in features {
        put(table, tag.as_str(), (*on).into(), false);
    }
    drop_if_empty(item, "font_features", orphans);
    Ok(())
}

/// One shader entry as the config file spells it: `?` marks an optional file. The editor
/// shows entries this way too.
pub fn shader_entry_text(entry: &ShaderPath) -> String {
    if entry.optional {
        format!("?{}", entry.raw)
    } else {
        entry.raw.clone()
    }
}

impl Config {
    /// Edits `existing_toml` in place to hold the profiles, `default_profile`
    /// and `profile_order`.
    ///
    /// Only the profile keys Tililix owns change; a key equal to its default
    /// is dropped. Unknown keys, comments and the user's dotted or inline
    /// spelling stay. Profiles missing from `profiles` are removed, and so is
    /// the legacy `[colors]` table, whose opacity now lives in `[appearance]`.
    pub fn write_profiles_to_toml(
        existing_toml: &str,
        default_profile: &str,
        profile_order: &[String],
        profiles: &HashMap<String, crate::profile::Profile>,
    ) -> Result<String, ConfigWriteError> {
        use toml_edit::Value;
        let defaults = crate::profile::Profile::default();
        let mut doc = parse_for_edit(existing_toml)?;
        let mut orphans = Vec::new();
        doc.remove("colors");
        let root = doc.as_item_mut();
        put(root, "default_profile", default_profile.into(), false);
        put(
            root,
            "profile_order",
            Value::Array(profile_order.iter().map(String::as_str).collect()),
            profile_order.is_empty(),
        );

        // profile_order first, then the rest sorted, so a new file is stable.
        let mut names: Vec<&str> = profile_order
            .iter()
            .map(String::as_str)
            .filter(|n| profiles.contains_key(*n))
            .collect();
        let mut rest: Vec<&str> = profiles
            .keys()
            .map(String::as_str)
            .filter(|n| !names.contains(n))
            .collect();
        rest.sort_unstable();
        names.extend(rest);

        let table = child_table(root, "profiles", "profiles")?;
        let table_like = table
            .as_table_like_mut()
            .expect("child_table returns a table");
        let deleted: Vec<String> = table_like
            .iter()
            .filter(|(name, item)| item.is_table_like() && !profiles.contains_key(*name))
            .map(|(name, _)| name.to_owned())
            .collect();
        for name in deleted {
            table_like.remove(&name);
        }

        for name in names {
            let profile = &profiles[name];
            let path = format!("profiles.{}", toml_edit::Key::new(name));
            let item = child_table(table, name, &path)?;
            put(
                item,
                "color_scheme",
                profile.color_scheme.as_str().into(),
                false,
            );
            put(
                item,
                "font_family",
                profile.font_family.as_str().into(),
                profile.font_family == defaults.font_family,
            );
            put_float(
                item,
                &path,
                "font_size",
                profile.font_size,
                (profile.font_size - defaults.font_size).abs() <= f64::EPSILON,
            );
            put_weight(item, "font_weight", profile.font_weight);
            put_weight(item, "font_bold_weight", profile.font_bold_weight);
            let cursor_style = match profile.cursor_style {
                CursorStyle::Block | CursorStyle::BlockHollow => "block",
                CursorStyle::Bar => "bar",
                CursorStyle::Underline => "underline",
            };
            put(
                item,
                "cursor_style",
                cursor_style.into(),
                profile.cursor_style == defaults.cursor_style,
            );
            put(
                item,
                "scrollback_lines",
                i64::try_from(profile.scrollback_lines)
                    .unwrap_or(i64::MAX)
                    .into(),
                profile.scrollback_lines == defaults.scrollback_lines,
            );
            put(
                item,
                "shell",
                profile.shell.as_str().into(),
                profile.shell.is_empty(),
            );
            put(
                item,
                "working_directory",
                profile.working_directory.as_str().into(),
                profile.working_directory.is_empty(),
            );
            put_float(
                item,
                &path,
                "context_tint",
                f32_as_written(profile.context_tint),
                (profile.context_tint - defaults.context_tint).abs() <= f32::EPSILON,
            );
            // No icon is no key: an empty one would read back as `Some("")`.
            match (&profile.icon, item.as_table_like_mut()) {
                (Some(icon), _) => put(item, "icon", icon.as_str().into(), false),
                (None, Some(table)) => {
                    table.remove("icon");
                }
                (None, None) => {}
            }
            put(
                item,
                "ligatures",
                profile.ligatures.into(),
                profile.ligatures == defaults.ligatures,
            );
            write_font_features(item, &path, &profile.font_features, &mut orphans)?;
            put(
                item,
                "custom_shaders",
                Value::Array(
                    profile
                        .custom_shaders
                        .iter()
                        .map(shader_entry_text)
                        .collect(),
                ),
                profile.custom_shaders.is_empty(),
            );
            let animation: Value = match profile.custom_shader_animation {
                ShaderAnimation::Off => false.into(),
                ShaderAnimation::Focused => true.into(),
                ShaderAnimation::Always => "always".into(),
            };
            put(
                item,
                "custom_shader_animation",
                animation,
                profile.custom_shader_animation == defaults.custom_shader_animation,
            );
            put(
                item,
                "kitty_file_mediums",
                profile.kitty_file_mediums.into(),
                profile.kitty_file_mediums == defaults.kitty_file_mediums,
            );

            let (n, n_defaults) = (&profile.notifications, &defaults.notifications);
            // The header the notifications keys sit under, before any edit.
            let section_position = item
                .get("notifications")
                .and_then(toml_edit::Item::as_table)
                .and_then(toml_edit::Table::position)
                .or_else(|| item.as_table().and_then(toml_edit::Table::position));
            let notifications =
                child_table(item, "notifications", &format!("{path}.notifications"))?;
            put(
                notifications,
                "desktop",
                n.desktop.into(),
                n.desktop == n_defaults.desktop,
            );
            put(
                notifications,
                "progress",
                n.progress.into(),
                n.progress == n_defaults.progress,
            );
            put(
                notifications,
                "sound",
                n.sound.to_config_string().into(),
                n.sound == n_defaults.sound,
            );
            put(
                notifications,
                "in_window_sound",
                n.in_window_sound.into(),
                n.in_window_sound == n_defaults.in_window_sound,
            );
            let (bell, bell_defaults) = (&n.bell, &n_defaults.bell);
            // The old `bell = "<mode>"` string, which the loader already
            // ignores with a warning, makes way for the table; left in place
            // it would make every save fail with `NotATable`. Its comment
            // moves onto the table.
            let old_bell_comment = take_old_bell_string(notifications);
            let bell_item =
                child_table(notifications, "bell", &format!("{path}.notifications.bell"))?;
            put(
                bell_item,
                "sound",
                bell.sound.to_config_string().into(),
                bell.sound == bell_defaults.sound,
            );
            put(
                bell_item,
                "flash",
                bell.flash.into(),
                bell.flash == bell_defaults.flash,
            );
            put(
                bell_item,
                "indicator",
                bell.indicator.into(),
                bell.indicator == bell_defaults.indicator,
            );
            if let Some(comment) = old_bell_comment {
                match bell_item {
                    toml_edit::Item::Table(t) if !t.is_empty() && !t.is_dotted() => {
                        let rest = t.decor().prefix().and_then(|raw| raw.as_str());
                        let prefix = format!("\n{comment}{}", rest.unwrap_or_default());
                        t.decor_mut().set_prefix(prefix);
                    }
                    // No header to carry it: it goes after the section that
                    // held the old string, like a dropped table's comment.
                    _ => orphans.extend(section_position.map(|p| (p, comment))),
                }
            }
            drop_if_empty(notifications, "bell", &mut orphans);
            drop_if_empty(item, "notifications", &mut orphans);
        }
        drop_if_empty(doc.as_item_mut(), "profiles", &mut orphans);
        rehome_comments(&mut doc, orphans);
        Ok(doc.to_string())
    }

    /// Edits the global `notifications` table of `existing_toml` in place:
    /// keys equal to their default are dropped, the table too once empty.
    /// Everything else, `profiles.*.notifications` included, stays.
    pub fn write_notifications_to_toml(
        existing_toml: &str,
        settings: &crate::notify::GlobalNotificationSettings,
    ) -> Result<String, ConfigWriteError> {
        let defaults = crate::notify::GlobalNotificationSettings::default();
        let mut doc = parse_for_edit(existing_toml)?;
        let table = child_table(doc.as_item_mut(), "notifications", "notifications")?;
        put(
            table,
            "toast_position",
            settings.toast_position.as_config_str().into(),
            settings.toast_position == defaults.toast_position,
        );
        put(
            table,
            "routing",
            settings.routing.as_config_str().into(),
            settings.routing == defaults.routing,
        );
        put(
            table,
            "accent_color",
            settings.accent_color.as_config_str().into(),
            settings.accent_color == defaults.accent_color,
        );
        let mut orphans = Vec::new();
        drop_if_empty(doc.as_item_mut(), "notifications", &mut orphans);
        rehome_comments(&mut doc, orphans);
        Ok(doc.to_string())
    }

    /// Edits the `appearance` table of `existing_toml` in place: keys equal
    /// to their default are dropped, the table too once empty.
    ///
    /// A legacy `context_tint` there is dropped too. Loading already copied
    /// it into each profile, and the profile writer saves it there.
    pub fn write_appearance_to_toml(
        existing_toml: &str,
        appearance: &AppearanceConfig,
    ) -> Result<String, ConfigWriteError> {
        let defaults = AppearanceConfig::default();
        let mut doc = parse_for_edit(existing_toml)?;
        let table = child_table(doc.as_item_mut(), "appearance", "appearance")?;
        if let Some(table) = table.as_table_like_mut() {
            table.remove("context_tint");
        }
        for (key, value, default) in [
            (
                "context_border",
                appearance.context_border,
                defaults.context_border,
            ),
            (
                "background_blur",
                appearance.background_blur,
                defaults.background_blur,
            ),
            ("size_hint", appearance.size_hint, defaults.size_hint),
            ("copy_toast", appearance.copy_toast, defaults.copy_toast),
            ("link_target", appearance.link_target, defaults.link_target),
        ] {
            put(table, key, value.into(), value == default);
        }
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
            put_float(table, "appearance", key, value, value == default);
        }
        let mut orphans = Vec::new();
        drop_if_empty(doc.as_item_mut(), "appearance", &mut orphans);
        rehome_comments(&mut doc, orphans);
        Ok(doc.to_string())
    }

    /// Edits the `clipboard` table of `existing_toml` in place: keys equal
    /// to their default are dropped, the table too once empty.
    pub fn write_clipboard_to_toml(
        existing_toml: &str,
        clipboard: &crate::clipboard::ClipboardConfig,
    ) -> Result<String, ConfigWriteError> {
        let defaults = crate::clipboard::ClipboardConfig::default();
        let mut doc = parse_for_edit(existing_toml)?;
        let table = child_table(doc.as_item_mut(), "clipboard", "clipboard")?;
        put(
            table,
            "write",
            clipboard.write.as_config_str().into(),
            clipboard.write == defaults.write,
        );
        put(
            table,
            "read",
            clipboard.read.as_config_str().into(),
            clipboard.read == defaults.read,
        );
        let mut orphans = Vec::new();
        drop_if_empty(doc.as_item_mut(), "clipboard", &mut orphans);
        rehome_comments(&mut doc, orphans);
        Ok(doc.to_string())
    }

    /// Edits the `behavior` table of `existing_toml` in place: keys equal
    /// to their default are dropped, the table too once empty.
    pub fn write_behavior_to_toml(
        existing_toml: &str,
        behavior: &BehaviorConfig,
    ) -> Result<String, ConfigWriteError> {
        let defaults = BehaviorConfig::default();
        let mut doc = parse_for_edit(existing_toml)?;
        let table = child_table(doc.as_item_mut(), "behavior", "behavior")?;
        for (key, value, default) in [
            (
                "prompt_on_close_process",
                behavior.prompt_on_close_process,
                defaults.prompt_on_close_process,
            ),
            (
                "prompt_on_close_multiple_tabs",
                behavior.prompt_on_close_multiple_tabs,
                defaults.prompt_on_close_multiple_tabs,
            ),
            (
                "cycle_tabs_by_recent_use",
                behavior.cycle_tabs_by_recent_use,
                defaults.cycle_tabs_by_recent_use,
            ),
        ] {
            put(table, key, value.into(), value == default);
        }
        let mut orphans = Vec::new();
        drop_if_empty(doc.as_item_mut(), "behavior", &mut orphans);
        rehome_comments(&mut doc, orphans);
        Ok(doc.to_string())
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

    /// Rename a profile, carrying the default and the display order along.
    /// Renaming a profile to its own name succeeds and changes nothing.
    pub fn rename_profile_config(
        &mut self,
        old: &str,
        new: &str,
    ) -> Result<(), RenameProfileError> {
        if new.is_empty() {
            return Err(RenameProfileError::Empty);
        }
        if old == new {
            return Ok(());
        }
        if self.profiles.contains_key(new) {
            return Err(RenameProfileError::Taken(new.to_string()));
        }
        let profile = self
            .profiles
            .remove(old)
            .ok_or_else(|| RenameProfileError::NotFound(old.to_string()))?;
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

    /// Replaces the profile display order as given. Names that do not exist,
    /// or repeat, are skipped by [`Self::ordered_profile_names`], not removed.
    pub fn set_profile_order(&mut self, order: Vec<String>) {
        self.profile_order = order;
    }

    /// Profile names in display order: the `profile_order` names that exist,
    /// each at its first place only, then the unlisted ones alphabetically.
    /// Every list of profiles shown to the user uses this order.
    pub fn ordered_profile_names(&self) -> Vec<String> {
        let mut result: Vec<String> = Vec::new();
        for name in &self.profile_order {
            if self.profiles.contains_key(name) && !result.contains(name) {
                result.push(name.clone());
            }
        }
        let mut remaining: Vec<String> = self
            .profiles
            .keys()
            .filter(|name| !result.contains(name))
            .cloned()
            .collect();
        remaining.sort();
        result.extend(remaining);
        result
    }

    /// Moves the profile at `from` to `to` (clamped to the last place), both
    /// positions in [`Self::ordered_profile_names`]. A move writes that whole
    /// sequence into `profile_order`, so profiles that were unlisted become
    /// listed where they were shown. False when nothing moved, and then
    /// `profile_order` is left as it was.
    pub fn move_profile(&mut self, from: usize, to: usize) -> bool {
        let mut order = self.ordered_profile_names();
        if !crate::list::move_entry(&mut order, from, to) {
            return false;
        }
        self.profile_order = order;
        true
    }
}

/// The saved name of the profile a Preferences draft calls `draft_name`, so
/// an edit can reach the live config while renames are still staged.
///
/// `renames` holds the staged `(saved, draft)` pairs oldest first, the order
/// Apply replays them in, so they are undone newest first: chained and
/// swapped names map back. `None` when a rename freed `draft_name`: the
/// draft's profile of that name was created in the draft. `Some` does not
/// promise the live config has the name (a never-renamed added profile keeps
/// its draft name), so callers look it up.
pub fn live_profile_name(renames: &[(String, String)], draft_name: &str) -> Option<String> {
    let mut name = draft_name;
    for (saved, draft) in renames.iter().rev() {
        if draft.as_str() == name {
            name = saved.as_str();
        } else if saved.as_str() == name {
            return None;
        }
    }
    Some(name.to_string())
}

/// The live config's names for a Preferences draft's profile order, so an
/// order change can take effect while other edits are still staged.
///
/// Each draft name goes through [`live_profile_name`]. Names it refuses and
/// names the live config lacks are dropped. Each live name appears once.
/// Live profiles the draft does not list are left out and sort last when
/// shown.
pub fn live_profile_order(
    draft_order: &[String],
    renames: &[(String, String)],
    live_profiles: &HashMap<String, crate::profile::Profile>,
) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    for live_name in draft_order
        .iter()
        .filter_map(|draft_name| live_profile_name(renames, draft_name))
    {
        if live_profiles.contains_key(&live_name) && !order.contains(&live_name) {
            order.push(live_name);
        }
    }
    order
}

/// `config.toml` as the first-run setup's Skip writes it: a comment only, so every setting
/// keeps its default and the setup is not shown again.
// i18n-ignore: file content, which stays English whatever the UI language
pub const SKIP_TOML: &str = "# Tililix settings; see Preferences\n";

/// The global settings the first-run setup edits besides its profile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FirstRunLook {
    /// `[appearance] background_opacity`.
    pub background_opacity: f64,
    /// `[notifications] accent_color`.
    pub accent_color: crate::notify::AccentColor,
}

impl Default for FirstRunLook {
    /// The config's own defaults, so an untouched setup writes neither key.
    fn default() -> Self {
        Self {
            background_opacity: AppearanceConfig::default().background_opacity,
            accent_color: crate::notify::GlobalNotificationSettings::default().accent_color,
        }
    }
}

/// `config.toml` as the first-run setup's Done writes it. `default_profile` and
/// `profile_order` name `name`. `[profiles."<name>"]` holds only the keys whose values
/// differ from [`crate::profile::Profile::default`]; an all-default profile keeps its
/// (empty) table, which declares it. `look`'s keys are written only where they differ from
/// the defaults, and their tables only when they hold one. `name` is used as given (the setup
/// passes `Default`).
pub fn first_run_toml(
    name: &str,
    profile: &crate::profile::Profile,
    look: &FirstRunLook,
) -> String {
    let profiles = HashMap::from([(name.to_owned(), profile.clone())]);
    let written = Config::write_profiles_to_toml("", name, &[name.to_owned()], &profiles)
        .expect("an empty document takes any profile table");
    let mut doc: toml_edit::DocumentMut = written
        .parse()
        .expect("the profile writer's output is valid TOML");
    if let Some(table) = doc
        .get_mut("profiles")
        .and_then(toml_edit::Item::as_table_mut)
        .and_then(|profiles| profiles.get_mut(name))
        .and_then(toml_edit::Item::as_table_mut)
    {
        // The writer always keeps `color_scheme`; here a default one goes like any other key.
        if profile.color_scheme == crate::profile::Profile::default().color_scheme {
            table.remove("color_scheme");
        }
        table.set_implicit(false);
    }
    let appearance = AppearanceConfig {
        background_opacity: look.background_opacity,
        ..AppearanceConfig::default()
    };
    let notifications = crate::notify::GlobalNotificationSettings {
        accent_color: look.accent_color,
        ..crate::notify::GlobalNotificationSettings::default()
    };
    let text = Config::write_appearance_to_toml(&doc.to_string(), &appearance)
        .expect("the profile writer's output takes an appearance table");
    Config::write_notifications_to_toml(&text, &notifications)
        .expect("the profile writer's output takes a notifications table")
}

#[cfg(test)]
mod first_run_tests {
    use super::*;

    fn read_back(text: &str) -> Config {
        let (config, warnings) = Config::from_toml(text);
        assert!(warnings.is_empty(), "{warnings:?} in\n{text}");
        config
    }

    #[test]
    fn first_run_toml_names_the_profile_and_round_trips() {
        let profile = crate::profile::Profile {
            color_scheme: "dracula".into(),
            font_family: "Fira Code".into(),
            font_size: 14.5,
            font_weight: Some(450),
            font_bold_weight: Some(700),
            custom_shaders: vec![crate::profile::ShaderPath::parse("crt").unwrap()],
            ..crate::profile::Profile::default()
        };
        for name in ["Work", "say \"hi\"", "a.b", "日本語", "back\\slash"] {
            let text = first_run_toml(name, &profile, &FirstRunLook::default());
            let config = read_back(&text);
            assert_eq!(config.default_profile, name, "{text}");
            assert_eq!(config.profile_order, [name]);
            assert_eq!(config.profiles.len(), 1, "{text}");
            assert_eq!(config.profiles[name], profile, "{text}");
        }
    }

    #[test]
    fn first_run_toml_holds_only_the_changed_fields() {
        let sized = crate::profile::Profile {
            font_size: 14.0,
            ..crate::profile::Profile::default()
        };
        let text = first_run_toml("Default", &sized, &FirstRunLook::default());
        assert!(text.contains("font_size = 14"), "{text}");
        for key in [
            "color_scheme",
            "font_family",
            "cursor_style",
            "ligatures",
            "notifications",
        ] {
            assert!(!text.contains(key), "{key} in\n{text}");
        }
        let plain = first_run_toml(
            "Default",
            &crate::profile::Profile::default(),
            &FirstRunLook::default(),
        );
        assert!(
            plain.contains("[profiles.Default]"),
            "still declared:\n{plain}"
        );
        assert_eq!(
            read_back(&plain).profiles["Default"],
            crate::profile::Profile::default()
        );
    }

    #[test]
    fn first_run_toml_writes_the_changed_look_and_bell_settings() {
        let mut profile = crate::profile::Profile::default();
        profile.notifications.bell.flash = !profile.notifications.bell.flash;
        profile.notifications.bell.sound = crate::notify::SoundChoice::None;
        profile.notifications.sound = crate::notify::SoundChoice::None;
        let look = FirstRunLook {
            background_opacity: 0.8,
            accent_color: crate::notify::AccentColor::Red,
        };
        let text = first_run_toml("Default", &profile, &look);
        let config = read_back(&text);
        assert_eq!(config.appearance.background_opacity, 0.8, "{text}");
        assert_eq!(
            config.notifications.accent_color,
            crate::notify::AccentColor::Red
        );
        assert_eq!(config.profiles["Default"], profile, "{text}");

        let plain = first_run_toml(
            "Default",
            &crate::profile::Profile::default(),
            &FirstRunLook::default(),
        );
        for table in ["[appearance]", "[notifications]"] {
            assert!(
                !plain.contains(table),
                "{table} with only defaults in\n{plain}"
            );
        }
    }

    #[test]
    fn skip_toml_reads_back_as_the_default_profile() {
        assert_eq!(SKIP_TOML, "# Tililix settings; see Preferences\n");
        let config = read_back(SKIP_TOML);
        assert_eq!(
            config.profiles[&config.default_profile],
            crate::profile::Profile::default()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_errors_render_english_by_default() {
        assert_eq!(
            RenameProfileError::Empty.to_string(),
            "A profile needs a name."
        );
        let taken = RenameProfileError::Taken("home".into());
        assert_eq!(
            taken.message(Lang::English, str::to_owned),
            "Another profile is already called “home”."
        );
        assert_eq!(taken.message(Lang::Ui, str::to_owned), taken.to_string());
    }

    /// Adversary: a name with an override, an embedded PDI and an escape sequence goes
    /// through the caller's `shown`, never raw, and the English Display escapes it.
    #[test]
    fn rename_errors_never_show_the_raw_name() {
        let hostile = "a\u{202E}b\u{2069}c\u{1b}[31m";
        let marked = |name: &str| format!("<{}>", name.len());
        for error in [
            RenameProfileError::Taken(hostile.into()),
            RenameProfileError::NotFound(hostile.into()),
        ] {
            let message = error.message(Lang::Ui, marked);
            assert!(message.contains(&marked(hostile)), "{message:?}");
            assert!(!message.contains(hostile), "{message:?}");
            let english = error.to_string();
            assert!(
                english.contains("a\\u{202E}b\\u{2069}c\\u{001B}[31m"),
                "{english:?}"
            );
            assert!(!english.chars().any(|c| c.is_control()), "{english:?}");
        }
    }

    // -----------------------------------------------------------------------
    // HexColor tests
    // -----------------------------------------------------------------------

    /// Themes live in the themes folder only: a leftover `[color_schemes]` table is ignored,
    /// with no warning (there are no earlier installs to migrate).
    #[test]
    fn a_color_schemes_table_is_ignored() {
        let (cfg, warnings) = Config::from_toml("[color_schemes.mine]\nforeground = \"nothex\"\n");
        assert_eq!(warnings, Vec::new());
        assert_eq!(cfg, Config::from_toml("").0);
    }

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
        assert!((cfg.appearance.background_opacity - 0.90).abs() < f64::EPSILON);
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
        let (cfg, warnings) = Config::from_toml("[font]\nsize = nan");
        let profile_defaults = crate::profile::Profile::default();
        let def = cfg.profiles.get("default").expect("default profile");
        assert_eq!(def.font_size, profile_defaults.font_size);
        assert!(
            warnings.iter().any(
                |w| matches!(w, ConfigWarning::InvalidValue { section, key, .. }
                if section == "font" && key == "size")
            ),
            "{warnings:?}"
        );
    }

    #[test]
    fn an_out_of_range_font_size_is_clamped_with_a_warning() {
        for (raw, want) in [("1.0", 4.0), ("200", 72.0), ("inf", 72.0), ("-inf", 4.0)] {
            let (dev, warnings) = parse_dev_profile(&format!("font_size = {raw}\n"));
            assert_eq!(dev.font_size, want, "{raw}");
            assert!(
                matches!(&warnings[..], [ConfigWarning::ReplacedValue { section, key, .. }]
                    if section == "profiles.dev" && key == "font_size"),
                "{raw}: {warnings:?}"
            );
            assert!(!warnings[0].is_error(), "a clamped size is a warning");
        }
        for edge in ["4", "72", "10.5"] {
            let (_, warnings) = parse_dev_profile(&format!("font_size = {edge}\n"));
            assert!(warnings.is_empty(), "{edge}: {warnings:?}");
        }
        let (_, warnings) = parse_dev_profile("font_size = 200\n");
        assert_eq!(
            warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
            ["[profiles.dev] font_size: 200 is outside 4–72, using 72"]
        );
    }

    #[test]
    fn from_toml_inf_opacity_clamped() {
        let (cfg, _) = Config::from_toml("[colors]\nbackground_opacity = inf");
        assert_eq!(cfg.appearance.background_opacity, 1.0);
    }

    #[test]
    fn from_toml_nan_opacity_uses_default_and_warns() {
        let (cfg, warnings) = Config::from_toml("[colors]\nbackground_opacity = nan");
        assert!((cfg.appearance.background_opacity - 0.90).abs() < f64::EPSILON);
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
    fn from_toml_default_profile_defaults_to_default() {
        let (cfg, _) = Config::from_toml("");
        assert_eq!(cfg.default_profile, "default");
        // Empty input synthesizes a "default" profile from builtins
        assert!(cfg.profiles.contains_key("default"));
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
        assert_eq!(
            cfg.rename_profile_config("a", "b"),
            Err(RenameProfileError::Taken("b".to_string()))
        );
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
    fn ordered_profile_names_lists_a_repeated_name_once() {
        let mut cfg = Config::default();
        for name in ["a", "b", "c"] {
            cfg.add_profile(name.to_string(), crate::profile::Profile::default())
                .unwrap();
        }
        // As a hand-edited `profile_order = ["b", "a", "b", "gone", "a"]` loads.
        cfg.set_profile_order(["b", "a", "b", "gone", "a"].map(String::from).to_vec());
        assert_eq!(cfg.ordered_profile_names(), ["b", "a", "c"]);
    }

    /// Profiles `a`–`d`; `profile_order` lists c, a, b and leaves d out.
    fn four_profiles() -> Config {
        let mut cfg = Config::default();
        for name in ["a", "b", "c", "d"] {
            cfg.profiles
                .insert(name.to_string(), crate::profile::Profile::default());
        }
        cfg.set_profile_order(["c", "a", "b"].map(String::from).to_vec());
        cfg
    }

    #[test]
    fn move_profile_moves_up_and_down() {
        let mut cfg = four_profiles();
        assert!(cfg.move_profile(2, 0));
        assert_eq!(cfg.ordered_profile_names(), ["b", "c", "a", "d"]);
        assert!(cfg.move_profile(0, 1));
        assert_eq!(cfg.ordered_profile_names(), ["c", "b", "a", "d"]);
    }

    #[test]
    fn move_profile_lists_every_profile() {
        let mut cfg = four_profiles();
        assert!(cfg.move_profile(3, 0), "an unlisted profile moves too");
        assert_eq!(cfg.profile_order, ["d", "c", "a", "b"]);
        let mut cfg = four_profiles();
        assert!(cfg.move_profile(0, 1));
        assert_eq!(
            cfg.profile_order,
            ["a", "c", "b", "d"],
            "a move writes the whole order"
        );
    }

    #[test]
    fn move_profile_clamps_and_reports_no_ops() {
        let mut cfg = four_profiles();
        assert!(!cfg.move_profile(1, 1), "same place");
        assert_eq!(cfg.profile_order, ["c", "a", "b"], "a no-op writes nothing");
        assert!(cfg.move_profile(0, 99), "past the end: to the end");
        assert_eq!(cfg.profile_order, ["a", "b", "d", "c"]);
        assert!(!cfg.move_profile(3, 99), "already last");
        assert!(!cfg.move_profile(4, 0), "no such profile");
        assert_eq!(cfg.profile_order, ["a", "b", "d", "c"]);
        let mut empty = Config::default();
        assert!(!empty.move_profile(0, 0));
        assert!(empty.profile_order.is_empty());
    }

    /// Live profiles named `names`, all default.
    fn live_named(names: &[&str]) -> HashMap<String, crate::profile::Profile> {
        names
            .iter()
            .map(|name| (name.to_string(), crate::profile::Profile::default()))
            .collect()
    }

    /// Owned copies of `names`.
    fn owned(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    /// An owned `(saved, draft)` rename pair.
    fn pair(saved: &str, draft: &str) -> (String, String) {
        (saved.to_string(), draft.to_string())
    }

    #[test]
    fn live_profile_name_undoes_pending_renames_newest_first() {
        assert_eq!(live_profile_name(&[], "work").as_deref(), Some("work"));
        let chain = [pair("work", "night"), pair("night", "day")];
        assert_eq!(live_profile_name(&chain, "day").as_deref(), Some("work"));
        assert_eq!(
            live_profile_name(&chain, "home").as_deref(),
            Some("home"),
            "not renamed"
        );
        // work→tmp, home→work, tmp→home swaps the two names.
        let swap = [
            pair("work", "tmp"),
            pair("home", "work"),
            pair("tmp", "home"),
        ];
        assert_eq!(live_profile_name(&swap, "home").as_deref(), Some("work"));
        assert_eq!(live_profile_name(&swap, "work").as_deref(), Some("home"));
    }

    #[test]
    fn live_profile_name_has_none_for_a_name_a_rename_freed() {
        // The draft's "work" is a new profile that took the name the saved
        // "work" (now staged as "office") left free.
        assert_eq!(live_profile_name(&[pair("work", "office")], "work"), None);
        // "night" was freed by the second rename of the chain.
        let chain = [pair("work", "night"), pair("night", "day")];
        assert_eq!(live_profile_name(&chain, "night"), None);
        // A session that renamed "a" away and back stores ("a", "a").
        assert_eq!(
            live_profile_name(&[pair("a", "a")], "a").as_deref(),
            Some("a")
        );
    }

    #[test]
    fn live_profile_order_maps_a_pending_rename_back() {
        let renames = vec![pair("work", "office")];
        assert_eq!(
            live_profile_order(
                &owned(&["office", "home"]),
                &renames,
                &live_named(&["work", "home"])
            ),
            ["work", "home"]
        );
    }

    #[test]
    fn live_profile_order_drops_draft_only_names() {
        // "new" was never saved. The draft's "work" is a new profile that took
        // the name the saved "work" (now staged as "office") left free.
        let renames = vec![pair("work", "office")];
        assert_eq!(
            live_profile_order(
                &owned(&["new", "work", "office", "home"]),
                &renames,
                &live_named(&["work", "home"])
            ),
            ["work", "home"]
        );
    }

    #[test]
    fn live_profile_order_follows_chained_renames() {
        let renames = vec![pair("work", "night"), pair("night", "day")];
        assert_eq!(
            live_profile_order(
                &owned(&["home", "day"]),
                &renames,
                &live_named(&["work", "home"])
            ),
            ["home", "work"]
        );
    }

    #[test]
    fn live_profile_order_follows_a_staged_swap() {
        // a -> t, b -> a, t -> b, one pair per editor session as Preferences
        // stores them.
        let renames = vec![pair("a", "t"), pair("b", "a"), pair("t", "b")];
        assert_eq!(
            live_profile_order(&owned(&["a", "b"]), &renames, &live_named(&["a", "b"])),
            ["b", "a"]
        );
    }

    #[test]
    fn live_profile_order_lists_each_name_once() {
        assert_eq!(
            live_profile_order(&owned(&["a", "b", "a"]), &[], &live_named(&["a", "b"])),
            ["a", "b"]
        );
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
        )
        .unwrap();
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
        )
        .unwrap();

        let (cfg2, warnings) = Config::from_toml(&toml_str);
        assert!(warnings.is_empty(), "roundtrip warnings: {warnings:?}");
        assert_eq!(cfg2.profile_order, vec!["bravo", "alpha"]);
        assert_eq!(cfg2.profiles.get("bravo").unwrap().color_scheme, "dracula");
        assert_eq!(cfg2.profiles.get("alpha").unwrap().color_scheme, "nord");
    }

    /// A profile on tililix-light is written and read back; one with no theme key is tililix.
    #[test]
    fn tililix_light_persists_and_a_missing_theme_means_tililix() {
        let mut cfg = Config::default();
        let profile = crate::profile::Profile {
            color_scheme: crate::color_scheme::DEFAULT_LIGHT_SCHEME.to_string(),
            ..crate::profile::Profile::default()
        };
        cfg.profiles.insert(cfg.default_profile.clone(), profile);
        let written = Config::write_profiles_to_toml(
            "",
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        let (back, warnings) = Config::from_toml(&written);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            back.profiles[&back.default_profile].color_scheme,
            "tililix-light"
        );
        let (bare, _) = Config::from_toml("[profiles.default]\nfont_size = 12.0\n");
        assert_eq!(
            bare.profiles["default"].color_scheme,
            crate::color_scheme::DEFAULT_SCHEME
        );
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
        )
        .unwrap();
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
        )
        .unwrap();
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
            in_window_sound = false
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
                in_window_sound: false,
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
    fn the_writer_replaces_an_old_bell_mode_string_with_the_bell_table() {
        let existing = "[profiles.dev.notifications]\nbell = \"visual\"\n";
        let (mut cfg, _) = Config::from_toml(existing);
        let n = &mut cfg.profiles.get_mut("dev").unwrap().notifications;
        n.sound = SoundChoice::File("/srv/u/ding.oga".into());
        n.bell.sound = SoundChoice::File("/srv/u/bell.oga".into());
        let toml_str = Config::write_profiles_to_toml(
            existing,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        let (parsed, warnings) = Config::from_toml(&toml_str);
        assert!(warnings.is_empty(), "{warnings:?}\n{toml_str}");
        assert_eq!(
            parsed.profiles["dev"].notifications, cfg.profiles["dev"].notifications,
            "{toml_str}"
        );

        // An old string with nothing to replace it goes too.
        let (cfg, _) = Config::from_toml(existing);
        let toml_str = Config::write_profiles_to_toml(
            existing,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        assert!(!toml_str.contains("visual"), "{toml_str}");
    }

    #[test]
    fn the_old_bell_mode_string_hands_its_comment_to_the_bell_table() {
        let existing = "[profiles.dev.notifications]\n# keep me\nbell = \"visual\" # and me\n\n\
                        [profiles.other]\nfont_size = 12\n";
        let write = |cfg: &Config| {
            Config::write_profiles_to_toml(
                existing,
                &cfg.default_profile,
                &cfg.profile_order,
                &cfg.profiles,
            )
            .unwrap()
        };
        let (mut cfg, _) = Config::from_toml(existing);
        cfg.profiles
            .get_mut("dev")
            .unwrap()
            .notifications
            .bell
            .sound = SoundChoice::File("/srv/u/bell.oga".into());
        let toml_str = write(&cfg);
        assert!(
            toml_str.contains("# keep me\n# and me\n[profiles.dev.notifications.bell]"),
            "{toml_str}"
        );
        assert!(!toml_str.contains("visual"), "{toml_str}");
        let (parsed, warnings) = Config::from_toml(&toml_str);
        assert!(warnings.is_empty(), "{warnings:?}\n{toml_str}");
        assert_eq!(parsed.profiles["dev"], cfg.profiles["dev"], "{toml_str}");

        // A bell table left at its defaults is not written: the comment
        // stays where the old string was, above the next header.
        let (cfg, _) = Config::from_toml(existing);
        let toml_str = write(&cfg);
        let comment = toml_str.find("# keep me\n# and me\n");
        assert!(
            comment.is_some_and(|c| toml_str[c..].contains("[profiles.other]")),
            "{toml_str}"
        );
        assert!(!toml_str.contains("visual"), "{toml_str}");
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
                    flash: false,
                    indicator: false,
                },
                progress: false,
                in_window_sound: false,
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
        )
        .unwrap();
        for needle in [
            "[profiles.\"Quiet One\".notifications]",
            "[profiles.\"Quiet One\".notifications.bell]",
            "[profiles.\"bell only\".notifications.bell]",
            "sound = \"none\"",
            "flash = false",
            "indicator = false",
            "sound = \"theme:bell\"",
            "in_window_sound = false",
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
            )
            .unwrap();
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
        )
        .unwrap();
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
        )
        .unwrap();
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

    #[test]
    fn an_order_change_sets_only_the_profile_order_flag() {
        let mut a = Config::default();
        for name in ["a", "b"] {
            a.add_profile(name.to_string(), crate::profile::Profile::default())
                .unwrap();
        }
        let mut moved = a.clone();
        assert!(moved.move_profile(1, 0));
        assert_eq!(a.diff(&moved), ConfigChange::PROFILE_ORDER);
        let mut added = a.clone();
        added
            .add_profile("c".to_string(), crate::profile::Profile::default())
            .unwrap();
        // A new profile also brings its notification settings, so the diff
        // carries NOTIFICATIONS too; what matters is that it still recolours.
        assert!(
            a.diff(&added)
                .contains(ConfigChange::PROFILES | ConfigChange::PROFILE_ORDER),
            "a new profile still recolours"
        );
    }

    #[test]
    fn a_moved_order_rewrites_only_the_order_line() {
        let existing = "default_profile = \"a\"\n\
                        profile_order = [\"a\", \"b\", \"c\"]\n\n\
                        [profiles.a]\ncolor_scheme = \"nord\"\n\n\
                        [profiles.b]\ncolor_scheme = \"dracula\"\n\n\
                        [profiles.c]\ncolor_scheme = \"nord\"\n";
        let (mut cfg, warnings) = Config::from_toml(existing);
        assert!(warnings.is_empty(), "{warnings:?}");
        let write = |text: &str, cfg: &Config| {
            Config::write_profiles_to_toml(
                text,
                &cfg.default_profile,
                &cfg.profile_order,
                &cfg.profiles,
            )
            .unwrap()
        };
        let baseline = write(existing, &cfg);
        assert!(cfg.move_profile(2, 0));
        let text = write(&baseline, &cfg);
        assert_eq!(
            text,
            baseline.replace(
                "profile_order = [\"a\", \"b\", \"c\"]",
                "profile_order = [\"c\", \"a\", \"b\"]"
            ),
            "the tables stay where they are"
        );
        let (reloaded, warnings) = Config::from_toml(&text);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(reloaded.ordered_profile_names(), ["c", "a", "b"]);
    }

    // -----------------------------------------------------------------------
    // Global notification settings
    // -----------------------------------------------------------------------

    use crate::notify::{AccentColor, GlobalNotificationSettings, Routing, ToastPosition};

    #[test]
    fn global_notifications_parse_and_default() {
        let (cfg, warnings) = Config::from_toml(
            "[notifications]\ntoast_position = \"bottom-left\"\nrouting = \"system-only\"\n\
             accent_color = \"bright-blue\"",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            cfg.notifications,
            GlobalNotificationSettings {
                toast_position: ToastPosition::BottomLeft,
                routing: Routing::SystemOnly,
                accent_color: AccentColor::BrightBlue,
            }
        );
        assert_eq!(Config::from_toml("").0.notifications, Default::default());
    }

    #[test]
    fn accent_auto_is_the_default_and_system_parses() {
        assert_eq!(
            Config::from_toml("").0.notifications.accent_color,
            AccentColor::Auto
        );
        for (raw, want) in [
            ("auto", AccentColor::Auto),
            ("system", AccentColor::System),
            ("green", AccentColor::Green),
        ] {
            let (cfg, warnings) =
                Config::from_toml(&format!("[notifications]\naccent_color = \"{raw}\""));
            assert!(warnings.is_empty(), "{raw}: {warnings:?}");
            assert_eq!(cfg.notifications.accent_color, want, "{raw}");
        }
    }

    #[test]
    fn the_writer_omits_auto_and_writes_every_other_accent() {
        for accent_color in AccentColor::ALL {
            let settings = GlobalNotificationSettings {
                accent_color,
                ..Default::default()
            };
            let text = Config::write_notifications_to_toml("", &settings).unwrap();
            if accent_color == AccentColor::Auto {
                assert!(!text.contains("accent_color"), "{text}");
            } else {
                assert!(
                    text.contains(&format!(
                        "accent_color = \"{}\"",
                        accent_color.as_config_str()
                    )),
                    "{text}"
                );
            }
            assert_eq!(Config::from_toml(&text).0.notifications, settings, "{text}");
        }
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
            ("accent_color", "Green"),
            ("accent_color", "black"),
            ("accent_color", "#00ff00"),
            ("accent_color", "Auto"),
            ("accent_color", "theme"),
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
        let accents = [AccentColor::Auto, AccentColor::System, AccentColor::Green];
        for toast_position in ToastPosition::ALL {
            for (routing, accent_color) in Routing::ALL.into_iter().zip(accents) {
                let settings = GlobalNotificationSettings {
                    toast_position,
                    routing,
                    accent_color,
                };
                let text = Config::write_notifications_to_toml(existing, &settings).unwrap();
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
                    Config::write_notifications_to_toml(&text, &settings).unwrap(),
                    text,
                    "idempotent"
                );
            }
        }
        let text = Config::write_notifications_to_toml(existing, &Default::default()).unwrap();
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
                )
                .unwrap(),
                &cfg.notifications,
            )
            .unwrap()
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
        let mut c = a.clone();
        c.notifications.accent_color = AccentColor::Blue;
        assert_eq!(a.diff(&c), ConfigChange::NOTIFICATIONS_GLOBAL);
    }

    #[test]
    fn background_blur_defaults_on_and_is_written_only_when_off() {
        let (cfg, warnings) = Config::from_toml("");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(cfg.appearance.background_blur);
        let (cfg, warnings) = Config::from_toml("[appearance]\nbackground_blur = false\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!cfg.appearance.background_blur);
        let (cfg, warnings) = Config::from_toml("[appearance]\nbackground_blur = 1\n");
        assert!(
            cfg.appearance.background_blur,
            "a bad value keeps the default"
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");

        let mut appearance = AppearanceConfig::default();
        let text = Config::write_appearance_to_toml("", &appearance).unwrap();
        assert!(!text.contains("background_blur"), "{text}");
        appearance.background_blur = false;
        let text = Config::write_appearance_to_toml("", &appearance).unwrap();
        assert!(text.contains("background_blur = false"), "{text}");
        assert!(!Config::from_toml(&text).0.appearance.background_blur);
    }

    #[test]
    fn pane_feedback_switches_default_on_and_parse_independently() {
        let (cfg, warnings) = Config::from_toml("");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(cfg.appearance.size_hint && cfg.appearance.copy_toast);
        assert!(cfg.appearance.link_target);
        let (cfg, warnings) = Config::from_toml("[appearance]\nsize_hint = false\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!cfg.appearance.size_hint);
        assert!(cfg.appearance.copy_toast && cfg.appearance.link_target);
        let (cfg, warnings) = Config::from_toml("[appearance]\nlink_target = false\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!cfg.appearance.link_target);
        assert!(cfg.appearance.size_hint && cfg.appearance.copy_toast);
        let (cfg, warnings) = Config::from_toml("[appearance]\ncopy_toast = \"no\"\n");
        assert!(cfg.appearance.copy_toast, "a bad value keeps the default");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn appearance_round_trips_through_its_writer() {
        let existing = "# mine\n[appearance]\ncontext_border = true\nbackground_opacity = 0.5\n\n\
                        [future]\nkey = 1\n\n[profiles.dev]\ncolor_scheme = \"nord\"\n";
        let edited = AppearanceConfig {
            context_border: false,
            background_opacity: 0.73,
            background_blur: false,
            unfocused_text_transparency: 0.35,
            unfocused_text_desaturation: 1.0,
            size_hint: false,
            copy_toast: false,
            link_target: false,
        };
        let text = Config::write_appearance_to_toml(existing, &edited).unwrap();
        let (parsed, _) = Config::from_toml(&text);
        assert_eq!(parsed.appearance, edited, "{text}");
        assert!(
            text.contains("# mine") && text.contains("[future]"),
            "{text}"
        );
        assert_eq!(parsed.profiles["dev"].color_scheme, "nord", "{text}");
        assert_eq!(text.matches("[appearance]").count(), 1, "{text}");
        assert_eq!(
            Config::write_appearance_to_toml(&text, &edited).unwrap(),
            text,
            "idempotent"
        );
        let text =
            Config::write_appearance_to_toml(existing, &AppearanceConfig::default()).unwrap();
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
    fn clipboard_policies_parse_with_defaults_and_warnings() {
        use crate::clipboard::{ClipboardConfig, ClipboardPolicy};
        let (cfg, warnings) = Config::from_toml("");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(cfg.clipboard, ClipboardConfig::default());
        let (cfg, warnings) =
            Config::from_toml("[clipboard]\nwrite = \"deny\"\nread = \"allow\"\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            cfg.clipboard,
            ClipboardConfig {
                write: ClipboardPolicy::Deny,
                read: ClipboardPolicy::Allow
            }
        );
        let (cfg, warnings) = Config::from_toml("[clipboard]\nwrite = \"never\"\nread = 3\n");
        assert_eq!(
            cfg.clipboard,
            ClipboardConfig::default(),
            "bad values keep the defaults"
        );
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            warnings.iter().all(|w| matches!(
                w,
                ConfigWarning::InvalidValue { section, .. } if section == "clipboard"
            )),
            "{warnings:?}"
        );
    }

    #[test]
    fn prompt_on_close_multiple_tabs_defaults_on_and_parses_alone() {
        let (cfg, warnings) = Config::from_toml("");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(cfg.behavior.prompt_on_close_multiple_tabs);
        let (cfg, warnings) =
            Config::from_toml("[behavior]\nprompt_on_close_multiple_tabs = false\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!cfg.behavior.prompt_on_close_multiple_tabs);
        assert!(
            cfg.behavior.prompt_on_close_process,
            "the other key keeps its default"
        );
        let (cfg, warnings) = Config::from_toml("[behavior]\nprompt_on_close_multiple_tabs = 0\n");
        assert!(
            cfg.behavior.prompt_on_close_multiple_tabs,
            "a bad value keeps the default"
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn cycle_tabs_by_recent_use_defaults_on_and_parses() {
        let (cfg, warnings) = Config::from_toml("");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(cfg.behavior.cycle_tabs_by_recent_use);
        let (cfg, warnings) = Config::from_toml("[behavior]\ncycle_tabs_by_recent_use = false\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!cfg.behavior.cycle_tabs_by_recent_use);
        assert!(
            cfg.behavior.prompt_on_close_process && cfg.behavior.prompt_on_close_multiple_tabs,
            "the other keys keep their defaults"
        );
        let (cfg, warnings) = Config::from_toml("[behavior]\ncycle_tabs_by_recent_use = \"no\"\n");
        assert!(
            cfg.behavior.cycle_tabs_by_recent_use,
            "a bad value keeps the default"
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn the_recent_cycling_key_round_trips_through_its_writer() {
        let off = BehaviorConfig {
            cycle_tabs_by_recent_use: false,
            ..BehaviorConfig::default()
        };
        let text = Config::write_behavior_to_toml("", &off).unwrap();
        assert_eq!(text.trim(), "[behavior]\ncycle_tabs_by_recent_use = false");
        assert_eq!(Config::from_toml(&text).0.behavior, off);
        let text = Config::write_behavior_to_toml(&text, &BehaviorConfig::default()).unwrap();
        assert!(
            !text.contains("[behavior]"),
            "defaults write no table: {text}"
        );
    }

    #[test]
    fn a_recent_cycling_edit_is_a_behavior_change() {
        let mut edited = Config::default();
        edited.behavior.cycle_tabs_by_recent_use = false;
        assert_eq!(Config::default().diff(&edited), ConfigChange::BEHAVIOR);
    }

    #[test]
    fn prompt_on_close_process_defaults_on_and_parses() {
        let (cfg, warnings) = Config::from_toml("");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(cfg.behavior.prompt_on_close_process);
        let (cfg, warnings) = Config::from_toml("[behavior]\nprompt_on_close_process = false\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!cfg.behavior.prompt_on_close_process);
        let (cfg, warnings) = Config::from_toml("[behavior]\nprompt_on_close_process = \"no\"\n");
        assert!(
            cfg.behavior.prompt_on_close_process,
            "a bad value keeps the default"
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn the_behavior_table_round_trips_through_its_writer() {
        let existing =
            "# mine\n[behavior]\nprompt_on_close_process = true # keep me\n\n[future]\nkey = 1\n";
        let off = BehaviorConfig {
            prompt_on_close_process: false,
            prompt_on_close_multiple_tabs: false,
            cycle_tabs_by_recent_use: false,
        };
        let text = Config::write_behavior_to_toml(existing, &off).unwrap();
        assert_eq!(Config::from_toml(&text).0.behavior, off, "{text}");
        assert!(
            text.contains("# mine") && text.contains("[future]"),
            "{text}"
        );
        assert_eq!(text.matches("[behavior]").count(), 1, "{text}");
        assert_eq!(
            Config::write_behavior_to_toml(&text, &off).unwrap(),
            text,
            "idempotent"
        );
        let text = Config::write_behavior_to_toml(
            "[behavior]\nprompt_on_close_process = false\n",
            &BehaviorConfig::default(),
        )
        .unwrap();
        assert!(
            !text.contains("[behavior]"),
            "defaults write no table: {text}"
        );
        assert!(Config::from_toml(&text).0.behavior.prompt_on_close_process);
        let tabs_only = BehaviorConfig {
            prompt_on_close_multiple_tabs: false,
            ..BehaviorConfig::default()
        };
        let text = Config::write_behavior_to_toml("", &tabs_only).unwrap();
        assert_eq!(
            text.trim(),
            "[behavior]\nprompt_on_close_multiple_tabs = false",
            "{text}"
        );
        assert_eq!(Config::from_toml(&text).0.behavior, tabs_only);
    }

    #[test]
    fn a_behavior_edit_is_its_own_change() {
        let mut edited = Config::default();
        edited.behavior.prompt_on_close_process = false;
        assert_eq!(Config::default().diff(&edited), ConfigChange::BEHAVIOR);
    }

    #[test]
    fn the_clipboard_table_round_trips_through_its_writer() {
        use crate::clipboard::{ClipboardConfig, ClipboardPolicy};
        let existing = "# mine\n[clipboard]\nread = \"ask\" # keep me\n\n[future]\nkey = 1\n";
        let edited = ClipboardConfig {
            write: ClipboardPolicy::Deny,
            read: ClipboardPolicy::Allow,
        };
        let text = Config::write_clipboard_to_toml(existing, &edited).unwrap();
        assert_eq!(Config::from_toml(&text).0.clipboard, edited, "{text}");
        assert!(
            text.contains("# mine") && text.contains("[future]"),
            "{text}"
        );
        assert_eq!(text.matches("[clipboard]").count(), 1, "{text}");
        assert_eq!(
            Config::write_clipboard_to_toml(&text, &edited).unwrap(),
            text,
            "idempotent"
        );
        let text = Config::write_clipboard_to_toml("", &ClipboardConfig::default()).unwrap();
        assert!(
            !text.contains("[clipboard]"),
            "defaults write no table: {text}"
        );
    }

    #[test]
    fn a_clipboard_edit_sets_only_its_flag() {
        let a = Config::default();
        let mut b = a.clone();
        b.clipboard.read = crate::clipboard::ClipboardPolicy::Deny;
        assert_eq!(a.diff(&b), ConfigChange::CLIPBOARD);
        let mut c = a.clone();
        c.clipboard.write = crate::clipboard::ClipboardPolicy::Ask;
        assert_eq!(a.diff(&c), ConfigChange::CLIPBOARD);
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
            let text = save_all(existing, &cfg).unwrap();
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

    // -----------------------------------------------------------------------
    // In-place editing of a hand-written config.toml
    // -----------------------------------------------------------------------

    /// Runs the writers in the order the app saves with.
    fn save_all(existing: &str, cfg: &Config) -> Result<String, ConfigWriteError> {
        let text = Config::write_profiles_to_toml(
            existing,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )?;
        let text = Config::write_notifications_to_toml(&text, &cfg.notifications)?;
        let text = Config::write_appearance_to_toml(&text, &cfg.appearance)?;
        let text = Config::write_clipboard_to_toml(&text, &cfg.clipboard)?;
        Config::write_behavior_to_toml(&text, &cfg.behavior)
    }

    /// A config whose every owned section differs from the defaults.
    fn edited_config() -> Config {
        let mut cfg = Config::default();
        let dev = crate::profile::Profile {
            color_scheme: "nord".to_string(),
            font_size: 13.5,
            context_tint: 0.4,
            icon: Some("utilities-terminal".to_string()),
            notifications: NotificationSettings {
                bell: BellSettings {
                    sound: SoundChoice::None,
                    flash: false,
                    indicator: false,
                },
                progress: false,
                ..Default::default()
            },
            ..crate::profile::Profile::default()
        };
        cfg.add_profile("dev".to_string(), dev).unwrap();
        cfg.add_profile("ops box".to_string(), crate::profile::Profile::default())
            .unwrap();
        cfg.set_default_profile("ops box").unwrap();
        cfg.set_profile_order(vec!["ops box".to_string(), "dev".to_string()]);
        cfg.notifications = GlobalNotificationSettings {
            toast_position: ToastPosition::BottomCenter,
            routing: Routing::SystemOnly,
            accent_color: AccentColor::Magenta,
        };
        cfg.appearance = AppearanceConfig {
            context_border: false,
            background_opacity: 0.73,
            background_blur: false,
            unfocused_text_transparency: 0.35,
            unfocused_text_desaturation: 1.0,
            size_hint: false,
            copy_toast: false,
            link_target: false,
        };
        cfg.clipboard = crate::clipboard::ClipboardConfig {
            write: crate::clipboard::ClipboardPolicy::Ask,
            read: crate::clipboard::ClipboardPolicy::Deny,
        };
        cfg.behavior = BehaviorConfig {
            prompt_on_close_process: false,
            prompt_on_close_multiple_tabs: false,
            cycle_tabs_by_recent_use: false,
        };
        cfg
    }

    /// Asserts `text` loads cleanly into exactly the saved parts of `cfg`.
    fn assert_saved(text: &str, cfg: &Config) {
        let (parsed, warnings) = Config::from_toml(text);
        assert!(warnings.is_empty(), "{warnings:?}\n{text}");
        assert_eq!(parsed.default_profile, cfg.default_profile, "{text}");
        assert_eq!(parsed.profile_order, cfg.profile_order, "{text}");
        assert_eq!(parsed.profiles, cfg.profiles, "{text}");
        assert_eq!(parsed.notifications, cfg.notifications, "{text}");
        assert_eq!(parsed.appearance, cfg.appearance, "{text}");
        assert_eq!(parsed.clipboard, cfg.clipboard, "{text}");
        assert_eq!(parsed.behavior, cfg.behavior, "{text}");
    }

    #[test]
    fn every_owned_section_round_trips_and_a_second_save_changes_nothing() {
        let cfg = edited_config();
        for existing in ["", "# mine\n[future]\nkey = 1\n"] {
            let once = save_all(existing, &cfg).unwrap();
            assert_saved(&once, &cfg);
            assert_eq!(save_all(&once, &cfg).unwrap(), once, "idempotent");
            let fresh = Config::from_toml("").0;
            let defaults = save_all(&once, &fresh).unwrap();
            assert_saved(&defaults, &fresh);
            for gone in [
                "[appearance]",
                "[notifications]",
                "[clipboard]",
                "dev",
                "ops box",
            ] {
                assert!(!defaults.contains(gone), "{gone}: {defaults}");
            }
        }
    }

    #[test]
    fn dotted_keys_are_edited_where_they_are() {
        let existing = "default_profile = \"dev\"\n\
                        notifications.routing = \"automatic\"\n\
                        appearance.context_border = true\n\
                        profiles.dev.color_scheme = \"nord\"\n\
                        profiles.dev.notifications.bell.flash = false\n";
        let (mut cfg, _) = Config::from_toml(existing);
        cfg.notifications.toast_position = ToastPosition::BottomCenter;
        cfg.notifications.routing = Routing::SystemOnly;
        cfg.appearance.context_border = false;
        cfg.appearance.background_opacity = 0.5;
        cfg.profiles
            .get_mut("dev")
            .unwrap()
            .notifications
            .bell
            .flash = true;
        cfg.profiles.get_mut("dev").unwrap().notifications.desktop = false;
        let text = save_all(existing, &cfg).unwrap();
        assert_saved(&text, &cfg);
        for header in ["[notifications]", "[appearance]", "[profiles"] {
            assert!(!text.contains(header), "no second definition: {text}");
        }
    }

    #[test]
    fn inline_tables_are_edited_in_place() {
        let existing = "default_profile = \"dev\"\n\
                        notifications = { routing = \"automatic\" }\n\
                        appearance = { context_border = true, background_opacity = 0.5 }\n\
                        [profiles]\n\
                        dev = { color_scheme = \"nord\" }\n";
        let (mut cfg, _) = Config::from_toml(existing);
        cfg.notifications.routing = Routing::PreferInWindow;
        cfg.appearance.context_border = false;
        cfg.profiles.get_mut("dev").unwrap().font_size = 15.0;
        cfg.profiles
            .get_mut("dev")
            .unwrap()
            .notifications
            .bell
            .flash = true;
        let text = save_all(existing, &cfg).unwrap();
        assert_saved(&text, &cfg);
        for header in ["[notifications]", "[appearance]", "[profiles.dev"] {
            assert!(!text.contains(header), "no second definition: {text}");
        }
    }

    #[test]
    fn comments_and_unknown_keys_inside_owned_tables_survive() {
        let existing = "# top\ndefault_profile = \"dev\" # pinned\n\n\
                        [appearance]\n# how see-through\nbackground_opacity = 0.5 # half\n\
                        future_look = \"glass\"\n\n\
                        [notifications]\n# where toasts go\nrouting = \"system-only\"\nfuture = 1\n\n\
                        [profiles.dev]\n# my scheme\ncolor_scheme = \"nord\"\nplugin = true\n\n\
                        [profiles.dev.notifications.bell]\n# loud\nflash = true\nfuture = \"x\"\n";
        let (mut cfg, _) = Config::from_toml(existing);
        cfg.appearance.background_opacity = 0.8;
        cfg.notifications.toast_position = ToastPosition::BottomCenter;
        cfg.profiles.get_mut("dev").unwrap().color_scheme = "dracula".to_string();
        let text = save_all(existing, &cfg).unwrap();
        assert_saved(&text, &cfg);
        for kept in [
            "# top",
            "# pinned",
            "# how see-through",
            "# half",
            "future_look = \"glass\"",
            "# where toasts go",
            "future = 1",
            "# my scheme",
            "plugin = true",
            "# loud",
            "future = \"x\"",
        ] {
            assert!(text.contains(kept), "{kept}: {text}");
        }
        let text = save_all(&text, &Config::from_toml("").0).unwrap();
        assert!(
            text.contains("future_look") && text.contains("future = 1"),
            "a reset keeps unknown keys and their tables: {text}"
        );
        for kept in ["# how see-through", "# where toasts go"] {
            assert!(text.contains(kept), "a commented key stays: {text}");
        }
    }

    #[test]
    fn a_comment_above_an_emptied_table_stays_in_place() {
        let fresh = Config::from_toml("").0;
        for (existing, before) in [
            (
                "# look
[appearance]
context_border = false

[future]
k = 1
",
                "[future]",
            ),
            (
                "[future]
k = 1

# look
[appearance]
context_border = false
",
                "",
            ),
        ] {
            let text = save_all(existing, &fresh).unwrap();
            assert!(!text.contains("[appearance]"), "{text}");
            let at = text.find("# look").expect("comment kept");
            assert!(text[at..].contains(before), "{text}");
            assert_saved(&text, &fresh);
        }
    }

    #[test]
    fn a_top_level_array_of_arrays_is_not_mistaken_for_a_table() {
        let existing = "matrix = [\n  [1, 2],\n  [\"appearance\"],\n]\n\n\
                        [appearance]\ncontext_border = true\n";
        let cfg = edited_config();
        let text = save_all(existing, &cfg).unwrap();
        assert_saved(&text, &cfg);
        let table: toml::Table = toml::from_str(&text).unwrap();
        let original: toml::Table = toml::from_str(existing).unwrap();
        assert_eq!(table["matrix"], original["matrix"], "{text}");
        assert!(text.contains("matrix = [\n  [1, 2],\n  [\"appearance\"],\n]"));
    }

    #[test]
    fn an_unparsable_config_is_refused_by_every_writer() {
        let cfg = edited_config();
        // The last is valid TOML 1.1 that the loader's parser rejects; the
        // loader fell back to defaults, so writing would wipe the file.
        for broken in ["[broken", "a = 1\na = 2\n", "a = {\n  b = 1 }\n"] {
            assert!(
                matches!(
                    Config::write_profiles_to_toml(
                        broken,
                        &cfg.default_profile,
                        &cfg.profile_order,
                        &cfg.profiles,
                    ),
                    Err(ConfigWriteError::InvalidExisting(_))
                ),
                "{broken:?}"
            );
            assert!(Config::write_notifications_to_toml(broken, &cfg.notifications).is_err());
            assert!(Config::write_appearance_to_toml(broken, &cfg.appearance).is_err());
            assert!(Config::write_clipboard_to_toml(broken, &cfg.clipboard).is_err());
            assert!(Config::write_behavior_to_toml(broken, &cfg.behavior).is_err());
        }
    }

    #[test]
    fn an_owned_key_holding_a_non_table_is_refused() {
        let cfg = edited_config();
        for existing in [
            "appearance = 3\n",
            "notifications = 3\n",
            "clipboard = 3\n",
            "profiles = 3\n",
        ] {
            assert!(save_all(existing, &cfg).is_err(), "{existing}");
        }
    }

    #[test]
    fn a_write_error_reads_as_a_plain_sentence() {
        let not_a_table = ConfigWriteError::NotATable("profiles.dev.notifications.bell".into());
        assert_eq!(
            not_a_table.plain_reason(),
            "config.toml has an unexpected value for profiles.dev.notifications.bell \
             (a table was expected)"
        );
        let invalid = ConfigWriteError::InvalidExisting(
            "TOML parse error at line 1, column 8\n  |\n1 | [broken\n".into(),
        );
        assert_eq!(
            invalid.plain_reason(),
            "config.toml is not valid TOML (TOML parse error at line 1, column 8)"
        );
    }

    #[test]
    fn a_non_table_names_its_key_as_written_in_toml() {
        let mut cfg = Config::default();
        cfg.profiles
            .insert("my dev".into(), crate::profile::Profile::default());
        let existing = "[profiles.\"my dev\"]\nnotifications = 3\n";
        assert_eq!(
            save_all(existing, &cfg),
            Err(ConfigWriteError::NotATable(
                "profiles.\"my dev\".notifications".into()
            ))
        );
        assert_eq!(
            save_all("appearance = 3\n", &Config::default()),
            Err(ConfigWriteError::NotATable("appearance".into()))
        );
    }

    #[test]
    fn a_non_finite_float_is_never_written() {
        let existing = "[appearance]\nbackground_opacity = 0.5\n\n\
                        [profiles.dev]\ncolor_scheme = \"nord\"\nfont_size = 14.0\n";
        let (mut cfg, _) = Config::from_toml(existing);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            cfg.appearance.background_opacity = bad;
            cfg.appearance.unfocused_text_transparency = bad;
            cfg.appearance.unfocused_text_desaturation = bad;
            let dev = cfg.profiles.get_mut("dev").unwrap();
            dev.font_size = bad;
            dev.context_tint = bad as f32;
            let text = save_all(existing, &cfg).unwrap();
            let (parsed, warnings) = Config::from_toml(&text);
            assert!(warnings.is_empty(), "{warnings:?}\n{text}");
            assert!(!text.contains("nan") && !text.contains("inf"), "{text}");
            assert_eq!(
                parsed.appearance.background_opacity, 0.5,
                "the old value stays"
            );
            assert_eq!(
                parsed.profiles["dev"].font_size, 14.0,
                "the old value stays"
            );
        }
    }

    #[test]
    fn a_deleted_profile_leaves_the_file() {
        let existing = "[profiles.dev]\ncolor_scheme = \"nord\"\n\n\
                        [profiles.old]\ncolor_scheme = \"nord\"\n\n\
                        [profiles.old.notifications.bell]\nflash = true\n";
        let (mut cfg, _) = Config::from_toml(existing);
        cfg.delete_profile("old").unwrap();
        let text = save_all(existing, &cfg).unwrap();
        assert_saved(&text, &cfg);
        assert!(!text.contains("old"), "{text}");
    }

    // -----------------------------------------------------------------------
    // Ligatures and font features
    // -----------------------------------------------------------------------

    #[test]
    fn ligatures_are_read_per_profile_and_on_by_default() {
        let (cfg, warnings) = Config::from_toml(
            "default_profile = \"plain\"\n[profiles.plain]\nligatures = false\n\n[profiles.fancy]\ncolor_scheme = \"nord\"\n",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!cfg.profiles["plain"].ligatures, "written off");
        assert!(cfg.profiles["fancy"].ligatures, "on by default");
    }

    #[test]
    fn a_non_boolean_ligatures_warns_and_stays_on() {
        let (cfg, warnings) =
            Config::from_toml("default_profile = \"dev\"\n[profiles.dev]\nligatures = \"no\"\n");
        assert!(cfg.profiles["dev"].ligatures);
        assert!(
            matches!(&warnings[..], [ConfigWarning::InvalidValue { section, key, .. }]
                if section == "profiles.dev" && key == "ligatures"),
            "{warnings:?}"
        );
    }

    /// A tag the tests know to be valid.
    fn tag(s: &str) -> crate::profile::FeatureTag {
        crate::profile::FeatureTag::parse(s).expect("a valid tag")
    }

    #[test]
    fn font_features_are_read_as_switches() {
        let (cfg, warnings) = Config::from_toml(
            "default_profile = \"dev\"\n[profiles.dev.font_features]\nss01 = true\nzero = false\ncalt = false\n",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        let want: std::collections::BTreeMap<_, _> = [
            (tag("calt"), false),
            (tag("ss01"), true),
            (tag("zero"), false),
        ]
        .into();
        assert_eq!(
            cfg.profiles["dev"].font_features, want,
            "ligature tags written here are kept too"
        );
        let (plain, _) = Config::from_toml("[profiles.dev]\ncolor_scheme = \"nord\"\n");
        assert!(
            plain.profiles["dev"].font_features.is_empty(),
            "none written = font defaults"
        );
    }

    #[test]
    fn a_font_features_value_that_is_not_a_table_warns() {
        let (cfg, warnings) = Config::from_toml(
            "default_profile = \"dev\"\n[profiles.dev]\nfont_features = \"ss01\"\n",
        );
        assert!(cfg.profiles["dev"].font_features.is_empty());
        assert!(
            matches!(&warnings[..], [ConfigWarning::InvalidValue { section, key, .. }]
                if section == "profiles.dev.font_features" && key.is_empty()),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_non_boolean_switch_warns_and_is_dropped() {
        let (cfg, warnings) = Config::from_toml(
            "default_profile = \"dev\"\n[profiles.dev.font_features]\nss01 = 1\nzero = true\n",
        );
        assert_eq!(
            cfg.profiles["dev"].font_features,
            [(tag("zero"), true)].into()
        );
        assert!(
            matches!(&warnings[..], [ConfigWarning::InvalidValue { section, key, message }]
                if section == "profiles.dev.font_features"
                    && key == "ss01"
                    && message.contains("boolean")),
            "{warnings:?}"
        );
    }

    /// Feature text from the file never reaches Pango unvalidated, and a key
    /// that is not a tag cannot write escape sequences to the terminal that
    /// `tililix check` prints to.
    #[test]
    fn malformed_feature_tags_warn_and_are_dropped() {
        let bad = [
            "ss 1",
            "ss01,liga",
            "a=b1",
            "ss\"1",
            "ssé1",
            "ss0",
            "ss011",
            "",
            "\u{1b}[31m",
            "liga 0",
            "ss01\n",
        ];
        let mut text =
            String::from("default_profile = \"dev\"\n[profiles.dev.font_features]\nzero = true\n");
        for key in bad {
            text.push_str(&format!("{} = true\n", toml_edit::Key::new(key)));
        }
        let (cfg, warnings) = Config::from_toml(&text);
        assert_eq!(
            cfg.profiles["dev"].font_features,
            [(tag("zero"), true)].into()
        );
        assert_eq!(warnings.len(), bad.len(), "{warnings:?}");
        for warning in &warnings {
            let line = warning.to_string();
            assert!(line.starts_with("[profiles.dev.font_features] "), "{line}");
            assert!(!line.chars().any(char::is_control), "escaped: {line:?}");
        }
    }

    #[test]
    fn past_the_cap_the_first_switches_by_tag_are_kept() {
        let tags: Vec<String> = (1..=20)
            .map(|n| format!("ss{n:02}"))
            .chain((1..=11).map(|n| format!("cv{n:02}")))
            .collect();
        let mut text = String::from("default_profile = \"dev\"\n[profiles.dev.font_features]\n");
        for t in &tags {
            text.push_str(&format!("{t} = true\n"));
        }
        let (cfg, warnings) = Config::from_toml(&text);
        let kept = &cfg.profiles["dev"].font_features;
        assert_eq!(kept.len(), crate::profile::MAX_FONT_FEATURES);
        assert!(kept.contains_key(&tag("cv11")) && kept.contains_key(&tag("ss18")));
        assert!(!kept.contains_key(&tag("ss19")) && !kept.contains_key(&tag("ss20")));
        assert!(
            matches!(&warnings[..], [ConfigWarning::InvalidValue { section, message, .. }]
                if section == "profiles.dev.font_features" && message.contains("ss19, ss20")),
            "{warnings:?}"
        );
    }

    #[test]
    fn ligatures_off_is_written_and_on_is_not() {
        let mut cfg = Config::default();
        let plain = crate::profile::Profile {
            ligatures: false,
            ..Default::default()
        };
        cfg.add_profile("plain".to_string(), plain).unwrap();
        cfg.add_profile("fancy".to_string(), crate::profile::Profile::default())
            .unwrap();
        let text = Config::write_profiles_to_toml(
            "",
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        let (parsed, warnings) = Config::from_toml(&text);
        assert!(warnings.is_empty(), "{warnings:?}\n{text}");
        assert!(!parsed.profiles["plain"].ligatures, "{text}");
        assert!(parsed.profiles["fancy"].ligatures, "{text}");
        assert_eq!(
            text.matches("ligatures").count(),
            1,
            "the default is not written: {text}"
        );
    }

    #[test]
    fn font_features_round_trip_through_the_writer() {
        let features: std::collections::BTreeMap<_, _> =
            [(tag("ss01"), true), (tag("zero"), false)].into();
        let mut cfg = Config::default();
        let dev = crate::profile::Profile {
            font_features: features.clone(),
            ..Default::default()
        };
        cfg.add_profile("my dev".to_string(), dev).unwrap();
        cfg.add_profile("plain".to_string(), crate::profile::Profile::default())
            .unwrap();
        let text = Config::write_profiles_to_toml(
            "",
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        let (parsed, warnings) = Config::from_toml(&text);
        assert!(warnings.is_empty(), "{warnings:?}\n{text}");
        assert_eq!(parsed.profiles["my dev"].font_features, features, "{text}");
        assert!(parsed.profiles["plain"].font_features.is_empty(), "{text}");
        assert_eq!(
            text.matches("font_features").count(),
            1,
            "one table, none for the profile without switches: {text}"
        );
    }

    #[test]
    fn a_switch_removed_from_the_profile_leaves_the_file() {
        let existing =
            "[profiles.dev.font_features]\n# my picks\nss01 = true\nzero = true\n\"ss 1\" = true\n";
        let (mut cfg, _) = Config::from_toml(existing);
        cfg.profiles
            .get_mut("dev")
            .unwrap()
            .font_features
            .remove(&tag("zero"));
        let text = Config::write_profiles_to_toml(
            existing,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        assert!(text.contains("ss01 = true"), "{text}");
        assert!(!text.contains("zero"), "{text}");
        assert!(text.contains("# my picks"), "comments stay: {text}");
        assert!(
            text.contains("\"ss 1\" = true"),
            "a key that is not a tag is the user's: {text}"
        );
    }

    #[test]
    fn an_emptied_font_features_table_is_dropped() {
        let existing =
            "[profiles.dev]\ncolor_scheme = \"nord\"\n\n[profiles.dev.font_features]\nss01 = true\n";
        let (mut cfg, _) = Config::from_toml(existing);
        cfg.profiles.get_mut("dev").unwrap().font_features.clear();
        let text = Config::write_profiles_to_toml(
            existing,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        assert!(!text.contains("font_features"), "{text}");
        assert!(!text.contains("ss01"), "{text}");
    }

    #[test]
    fn a_font_features_value_that_is_not_a_table_blocks_only_a_write_into_it() {
        let existing = "[profiles.dev]\nfont_features = \"ss01\"\n";
        let (mut cfg, _) = Config::from_toml(existing);
        let untouched = Config::write_profiles_to_toml(
            existing,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        );
        assert!(
            untouched
                .as_ref()
                .is_ok_and(|t| t.contains("font_features = \"ss01\"")),
            "nothing to write, so other edits still save: {untouched:?}"
        );
        cfg.profiles
            .get_mut("dev")
            .unwrap()
            .font_features
            .insert(tag("ss01"), true);
        assert_eq!(
            Config::write_profiles_to_toml(
                existing,
                &cfg.default_profile,
                &cfg.profile_order,
                &cfg.profiles,
            ),
            Err(ConfigWriteError::NotATable(
                "profiles.dev.font_features".into()
            ))
        );
    }

    #[test]
    fn a_ligature_or_feature_edit_is_a_profile_change() {
        let a = Config::from_toml("[profiles.default]\ncolor_scheme = \"nord\"").0;
        let mut b = a.clone();
        b.profiles.get_mut("default").unwrap().ligatures = false;
        let d = a.diff(&b);
        assert!(d.contains(ConfigChange::PROFILES), "{d:?}");
        assert!(!d.contains(ConfigChange::NOTIFICATIONS), "{d:?}");
        let mut c = a.clone();
        c.profiles
            .get_mut("default")
            .unwrap()
            .font_features
            .insert(tag("ss01"), true);
        assert!(a.diff(&c).contains(ConfigChange::PROFILES));
    }

    #[test]
    fn comments_on_a_removed_switch_stay_in_the_file() {
        let existing = "[profiles.dev.font_features]\n\
                        # about zero\nzero = true # slashed\n\
                        # about ss01\nss01 = true\n\
                        # the last one\ncv01 = true # end\n\n\
                        [profiles.other]\ncolor_scheme = \"nord\"\n";
        let (mut cfg, _) = Config::from_toml(existing);
        let dev = cfg.profiles.get_mut("dev").unwrap();
        dev.font_features.remove(&tag("zero"));
        dev.font_features.remove(&tag("cv01"));
        let text = Config::write_profiles_to_toml(
            existing,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        assert!(!text.contains("zero ="), "{text}");
        assert!(!text.contains("cv01"), "{text}");
        assert!(text.contains("ss01 = true"), "{text}");
        for comment in [
            "# about zero",
            "# slashed",
            "# about ss01",
            "# the last one",
            "# end",
        ] {
            assert!(text.contains(comment), "{comment} is kept: {text}");
        }
        let other = text.find("[profiles.other]").expect("other stays");
        assert!(
            text.find("# end").is_some_and(|end| end < other),
            "a comment stays above the next table: {text}"
        );
        let (reread, _) = Config::from_toml(&text);
        assert_eq!(
            reread.profiles["dev"].font_features,
            [(tag("ss01"), true)].into()
        );
    }

    #[test]
    fn comments_of_an_emptied_font_features_table_stay_in_the_file() {
        let existing = "[profiles.dev.font_features]\n# mine\nss01 = true # on\n";
        let (mut cfg, _) = Config::from_toml(existing);
        cfg.profiles.get_mut("dev").unwrap().font_features.clear();
        let text = Config::write_profiles_to_toml(
            existing,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        assert!(!text.contains("ss01"), "{text}");
        assert!(text.contains("# mine") && text.contains("# on"), "{text}");
    }

    #[test]
    fn font_feature_keys_the_loader_rejects_survive_every_save() {
        let existing = "[profiles.dev.font_features]\n\
                        ss01 = \"on\"\nzero = true\n\"ss 1\" = true\ncv01 = 3\nxx = [1]\n\
                        [profiles.dev.font_features.ss02]\nnested = true\n";
        let kept = [
            "ss01 = \"on\"",
            "\"ss 1\" = true",
            "cv01 = 3",
            "xx = [1]",
            "nested = true",
        ];
        let (mut cfg, _) = Config::from_toml(existing);
        cfg.profiles.get_mut("dev").unwrap().font_features.clear();
        let first = Config::write_profiles_to_toml(
            existing,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        assert!(!first.contains("zero"), "{first}");
        let second = Config::write_profiles_to_toml(
            &first,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        assert_eq!(first, second, "a second save changes nothing");
        for line in kept {
            assert!(second.contains(line), "{line} is the user's: {second}");
        }
    }

    /// A profile name is file text too, so warnings about it are escaped.
    #[test]
    fn a_hostile_profile_name_is_escaped_in_warnings() {
        let text = "[profiles.default]\n\n\
                    [profiles.\"\\u001b[31mevil\\n\"]\nligatures = 1\n\n\
                    [profiles.\"\\u001b[31mevil\\n\".font_features]\n\"bad tag\" = true\nss01 = 1\n";
        let (cfg, warnings) = Config::from_toml(text);
        assert!(
            cfg.profiles.contains_key("\u{1b}[31mevil\n"),
            "{:?}",
            cfg.profiles.keys()
        );
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        for warning in &warnings {
            let line = warning.to_string();
            assert!(line.starts_with("[profiles.\\u{1b}[31mevil\\n"), "{line:?}");
            assert!(!line.chars().any(char::is_control), "escaped: {line:?}");
        }
    }

    // -----------------------------------------------------------------------
    // Custom shaders
    // -----------------------------------------------------------------------

    /// A shader entry the tests know to be valid.
    fn shader(text: &str) -> ShaderPath {
        ShaderPath::parse(text).expect("a valid entry")
    }

    #[test]
    fn custom_shaders_are_read_in_order_with_their_optional_marks() {
        let (cfg, warnings) = Config::from_toml(
            "default_profile = \"dev\"\n[profiles.dev]\n\
             custom_shaders = [\"?~/s/a.glsl\", \"b.glsl\", \"/etc/c.glsl\"]\n\
             custom_shader_animation = \"always\"\n",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        let dev = &cfg.profiles["dev"];
        assert_eq!(
            dev.custom_shaders,
            [
                shader("?~/s/a.glsl"),
                shader("b.glsl"),
                shader("/etc/c.glsl")
            ]
        );
        assert!(dev.custom_shaders[0].optional && !dev.custom_shaders[1].optional);
        assert_eq!(dev.custom_shader_animation, ShaderAnimation::Always);
    }

    #[test]
    fn custom_shaders_accept_a_single_string() {
        let (cfg, warnings) = Config::from_toml(
            "default_profile = \"dev\"\n[profiles.dev]\ncustom_shaders = \"crt.glsl\"\n",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(cfg.profiles["dev"].custom_shaders, [shader("crt.glsl")]);
    }

    #[test]
    fn custom_shaders_default_to_none_animated_when_focused() {
        let (cfg, _) =
            Config::from_toml("default_profile = \"dev\"\n[profiles.dev]\nfont_size = 13\n");
        let dev = &cfg.profiles["dev"];
        assert!(dev.custom_shaders.is_empty());
        assert_eq!(dev.custom_shader_animation, ShaderAnimation::Focused);
        let (legacy, _) = Config::from_toml("");
        let synthesized = &legacy.profiles["default"];
        assert!(synthesized.custom_shaders.is_empty());
        assert_eq!(
            synthesized.custom_shader_animation,
            ShaderAnimation::Focused
        );
    }

    #[test]
    fn custom_shader_animation_reads_true_false_and_always() {
        for (text, want) in [
            ("true", ShaderAnimation::Focused),
            ("false", ShaderAnimation::Off),
            ("\"always\"", ShaderAnimation::Always),
        ] {
            let (cfg, warnings) = Config::from_toml(&format!(
                "default_profile = \"dev\"\n[profiles.dev]\ncustom_shader_animation = {text}\n"
            ));
            assert!(warnings.is_empty(), "{text}: {warnings:?}");
            assert_eq!(cfg.profiles["dev"].custom_shader_animation, want, "{text}");
        }
    }

    #[test]
    fn a_bad_custom_shader_animation_warns_and_keeps_focused() {
        for text in ["\"sometimes\"", "\"Always\"", "1", "[true]"] {
            let (cfg, warnings) = Config::from_toml(&format!(
                "default_profile = \"dev\"\n[profiles.dev]\ncustom_shader_animation = {text}\n"
            ));
            assert_eq!(
                cfg.profiles["dev"].custom_shader_animation,
                ShaderAnimation::Focused,
                "{text}"
            );
            assert!(
                matches!(&warnings[..], [ConfigWarning::InvalidValue { section, key, .. }]
                    if section == "profiles.dev" && key == "custom_shader_animation"),
                "{text}: {warnings:?}"
            );
        }
    }

    #[test]
    fn setting_default_is_off() {
        let (cfg, warnings) = Config::from_toml("");
        assert!(warnings.is_empty());
        assert!(!cfg.profiles[&cfg.default_profile].kitty_file_mediums);
    }

    #[test]
    fn the_setting_round_trips_and_a_bad_value_keeps_the_default() {
        let (on, _) = Config::from_toml("[profiles.work]\nkitty_file_mediums = true\n");
        assert!(on.profiles["work"].kitty_file_mediums);
        for bad in ["\"yes\"", "1", "[true]"] {
            let (cfg, warnings) =
                Config::from_toml(&format!("[profiles.work]\nkitty_file_mediums = {bad}\n"));
            assert!(!cfg.profiles["work"].kitty_file_mediums, "{bad}");
            assert!(
                warnings.iter().any(|w| matches!(w,
                    ConfigWarning::InvalidValue { key, .. } if key == "kitty_file_mediums")),
                "{bad}: {warnings:?}"
            );
        }
    }

    #[test]
    fn the_setting_is_written_only_when_on() {
        let mut cfg = Config::default();
        let on = crate::profile::Profile {
            kitty_file_mediums: true,
            ..Default::default()
        };
        cfg.add_profile("trusted".to_string(), on).unwrap();
        cfg.add_profile("plain".to_string(), crate::profile::Profile::default())
            .unwrap();
        let text = Config::write_profiles_to_toml(
            "",
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        assert_eq!(text.matches("kitty_file_mediums").count(), 1, "{text}");
        let (parsed, warnings) = Config::from_toml(&text);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(parsed.profiles["trusted"].kitty_file_mediums);
        assert!(!parsed.profiles["plain"].kitty_file_mediums);
    }

    /// Adversary: entries that must never reach the loader. A warning names
    /// the entry by position and never echoes its text.
    #[test]
    fn invalid_shader_entries_warn_and_are_dropped() {
        let long = "a".repeat(crate::profile::MAX_SHADER_PATH_BYTES + 1);
        let text = format!(
            "default_profile = \"dev\"\n[profiles.dev]\ncustom_shaders = [\"\", \"?\", \
             \"a\\u0000b.glsl\", \"{long}\", \"~bob/x.glsl\", 7, [\"nested.glsl\"], \"ok.glsl\"]\n"
        );
        let (cfg, warnings) = Config::from_toml(&text);
        assert_eq!(cfg.profiles["dev"].custom_shaders, [shader("ok.glsl")]);
        assert_eq!(warnings.len(), 7, "{warnings:?}");
        for warning in &warnings {
            let line = warning.to_string();
            assert!(
                line.starts_with("[profiles.dev] custom_shaders: entry "),
                "{line}"
            );
            assert!(!line.chars().any(char::is_control), "{line:?}");
            assert!(line.len() < 200, "the entry text is not echoed: {line}");
        }
    }

    /// Adversary: names that would hide, traverse or overflow are dropped with a warning that
    /// never echoes them; paths holding `..` stay paths.
    #[test]
    fn invalid_shader_names_warn_and_are_dropped() {
        let long = "n".repeat(300);
        let text = format!(
            "default_profile = \"dev\"\n[profiles.dev]\ncustom_shaders = [\".hidden\", \"..\", \
             \"?.\", \"{long}\", \"vhs\", \"?cursor_tail\", \"../x.glsl\", \"x.glsl.glsl\"]\n"
        );
        let (cfg, warnings) = Config::from_toml(&text);
        assert_eq!(
            cfg.profiles["dev"].custom_shaders,
            [
                shader("vhs"),
                shader("?cursor_tail"),
                shader("../x.glsl"),
                shader("x.glsl.glsl")
            ]
        );
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        for warning in &warnings {
            let line = warning.to_string();
            assert!(line.len() < 200, "the entry text is not echoed: {line}");
        }
    }

    #[test]
    fn shader_entries_past_sixteen_are_dropped_with_one_warning() {
        for n in [17usize, 1000] {
            let list: Vec<String> = (0..n).map(|i| format!("\"s{i}.glsl\"")).collect();
            let (cfg, warnings) = Config::from_toml(&format!(
                "default_profile = \"dev\"\n[profiles.dev]\ncustom_shaders = [{}]\n",
                list.join(", ")
            ));
            let kept: Vec<&str> = cfg.profiles["dev"]
                .custom_shaders
                .iter()
                .map(|s| s.raw.as_str())
                .collect();
            let want: Vec<String> = (0..16).map(|i| format!("s{i}.glsl")).collect();
            assert_eq!(kept, want, "{n}: the first 16, in order");
            assert!(
                matches!(&warnings[..], [ConfigWarning::InvalidValue { key, message, .. }]
                    if key == "custom_shaders" && message.contains("16")),
                "{n}: {warnings:?}"
            );
        }
    }

    #[test]
    fn a_custom_shaders_value_of_the_wrong_type_warns() {
        for text in ["1", "true", "{ a = \"b.glsl\" }"] {
            let (cfg, warnings) = Config::from_toml(&format!(
                "default_profile = \"dev\"\n[profiles.dev]\ncustom_shaders = {text}\n"
            ));
            assert!(cfg.profiles["dev"].custom_shaders.is_empty(), "{text}");
            assert!(
                matches!(&warnings[..], [ConfigWarning::InvalidValue { section, key, .. }]
                    if section == "profiles.dev" && key == "custom_shaders"),
                "{text}: {warnings:?}"
            );
        }
    }

    #[test]
    fn custom_shaders_writer_round_trip() {
        let mut cfg = Config::default();
        let dev = crate::profile::Profile {
            custom_shaders: vec![
                shader("?~/s/a.glsl"),
                shader("b.glsl"),
                shader("??odd.glsl"),
            ],
            custom_shader_animation: ShaderAnimation::Off,
            ..Default::default()
        };
        let crt = crate::profile::Profile {
            custom_shaders: vec![shader("crt.glsl")],
            custom_shader_animation: ShaderAnimation::Always,
            ..Default::default()
        };
        cfg.add_profile("my dev".to_string(), dev).unwrap();
        cfg.add_profile("crt".to_string(), crt).unwrap();
        cfg.add_profile("plain".to_string(), crate::profile::Profile::default())
            .unwrap();
        let text = Config::write_profiles_to_toml(
            "",
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        assert!(text.contains("custom_shader_animation = false"), "{text}");
        assert!(
            text.contains("custom_shader_animation = \"always\""),
            "{text}"
        );
        assert_eq!(
            text.matches("custom_shaders").count(),
            2,
            "nothing for the profile without shaders: {text}"
        );
        let (parsed, warnings) = Config::from_toml(&text);
        assert!(warnings.is_empty(), "{warnings:?}\n{text}");
        for name in ["my dev", "crt", "plain"] {
            assert_eq!(parsed.profiles[name], cfg.profiles[name], "{name}\n{text}");
        }
    }

    #[test]
    fn the_shader_writer_keeps_comments_and_drops_defaults() {
        let existing = "default_profile = \"dev\"\n[profiles.dev]\n# my shaders\n\
                        custom_shaders = \"crt.glsl\" # the CRT one\n\
                        custom_shader_animation = \"always\"\n";
        let (mut cfg, warnings) = Config::from_toml(existing);
        assert!(warnings.is_empty(), "{warnings:?}");
        let dev = cfg.profiles.get_mut("dev").unwrap();
        dev.custom_shaders.push(shader("glow.glsl"));
        dev.custom_shader_animation = ShaderAnimation::Focused;
        let text = Config::write_profiles_to_toml(
            existing,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        assert!(
            text.contains("# my shaders") && text.contains("# the CRT one"),
            "{text}"
        );
        assert!(
            !text.contains("custom_shader_animation"),
            "the default is not written: {text}"
        );
        let (back, _) = Config::from_toml(&text);
        assert_eq!(
            back.profiles["dev"].custom_shaders,
            [shader("crt.glsl"), shader("glow.glsl")],
            "the single string became the array: {text}"
        );

        let plain = "default_profile = \"dev\"\n[profiles.dev]\ncustom_shaders = [\"crt.glsl\"]\n";
        let (mut cfg, _) = Config::from_toml(plain);
        cfg.profiles.get_mut("dev").unwrap().custom_shaders.clear();
        let text = Config::write_profiles_to_toml(
            plain,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        assert!(
            !text.contains("custom_shaders"),
            "an emptied list goes: {text}"
        );
    }

    #[test]
    fn custom_shader_edits_are_profile_changes() {
        let mut a = Config::default();
        a.add_profile("dev".to_string(), crate::profile::Profile::default())
            .unwrap();
        let mut b = a.clone();
        b.profiles
            .get_mut("dev")
            .unwrap()
            .custom_shaders
            .push(shader("crt.glsl"));
        assert_eq!(a.diff(&b), ConfigChange::PROFILES);
        let mut c = a.clone();
        c.profiles.get_mut("dev").unwrap().custom_shader_animation = ShaderAnimation::Always;
        assert_eq!(a.diff(&c), ConfigChange::PROFILES);
    }

    // -----------------------------------------------------------------------
    // Font weights
    // -----------------------------------------------------------------------

    #[test]
    fn a_default_profile_leaves_both_weights_unset() {
        use crate::profile::{
            DEFAULT_BOLD_WEIGHT, DEFAULT_FONT_WEIGHT, MAX_FONT_WEIGHT, MIN_FONT_WEIGHT,
        };
        let p = crate::profile::Profile::default();
        assert_eq!((p.font_weight, p.font_bold_weight), (None, None));
        assert_eq!(
            (
                MIN_FONT_WEIGHT,
                MAX_FONT_WEIGHT,
                DEFAULT_FONT_WEIGHT,
                DEFAULT_BOLD_WEIGHT
            ),
            (100, 1000, 400, 700)
        );
    }

    /// `[profiles.dev]` holding `body`, parsed: the profile and every warning.
    fn parse_dev_profile(body: &str) -> (crate::profile::Profile, Vec<ConfigWarning>) {
        let (cfg, warnings) = Config::from_toml(&format!(
            "default_profile = \"dev\"\n[profiles.dev]\n{body}"
        ));
        (cfg.profiles["dev"].clone(), warnings)
    }

    #[test]
    fn font_weights_are_read_as_integers() {
        let (dev, warnings) = parse_dev_profile("font_weight = 350\nfont_bold_weight = 600\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            (dev.font_weight, dev.font_bold_weight),
            (Some(350), Some(600))
        );
        let (lighter, warnings) = parse_dev_profile("font_weight = 600\nfont_bold_weight = 350\n");
        assert!(
            warnings.is_empty(),
            "bold lighter than normal is allowed: {warnings:?}"
        );
        assert_eq!(
            (lighter.font_weight, lighter.font_bold_weight),
            (Some(600), Some(350))
        );
    }

    #[test]
    fn font_weights_default_to_unset() {
        let (dev, _) = parse_dev_profile("font_size = 13\n");
        assert_eq!((dev.font_weight, dev.font_bold_weight), (None, None));
        let (legacy, _) = Config::from_toml("");
        let synthesized = &legacy.profiles["default"];
        assert_eq!(
            (synthesized.font_weight, synthesized.font_bold_weight),
            (None, None)
        );
    }

    #[test]
    fn an_out_of_range_font_weight_is_clamped_with_a_warning() {
        for key in ["font_weight", "font_bold_weight"] {
            for (raw, want) in [
                (50_i64, 100_u16),
                (0, 100),
                (-1, 100),
                (1001, 1000),
                (i64::MAX, 1000),
            ] {
                let (dev, warnings) = parse_dev_profile(&format!("{key} = {raw}\n"));
                let got = if key == "font_weight" {
                    dev.font_weight
                } else {
                    dev.font_bold_weight
                };
                assert_eq!(got, Some(want), "{key} = {raw}");
                assert!(
                    matches!(&warnings[..], [ConfigWarning::ReplacedValue { section, key: k, message }]
                        if section == "profiles.dev" && k == key && message.contains(&want.to_string())),
                    "{key} = {raw}: {warnings:?}"
                );
                assert!(!warnings[0].is_error(), "a clamped weight is a warning");
            }
            for edge in [100, 1000] {
                let (_, warnings) = parse_dev_profile(&format!("{key} = {edge}\n"));
                assert!(
                    warnings.is_empty(),
                    "{key} = {edge} is in range: {warnings:?}"
                );
            }
        }
    }

    #[test]
    fn a_clamped_weight_reads_as_a_warning_line() {
        let (_, warnings) = parse_dev_profile("font_weight = 50\n");
        assert_eq!(
            warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
            ["[profiles.dev] font_weight: 50 is outside 100–1000, using 100"]
        );
    }

    #[test]
    fn a_font_weight_that_is_not_an_integer_warns_and_stays_unset() {
        for text in ["350.0", "\"350\"", "\"SemiLight\"", "true", "[350]"] {
            let (dev, warnings) = parse_dev_profile(&format!(
                "font_weight = {text}\nfont_bold_weight = {text}\n"
            ));
            assert_eq!(
                (dev.font_weight, dev.font_bold_weight),
                (None, None),
                "{text}"
            );
            assert_eq!(warnings.len(), 2, "{text}: {warnings:?}");
            assert!(
                warnings.iter().all(|w| matches!(w,
                    ConfigWarning::InvalidValue { section, .. } if section == "profiles.dev")),
                "a wrong type stays an error, like every other key: {text}: {warnings:?}"
            );
        }
    }

    #[test]
    fn font_weights_round_trip_without_defaults() {
        use crate::profile::Profile;
        let mut cfg = Config::default();
        let light = Profile {
            font_weight: Some(350),
            font_bold_weight: Some(600),
            ..Default::default()
        };
        let explicit = Profile {
            font_weight: Some(400),
            font_bold_weight: Some(700),
            ..Default::default()
        };
        cfg.add_profile("light".to_string(), light).unwrap();
        cfg.add_profile("explicit".to_string(), explicit).unwrap();
        cfg.add_profile("plain".to_string(), Profile::default())
            .unwrap();
        let text = Config::write_profiles_to_toml(
            "",
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        for line in [
            "font_weight = 350",
            "font_bold_weight = 600",
            "font_weight = 400",
            "font_bold_weight = 700",
        ] {
            assert!(text.contains(line), "{line}\n{text}");
        }
        assert_eq!(
            text.matches("font_weight").count(),
            2,
            "nothing for the plain profile: {text}"
        );
        let (parsed, warnings) = Config::from_toml(&text);
        assert!(warnings.is_empty(), "{warnings:?}\n{text}");
        for name in ["light", "explicit", "plain"] {
            assert_eq!(parsed.profiles[name], cfg.profiles[name], "{name}\n{text}");
        }
    }

    #[test]
    fn unsetting_weights_removes_their_keys_and_keeps_unknown_ones() {
        let existing = "default_profile = \"dev\"\n[profiles.dev]\nfont_weight = 350\n\
                        font_bold_weight = 600\nfuture_key = \"kept\"\n";
        let (mut cfg, warnings) = Config::from_toml(existing);
        assert!(warnings.is_empty(), "{warnings:?}");
        let dev = cfg.profiles.get_mut("dev").unwrap();
        dev.font_weight = None;
        dev.font_bold_weight = None;
        let text = Config::write_profiles_to_toml(
            existing,
            &cfg.default_profile,
            &cfg.profile_order,
            &cfg.profiles,
        )
        .unwrap();
        for key in ["font_weight", "font_bold_weight"] {
            assert!(!text.contains(key), "{key}\n{text}");
        }
        assert!(
            text.contains("future_key = \"kept\""),
            "an unknown key stays as written: {text}"
        );
    }

    /// A config with the default profile `dev` and a copy whose `dev` went through `edit`.
    fn dev_and_edited(edit: impl FnOnce(&mut crate::profile::Profile)) -> (Config, Config) {
        let mut a = Config::default();
        a.add_profile("dev".to_string(), crate::profile::Profile::default())
            .unwrap();
        let mut b = a.clone();
        edit(b.profiles.get_mut("dev").unwrap());
        (a, b)
    }

    #[test]
    fn a_font_weight_edit_is_a_profile_change() {
        let (a, b) = dev_and_edited(|p| p.font_weight = Some(350));
        assert_eq!(a.diff(&b), ConfigChange::PROFILES);
    }

    #[test]
    fn a_font_bold_weight_edit_is_a_profile_change() {
        let (a, b) = dev_and_edited(|p| p.font_bold_weight = Some(600));
        assert_eq!(a.diff(&b), ConfigChange::PROFILES);
    }

    /// `tililix check` on `[profiles.dev]` holding `body`, uncoloured.
    fn check_dev_profile(body: &str) -> crate::cli::offline::CheckReport {
        use crate::cli::offline::{check, ConfigSource};
        use crate::cli::style::Paint;
        check(
            "config.toml",
            ConfigSource::Text(format!("default_profile = \"dev\"\n[profiles.dev]\n{body}")),
            &crate::ThemeLibrary::default(),
            &[],
            Paint::PLAIN,
            Paint::PLAIN,
        )
    }

    #[test]
    fn the_cli_check_warns_about_a_clamped_weight_and_passes() {
        let report = check_dev_profile("font_weight = 50\nfont_bold_weight = 5000\n");
        assert_eq!(report.code, 0, "{report:?}");
        assert_eq!(
            report.problems,
            [
                "warning: [profiles.dev] font_weight: 50 is outside 100–1000, using 100",
                "warning: [profiles.dev] font_bold_weight: 5000 is outside 100–1000, using 1000",
            ]
        );
        assert_eq!(report.verdict, "config.toml: OK with 2 warnings (0 themes)");
    }

    #[test]
    fn the_cli_check_fails_on_a_weight_of_the_wrong_type() {
        let report = check_dev_profile("font_bold_weight = \"bold\"\n");
        assert_eq!(report.code, 1, "{report:?}");
        assert_eq!(
            report.problems,
            ["error: [profiles.dev] font_bold_weight: expected an integer weight, got string"]
        );
        assert_eq!(report.verdict, "config.toml: 1 error (0 themes)");
    }

    /// Adversary: Pango's bindings panic on an interior NUL, so a family holding one must never
    /// leave the config.
    #[test]
    fn a_font_family_holding_a_nul_warns_and_keeps_the_default() {
        let (dev, warnings) = parse_dev_profile("font_family = \"Fira\\u0000Code\"\n");
        assert_eq!(dev.font_family, "monospace");
        assert!(
            matches!(&warnings[..], [ConfigWarning::InvalidValue { section, key, .. }]
                if section == "profiles.dev" && key == "font_family"),
            "{warnings:?}"
        );
        let (legacy, warnings) = Config::from_toml("[font]\nfamily = \"Fira\\u0000Code\"\n");
        assert_eq!(legacy.profiles["default"].font_family, "monospace");
        assert!(
            warnings.iter().any(|w| matches!(w,
                ConfigWarning::InvalidValue { section, key, .. } if section == "font" && key == "family")),
            "{warnings:?}"
        );
        let (fine, warnings) = parse_dev_profile("font_family = \"Fira Code\"\n");
        assert_eq!(fine.font_family, "Fira Code");
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    /// Adversary: a NUL in the legacy family is one error naming `[font] family`, however many
    /// profiles inherit it; a NUL in a profile's own family falls back like an unset one.
    #[test]
    fn a_nul_family_falls_back_like_an_unset_one_and_warns_once_where_it_was_written() {
        let (cfg, warnings) = Config::from_toml(
            "default_profile = \"a\"\n[font]\nfamily = \"Fira\\u0000Code\"\n\
             [profiles.a]\nfont_size = 11\n[profiles.b]\nfont_size = 12\n",
        );
        assert_eq!(cfg.profiles["a"].font_family, "monospace");
        assert_eq!(cfg.profiles["b"].font_family, "monospace");
        let nul: Vec<_> = warnings
            .iter()
            .filter(|w| w.to_string().contains("NUL"))
            .collect();
        assert!(
            matches!(&nul[..], [ConfigWarning::InvalidValue { section, key, .. }]
                if section == "font" && key == "family"),
            "{warnings:?}"
        );

        let (cfg, warnings) = Config::from_toml(
            "default_profile = \"dev\"\n[font]\nfamily = \"Fira Code\"\n\
             [profiles.dev]\nfont_family = \"Iosevka\\u0000\"\n",
        );
        assert_eq!(
            cfg.profiles["dev"].font_family, "Fira Code",
            "the legacy family applies"
        );
        assert!(
            warnings.iter().any(|w| matches!(w,
                ConfigWarning::InvalidValue { section, key, .. }
                    if section == "profiles.dev" && key == "font_family")),
            "{warnings:?}"
        );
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
