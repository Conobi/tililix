//! The verbs that never contact a running instance: `list profiles|schemes|keys` and `check`.
//!
//! Pure functions over a [`Config`]; the caller reads the file and prints.

use std::path::Path;

use serde_json::json;

use super::style::{Paint, DIM, GOOD, STRONG};
use super::ListWhat;
use crate::config::{Config, ConfigWarning};
use crate::keybinds::{action_registry, ActionSection, KeybindTable};

/// The config file as `check` finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSource {
    /// No file: defaults apply, which is not a problem.
    Missing,
    /// The file exists but cannot be read or is not UTF-8; carries the reason.
    Unreadable(String),
    Text(String),
}

/// Runs `tililix check`: the lines to print on stderr and the exit code —
/// 1 if any problem is not a deprecation notice, else 0.
pub fn check(path: &Path, source: ConfigSource) -> (Vec<String>, u8) {
    match source {
        ConfigSource::Missing => (
            vec![format!(
                "no config file at {}; using defaults",
                path.display()
            )],
            0,
        ),
        ConfigSource::Unreadable(reason) => (vec![format!("{}: {reason}", path.display())], 1),
        ConfigSource::Text(text) => {
            let (_, warnings) = Config::from_toml(&text);
            let code = u8::from(warnings.iter().any(ConfigWarning::is_error));
            (warnings.iter().map(ToString::to_string).collect(), code)
        }
    }
}
/// The listing for `what`, or `None` for `panes` and `tabs`, which only a
/// running instance can answer.
pub fn list(config: &Config, what: ListWhat, json: bool, paint: Paint) -> Option<String> {
    match what {
        ListWhat::Panes | ListWhat::Tabs => None,
        ListWhat::Profiles => Some(list_profiles(config, json, paint)),
        ListWhat::Schemes => Some(list_schemes(config, json, paint)),
        ListWhat::Keys => Some(list_keys(config, json, paint)),
    }
}

/// Profile names in display order. The default profile is always included,
/// even when only the built-in one exists (no `[profiles.*]` in the file),
/// because `--profile default` then still works.
pub fn profile_names(config: &Config) -> Vec<String> {
    let mut names = config.ordered_profile_names();
    if !names.contains(&config.default_profile) {
        names.insert(0, config.default_profile.clone());
    }
    names
}

/// Escapes control characters as `\xNN` so a listed name cannot inject
/// escape sequences into the caller's terminal.
pub fn escape_controls(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() {
                format!("\\x{:02x}", u32::from(c))
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// One name per line, the default one marked; or `[{name, default}]`.
fn list_profiles(config: &Config, json: bool, paint: Paint) -> String {
    let names = profile_names(config);
    if json {
        let rows: Vec<_> = names
            .iter()
            .map(|n| json!({ "name": n, "default": *n == config.default_profile }))
            .collect();
        return format!("{}\n", serde_json::Value::from(rows));
    }
    names
        .iter()
        .map(|n| {
            let mark = if *n == config.default_profile {
                format!("  {}", paint.paint(GOOD, "(default)"))
            } else {
                String::new()
            };
            format!("{}{mark}\n", paint.paint(STRONG, escape_controls(n)))
        })
        .collect()
}

/// Bundled and user schemes, sorted, one per line; or a JSON array of names.
fn list_schemes(config: &Config, json: bool, paint: Paint) -> String {
    let mut names: Vec<&str> = crate::color_scheme::bundled_color_schemes()
        .keys()
        .chain(config.color_schemes.keys())
        .map(String::as_str)
        .collect();
    names.sort_unstable();
    names.dedup();
    if json {
        return format!("{}\n", json!(names));
    }
    names
        .iter()
        .map(|n| format!("{}\n", paint.paint(STRONG, escape_controls(n))))
        .collect()
}

/// The effective bindings (defaults plus config overrides) grouped like the
/// shortcuts window: `KEYS  ACTION  LABEL`; or `[{keys, action, label}]`.
fn list_keys(config: &Config, json: bool, paint: Paint) -> String {
    let mut table = KeybindTable::defaults();
    table.apply_config_overrides(&config.keybindings);
    let registry = action_registry();
    let mut rows: Vec<(usize, u16, String, String, &str)> = table
        .iter()
        .map(|(combo, bound)| {
            let meta = registry.get(bound.action.as_str());
            (
                meta.map_or(3, |m| section_rank(m.section)),
                meta.map_or(u16::MAX, |m| m.display_order),
                bound.action.clone(),
                combo.to_config_str(),
                meta.map_or("", |m| m.label),
            )
        })
        .collect();
    rows.sort();
    if json {
        let rows: Vec<_> = rows
            .iter()
            .map(|(_, _, action, keys, label)| json!({ "keys": keys, "action": action, "label": label }))
            .collect();
        return format!("{}\n", serde_json::Value::from(rows));
    }
    rows.iter()
        .map(|(_, _, action, keys, label)| {
            // Padded on the plain width, so styles do not shift the columns.
            let (keys, action) = (escape_controls(keys), escape_controls(action));
            let pad =
                |text: &str, width: usize| " ".repeat(width.saturating_sub(text.chars().count()));
            let line = if label.is_empty() {
                format!("{}{}{action}", paint.paint(STRONG, &keys), pad(&keys, 24))
            } else {
                format!(
                    "{}{}{action}{}{}",
                    paint.paint(STRONG, &keys),
                    pad(&keys, 24),
                    pad(&action, 32),
                    paint.paint(DIM, label)
                )
            };
            format!("{line}\n")
        })
        .collect()
}

/// Section order of the shortcuts window; unknown (user-defined) actions sort last.
fn section_rank(section: ActionSection) -> usize {
    match section {
        ActionSection::Terminal => 0,
        ActionSection::Session => 1,
        ActionSection::Window => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_text(text: &str) -> (Vec<String>, u8) {
        check(
            Path::new("/c/config.toml"),
            ConfigSource::Text(text.to_owned()),
        )
    }

    #[test]
    fn deprecations_alone_print_but_pass() {
        let (lines, code) = check_text("[font]\nfamily = \"Fira Code\"\n");
        assert_eq!(code, 0);
        assert!(
            lines.iter().any(|l| l.starts_with("[font] is deprecated")),
            "{lines:?}"
        );
    }

    #[test]
    fn an_invalid_colour_fails() {
        let (lines, code) = check_text("[color_schemes.mine]\nforeground = \"nothex\"\n");
        assert_eq!(code, 1);
        assert!(lines.iter().any(|l| l.contains("nothex")), "{lines:?}");
    }

    #[test]
    fn a_syntax_error_names_file_line_and_column() {
        let (lines, code) = check_text("a = \n");
        assert_eq!(code, 1);
        assert!(lines[0].starts_with("config.toml:1:"), "{lines:?}");
    }

    #[test]
    fn a_missing_file_passes_and_an_unreadable_one_fails() {
        let (lines, code) = check(Path::new("/c/config.toml"), ConfigSource::Missing);
        assert_eq!(
            (lines, code),
            (
                vec!["no config file at /c/config.toml; using defaults".to_owned()],
                0
            )
        );
        let (_, code) = check(
            Path::new("/c/config.toml"),
            ConfigSource::Unreadable("not valid UTF-8".into()),
        );
        assert_eq!(code, 1);
    }

    #[test]
    fn profiles_include_the_builtin_default() {
        assert_eq!(
            list(&Config::default(), ListWhat::Profiles, false, Paint::PLAIN).as_deref(),
            Some("default  (default)\n")
        );
        let json: serde_json::Value = serde_json::from_str(
            &list(&Config::default(), ListWhat::Profiles, true, Paint::PLAIN).expect("offline"),
        )
        .expect("json");
        assert_eq!(
            json,
            serde_json::json!([{ "name": "default", "default": true }])
        );
    }

    #[test]
    fn schemes_include_the_bundled_default() {
        let out = list(&Config::default(), ListWhat::Schemes, true, Paint::PLAIN).expect("offline");
        let names: Vec<String> = serde_json::from_str(&out).expect("json array");
        assert!(names
            .iter()
            .any(|n| n == crate::color_scheme::DEFAULT_SCHEME));
    }

    #[test]
    fn keys_show_defaults_and_overrides() {
        let mut config = Config::default();
        config
            .keybindings
            .insert("ctrl+shift+y".into(), "terminal.paste".into());
        let out = list(&config, ListWhat::Keys, false, Paint::PLAIN).expect("offline");
        assert!(
            out.lines()
                .any(|l| l.starts_with("ctrl+shift+c") && l.contains("terminal.copy")),
            "{out}"
        );
        assert!(
            out.lines()
                .any(|l| l.starts_with("ctrl+shift+y") && l.contains("terminal.paste")),
            "{out}"
        );
    }

    #[test]
    fn panes_and_tabs_are_not_offline_listings() {
        assert_eq!(
            list(&Config::default(), ListWhat::Panes, false, Paint::PLAIN),
            None
        );
        assert_eq!(
            list(&Config::default(), ListWhat::Tabs, true, Paint::PLAIN),
            None
        );
    }

    #[test]
    fn json_is_never_painted_and_text_is_only_when_asked() {
        let colour = Paint::new(true);
        for what in [ListWhat::Profiles, ListWhat::Schemes, ListWhat::Keys] {
            let json = list(&Config::default(), what, true, colour).expect("offline");
            assert!(!json.contains('\x1b'), "{what:?}");
            let plain = list(&Config::default(), what, false, Paint::PLAIN).expect("offline");
            assert!(!plain.contains('\x1b'), "{what:?}");
        }
        let keys = list(&Config::default(), ListWhat::Keys, false, colour).expect("offline");
        assert!(keys.starts_with("\x1b[1m"), "{keys}");
    }

    #[test]
    fn control_characters_are_escaped() {
        assert_eq!(escape_controls("a\x1b[31mb\u{9b}c"), "a\\x1b[31mb\\x9bc");
    }
}
