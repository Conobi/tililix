//! Profile and auto-switch rule definitions.
//!
//! A profile is a named set of per-terminal settings: color scheme
//! reference, shell, icon, badge. Auto-switch rules use regex patterns
//! to match against OSC 7 data (hostname, username, CWD).

use std::collections::HashMap;

use crate::color_scheme::{bundled_color_schemes, ColorScheme};
use crate::config::{ConfigWarning, CursorStyle};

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
    /// Auto-switch rules (raw string patterns for diffing).
    pub auto_switch: Option<AutoSwitchRules>,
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
            auto_switch: None,
        }
    }
}

/// Raw auto-switch rule patterns (strings, for config parsing and diffing).
///
/// Stored on `Profile` and compared via `PartialEq` on the string values.
/// Compiled into [`CompiledAutoSwitchRules`] for matching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoSwitchRules {
    /// Regex pattern matched against OSC 7 hostname.
    pub hostname: Option<String>,
    /// Regex pattern matched against OSC 7 username.
    pub username: Option<String>,
    /// Regex pattern matched against OSC 7 CWD path.
    pub cwd: Option<String>,
}

/// Compiled regexes for auto-switch matching.
///
/// Built from [`AutoSwitchRules`] on config load and cached separately
/// (not stored on Profile, since `regex::Regex` doesn't impl `PartialEq`).
pub struct CompiledAutoSwitchRules {
    /// Compiled hostname pattern.
    pub hostname: Option<regex::Regex>,
    /// Compiled username pattern.
    pub username: Option<regex::Regex>,
    /// Compiled CWD pattern.
    pub cwd: Option<regex::Regex>,
}

impl CompiledAutoSwitchRules {
    /// Compile from raw patterns.
    ///
    /// Invalid patterns produce a warning and are treated as None
    /// (match anything for that field).
    pub fn compile(rules: &AutoSwitchRules, warnings: &mut Vec<ConfigWarning>) -> Self {
        fn compile_one(
            pattern: &Option<String>,
            field: &str,
            warnings: &mut Vec<ConfigWarning>,
        ) -> Option<regex::Regex> {
            let pat = pattern.as_deref()?;
            match regex::Regex::new(pat) {
                Ok(re) => Some(re),
                Err(e) => {
                    warnings.push(ConfigWarning::InvalidValue {
                        section: "auto_switch".to_string(),
                        key: field.to_string(),
                        message: format!("invalid regex \"{pat}\": {e}"),
                    });
                    None
                }
            }
        }

        Self {
            hostname: compile_one(&rules.hostname, "hostname", warnings),
            username: compile_one(&rules.username, "username", warnings),
            cwd: compile_one(&rules.cwd, "cwd", warnings),
        }
    }

    /// Returns true if all specified patterns match the given context.
    ///
    /// Unspecified patterns (None) are treated as "match anything."
    pub fn matches(&self, hostname: &str, username: &str, cwd: &str) -> bool {
        let h = self
            .hostname
            .as_ref()
            .is_none_or(|re| re.is_match(hostname));
        let u = self
            .username
            .as_ref()
            .is_none_or(|re| re.is_match(username));
        let c = self.cwd.as_ref().is_none_or(|re| re.is_match(cwd));
        h && u && c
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
        assert!(p.auto_switch.is_none());
    }

    #[test]
    fn auto_switch_rules_partial_eq() {
        let a = AutoSwitchRules {
            hostname: Some("prod-.*".to_string()),
            username: None,
            cwd: Some("/var/log".to_string()),
        };
        let b = a.clone();
        assert_eq!(a, b);
    }

    #[test]
    fn compiled_rules_match_all_none() {
        let rules = AutoSwitchRules {
            hostname: None,
            username: None,
            cwd: None,
        };
        let compiled = CompiledAutoSwitchRules::compile(&rules, &mut Vec::new());
        assert!(compiled.matches("anything", "anyone", "/any/path"));
    }

    #[test]
    fn compiled_rules_match_specific() {
        let rules = AutoSwitchRules {
            hostname: Some("prod-.*".to_string()),
            username: None,
            cwd: Some("/var/log.*".to_string()),
        };
        let compiled = CompiledAutoSwitchRules::compile(&rules, &mut Vec::new());
        assert!(compiled.matches("prod-web-01", "root", "/var/log/syslog"));
        assert!(!compiled.matches("dev-01", "root", "/var/log/syslog"));
        assert!(!compiled.matches("prod-web-01", "root", "/home/user"));
    }

    #[test]
    fn compiled_rules_invalid_regex_warns() {
        let rules = AutoSwitchRules {
            hostname: Some("[invalid".to_string()),
            username: None,
            cwd: None,
        };
        let mut warnings = Vec::new();
        let compiled = CompiledAutoSwitchRules::compile(&rules, &mut warnings);
        assert_eq!(warnings.len(), 1);
        assert!(compiled.matches("anything", "anyone", "/any/path"));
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
}
