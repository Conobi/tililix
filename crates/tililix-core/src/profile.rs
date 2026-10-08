//! Profile definitions and resolution.
//!
//! A profile is a named set of per-terminal settings: color scheme
//! reference, shell, icon, badge.

use std::collections::{BTreeMap, HashMap};

use crate::color_scheme::{bundled_color_schemes, ColorScheme};
use crate::config::{ConfigWarning, CursorStyle};

/// An OpenType feature tag: exactly 4 ASCII [A-Za-z0-9]. The only way config text reaches Pango.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FeatureTag([u8; 4]);

impl FeatureTag {
    /// `None` unless `s` is exactly four ASCII letters or digits, so no separator, quote,
    /// space or non-ASCII byte can reach a Pango feature string.
    pub fn parse(s: &str) -> Option<Self> {
        let bytes: [u8; 4] = s.as_bytes().try_into().ok()?;
        bytes
            .iter()
            .all(u8::is_ascii_alphanumeric)
            .then_some(Self(bytes))
    }

    /// The tag as HarfBuzz and Pango spell it.
    pub fn bytes(&self) -> [u8; 4] {
        self.0
    }

    /// Always valid: `parse` admits ASCII only.
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).expect("a FeatureTag holds four ASCII bytes")
    }
}

impl std::fmt::Display for FeatureTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// User switches applied at most (32 − calt/liga/dlig); extras dropped with a warning.
pub const MAX_FONT_FEATURES: usize = 29;

/// Owned by the `ligatures` switch; never offered as individual feature switches.
pub const LIGATURE_TAGS: [FeatureTag; 3] = [
    FeatureTag(*b"calt"),
    FeatureTag(*b"liga"),
    FeatureTag(*b"dlig"),
];

/// A named terminal profile — the single source of truth for per-terminal settings.
///
/// Every per-terminal setting lives here: appearance, font, shell, scrollback.
/// Global config (`Config`) only holds window-level settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// Color scheme name (references a named scheme).
    pub color_scheme: String,
    /// Cursor style for terminal rendering.
    pub cursor_style: CursorStyle,
    /// Context tint strength in `0.0..=1.0`.
    pub context_tint: f32,
    /// Pango font family name.
    pub font_family: String,
    /// Font point size, clamped to `[4.0, 72.0]`.
    pub font_size: f64,
    /// Shell command. Empty string = `$SHELL` at runtime.
    pub shell: String,
    /// Working directory. Empty string = `$HOME` at runtime.
    pub working_directory: String,
    /// Maximum scrollback lines, clamped to `[0, 500_000]`.
    pub scrollback_lines: usize,
    /// Icon name from icon theme (shown in tab header).
    pub icon: Option<String>,
    /// Bell, notification and progress settings.
    pub notifications: crate::notify::NotificationSettings,
    /// Programming ligatures (calt, liga, dlig). Off wins over every feature switch.
    pub ligatures: bool,
    /// Per-feature switches; empty = font defaults. Tags the font lacks are kept, not applied.
    pub font_features: BTreeMap<FeatureTag, bool>,
}

impl Default for Profile {
    /// Returns the default profile with builtin values.
    fn default() -> Self {
        Self {
            color_scheme: crate::color_scheme::DEFAULT_SCHEME.to_string(),
            cursor_style: CursorStyle::Bar,
            context_tint: crate::config::DEFAULT_CONTEXT_TINT,
            font_family: "monospace".to_string(),
            font_size: 12.0,
            shell: String::new(),
            working_directory: String::new(),
            scrollback_lines: crate::config::DEFAULT_MAX_SCROLLBACK,
            icon: None,
            notifications: crate::notify::NotificationSettings::default(),
            ligatures: true,
            font_features: BTreeMap::new(),
        }
    }
}

/// Resolves which profile a pane should use.
///
/// Resolution chain:
/// 1. `manual_profile` (pane's explicit assignment) if it exists in registry
/// 2. Fall back to `default_profile` from config
/// 3. Fall back to built-in default profile
pub fn resolve_profile<'a>(
    manual_profile: Option<&str>,
    default_profile: &str,
    profiles: &'a HashMap<String, Profile>,
) -> (&'a Profile, Vec<ConfigWarning>) {
    static BUILTIN_DEFAULT: std::sync::LazyLock<Profile> =
        std::sync::LazyLock::new(Profile::default);

    let mut warnings = Vec::new();

    if let Some(name) = manual_profile {
        if let Some(p) = profiles.get(name) {
            return (p, warnings);
        }
        warnings.push(ConfigWarning::InvalidValue {
            section: "profiles".to_string(),
            key: name.to_string(),
            message: "profile not found, falling back to default".to_string(),
        });
    }

    if let Some(p) = profiles.get(default_profile) {
        return (p, warnings);
    }

    if default_profile != "default" {
        warnings.push(ConfigWarning::InvalidValue {
            section: "config".to_string(),
            key: "default_profile".to_string(),
            message: format!(
                "default profile \"{default_profile}\" not found, using built-in defaults"
            ),
        });
    }

    (&BUILTIN_DEFAULT, warnings)
}

/// Resolves a color scheme by name.
///
/// Resolution chain:
/// 1. User-defined schemes (from config.toml `[color_schemes.*]`)
/// 2. Bundled schemes
/// 3. Built-in Aci fallback
pub fn resolve_color_scheme<'a>(
    scheme_name: &str,
    user_schemes: &'a HashMap<String, ColorScheme>,
) -> (&'a ColorScheme, Vec<ConfigWarning>) {
    let mut warnings = Vec::new();

    if let Some(s) = user_schemes.get(scheme_name) {
        return (s, warnings);
    }

    if let Some(s) = bundled_color_schemes().get(scheme_name) {
        return (s, warnings);
    }

    warnings.push(ConfigWarning::InvalidValue {
        section: "color_schemes".to_string(),
        key: scheme_name.to_string(),
        message: format!(
            "color scheme \"{scheme_name}\" not found, using {}",
            crate::color_scheme::DEFAULT_SCHEME
        ),
    });

    let fallback = bundled_color_schemes()
        .get(crate::color_scheme::DEFAULT_SCHEME)
        .expect("default scheme must always be bundled");
    (fallback, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::HexColor;

    #[test]
    fn profile_default_references_tililix_scheme() {
        let p = Profile::default();
        assert_eq!(p.color_scheme, crate::color_scheme::DEFAULT_SCHEME);
        assert!(p.shell.is_empty());
    }

    #[test]
    fn resolve_profile_manual_found() {
        let mut profiles = HashMap::new();
        profiles.insert(
            "server".to_string(),
            Profile {
                color_scheme: "solarized-dark".to_string(),
                ..Profile::default()
            },
        );
        let (p, w) = resolve_profile(Some("server"), "default", &profiles);
        assert_eq!(p.color_scheme, "solarized-dark");
        assert!(w.is_empty());
    }

    #[test]
    fn resolve_profile_manual_not_found_falls_to_default() {
        let mut profiles = HashMap::new();
        profiles.insert("default".to_string(), Profile::default());
        let (p, w) = resolve_profile(Some("nonexistent"), "default", &profiles);
        assert_eq!(p.color_scheme, crate::color_scheme::DEFAULT_SCHEME);
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn resolve_profile_no_manual_uses_default() {
        let mut profiles = HashMap::new();
        profiles.insert(
            "default".to_string(),
            Profile {
                color_scheme: "nord".to_string(),
                ..Profile::default()
            },
        );
        let (p, w) = resolve_profile(None, "default", &profiles);
        assert_eq!(p.color_scheme, "nord");
        assert!(w.is_empty());
    }

    #[test]
    fn resolve_profile_no_profiles_uses_builtin() {
        let profiles = HashMap::new();
        let (p, _) = resolve_profile(None, "default", &profiles);
        assert_eq!(p.color_scheme, crate::color_scheme::DEFAULT_SCHEME);
    }

    #[test]
    fn resolve_color_scheme_user_overrides_bundled() {
        let mut user = HashMap::new();
        user.insert(
            "aci".to_string(),
            ColorScheme {
                name: "aci".to_string(),
                foreground: HexColor {
                    r: 0xff,
                    g: 0x00,
                    b: 0x00,
                },
                background: HexColor { r: 0, g: 0, b: 0 },
                cursor: HexColor {
                    r: 0xff,
                    g: 0xff,
                    b: 0xff,
                },
                palette: [HexColor { r: 0, g: 0, b: 0 }; 16],
            },
        );
        let (s, w) = resolve_color_scheme("aci", &user);
        assert_eq!(s.foreground.r, 0xff);
        assert!(w.is_empty());
    }

    #[test]
    fn resolve_color_scheme_bundled_fallback() {
        let user = HashMap::new();
        let (s, w) = resolve_color_scheme("dracula", &user);
        assert_eq!(s.name, "dracula");
        assert!(w.is_empty());
    }

    #[test]
    fn resolve_color_scheme_not_found_warns() {
        let user = HashMap::new();
        let (s, w) = resolve_color_scheme("nonexistent", &user);
        assert_eq!(s.name, crate::color_scheme::DEFAULT_SCHEME);
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn feature_tags_accept_four_ascii_letters_or_digits() {
        for s in ["ss01", "zero", "cv01", "SS01", "calt", "0000"] {
            let tag = FeatureTag::parse(s).expect(s);
            assert_eq!(tag.as_str(), s);
            assert_eq!(tag.to_string(), s);
            assert_eq!(&tag.bytes(), s.as_bytes());
        }
    }

    /// Adversary: anything Pango's feature parser could read as syntax, and any
    /// four-byte string that is not four ASCII characters.
    #[test]
    fn feature_tags_reject_anything_else() {
        for s in [
            "",
            "ss0",
            "ss012",
            "ss,1",
            "ss=1",
            "ss\"1",
            "ss 1",
            " ss1",
            "ss1 ",
            "ss-1",
            "ss\n1",
            "ss\u{0}1",
            "é1x",
            "€a",
            "\u{1F600}",
            "ss01,liga",
            "ss01=0",
        ] {
            assert_eq!(FeatureTag::parse(s), None, "{s:?}");
        }
    }

    #[test]
    fn ligature_tags_and_the_switch_cap() {
        let names: Vec<&str> = LIGATURE_TAGS.iter().map(FeatureTag::as_str).collect();
        assert_eq!(names, ["calt", "liga", "dlig"]);
        assert_eq!(MAX_FONT_FEATURES, 32 - LIGATURE_TAGS.len());
        let mut sorted = vec![FeatureTag::parse("zero"), FeatureTag::parse("ss01")];
        sorted.sort();
        assert_eq!(
            sorted,
            [FeatureTag::parse("ss01"), FeatureTag::parse("zero")]
        );
    }

    #[test]
    fn ligatures_on_and_no_feature_switches_by_default() {
        let p = Profile::default();
        assert!(p.ligatures);
        assert!(p.font_features.is_empty());
        let (cfg, _) =
            crate::config::Config::from_toml("[profiles.dev]\nfont_family = \"Fira Code\"\n");
        let dev = &cfg.profiles["dev"];
        assert!(dev.ligatures && dev.font_features.is_empty());
        let (legacy, _) = crate::config::Config::from_toml("");
        let synthesized = &legacy.profiles["default"];
        assert!(synthesized.ligatures && synthesized.font_features.is_empty());
    }
}
