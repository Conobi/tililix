//! The verbs that never contact a running instance: `list profiles|schemes|keys` and `check`.
//!
//! Pure functions over a [`Config`] and the themes folder's [`ThemeLibrary`]; the caller reads the files and prints.

use std::path::Path;

use serde_json::json;

use super::style::{Paint, DIM, ERROR, GOOD, STRONG, WARNING};
use super::ListWhat;
use crate::config::{Config, ConfigWarning};
use crate::keybinds::{action_registry, ActionSection, KeybindTable};
use crate::theme_library::ThemeLibrary;

/// The config file as `check` finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSource {
    /// No file: defaults apply, which is not a problem.
    Missing,
    /// The file exists but cannot be read or is not UTF-8; carries the reason.
    Unreadable(String),
    Text(String),
}

/// What `tililix check` prints: one line per problem (for stderr), then a
/// verdict line (stdout on success, stderr on failure), and the exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    pub problems: Vec<String>,
    pub verdict: String,
    /// 1 if any problem is an error (not a deprecation notice), else 0.
    pub code: u8,
}

/// `path` for display, with the home directory shown as `~` and control
/// characters escaped.
pub fn display_path(path: &Path, home: Option<&Path>) -> String {
    let shown = match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if home.is_some_and(|h| h != Path::new("/")) => {
            Path::new("~").join(rest).display().to_string()
        }
        _ => path.display().to_string(),
    };
    escape_controls(&shown)
}

/// `n thing` or `n things`.
fn count(n: usize, thing: &str) -> String {
    format!("{n} {thing}{}", if n == 1 { "" } else { "s" })
}

/// Runs `tililix check` on the config at `path` (already shown by [`display_path`]) and the
/// themes folder, read by the caller into `themes` with `theme_warnings`; the folder is
/// reported even when the config cannot be read, and every verdict ends with its theme count.
/// `problems` is painted with `err`; the verdict with `err` when it fails, `out` otherwise.
pub fn check(
    path: &str,
    source: ConfigSource,
    themes: &ThemeLibrary,
    theme_warnings: &[ConfigWarning],
    out: Paint,
    err: Paint,
) -> CheckReport {
    let mut read_error = None;
    let (config, mut warnings, found) = match source {
        ConfigSource::Missing => (Config::default(), Vec::new(), false),
        ConfigSource::Unreadable(reason) => {
            read_error = Some(format!("cannot read {path}: {reason}"));
            (Config::default(), Vec::new(), true)
        }
        ConfigSource::Text(text) => {
            let (config, warnings) = Config::from_toml(&text);
            (config, warnings, true)
        }
    };
    warnings.extend_from_slice(theme_warnings);
    let (errors, notices): (Vec<_>, Vec<_>) =
        warnings.iter().partition(|w| ConfigWarning::is_error(w));
    let error_count = errors.len() + usize::from(read_error.is_some());
    let problems = read_error
        .iter()
        .map(|e| err.error(e))
        .chain(errors.iter().map(|e| err.error(e)))
        .chain(
            notices
                .iter()
                .map(|w| format!("{} {w}", err.paint(WARNING, "warning:"))),
        )
        .collect();
    let theme_count = count(themes.len(), "theme");
    let (verdict, code) = if error_count > 0 {
        let mut summary = count(error_count, "error");
        if !notices.is_empty() {
            summary += &format!(", {}", count(notices.len(), "warning"));
        }
        (
            format!("{path}: {} ({theme_count})", err.paint(ERROR, summary)),
            1,
        )
    } else if !notices.is_empty() {
        let warned = out.paint(WARNING, count(notices.len(), "warning"));
        (
            format!(
                "{path}: {} with {warned} ({theme_count})",
                out.paint(GOOD, "OK")
            ),
            0,
        )
    } else if !found {
        (
            format!("{path}: not found, using defaults ({theme_count})"),
            0,
        )
    } else {
        let summary = format!(
            "{}, {theme_count}",
            count(profile_names(&config).len(), "profile")
        );
        (format!("{path}: {} ({summary})", out.paint(GOOD, "OK")), 0)
    };
    CheckReport {
        problems,
        verdict,
        code,
    }
}
/// The listing for `what`, or `None` for `panes` and `tabs`, which only a
/// running instance can answer.
pub fn list(
    config: &Config,
    themes: &ThemeLibrary,
    what: ListWhat,
    json: bool,
    paint: Paint,
) -> Option<String> {
    match what {
        ListWhat::Panes | ListWhat::Tabs => None,
        ListWhat::Profiles => Some(list_profiles(config, json, paint)),
        ListWhat::Schemes => Some(list_schemes(themes, json, paint)),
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

/// The themes folder's slugs plus the compiled-in `tililix` when the folder lacks it, sorted,
/// one per line; or a JSON array of slugs.
fn list_schemes(themes: &ThemeLibrary, json: bool, paint: Paint) -> String {
    let mut names: Vec<&str> = themes
        .listed(|_| ())
        .into_iter()
        .map(|scheme| scheme.name.as_str())
        .collect();
    names.sort_unstable();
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
                meta.map_or(4, |m| section_rank(m.section)),
                meta.map_or(u16::MAX, |m| m.display_order),
                bound.action.clone(),
                combo.to_config_str(),
                meta.map_or("", |m| m.label.english()),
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
        ActionSection::Search => 1,
        ActionSection::Pane => 2,
        ActionSection::Tab => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_list_search_after_terminal_and_before_pane() {
        let out = list(
            &Config::default(),
            &ThemeLibrary::default(),
            ListWhat::Keys,
            false,
            Paint::PLAIN,
        )
        .expect("offline");
        let line = |action: &str| {
            out.lines()
                .position(|l| l.split_whitespace().nth(1) == Some(action))
                .unwrap_or_else(|| panic!("{action} listed:\n{out}"))
        };
        assert!(line("terminal.insert-emoji") < line("terminal.find"));
        assert!(line("terminal.find") < line("terminal.find-next"));
        assert!(line("terminal.find-previous") < line("pane.split-right"));
    }

    const PATH: &str = "~/.config/tililix/config.toml";

    fn check_text(text: &str) -> CheckReport {
        check(
            PATH,
            ConfigSource::Text(text.to_owned()),
            &ThemeLibrary::default(),
            &[],
            Paint::PLAIN,
            Paint::PLAIN,
        )
    }

    /// Two folder themes, as `tililix check` reads them.
    fn two_themes() -> ThemeLibrary {
        ThemeLibrary::from_schemes(
            ["nord", "dracula"].map(|s| crate::color_scheme::bundled_color_schemes()[s].clone()),
        )
    }

    /// A broken theme file, as the folder reader reports it.
    fn broken_theme() -> ConfigWarning {
        crate::theme_library::parse_theme_file("mine", b"foreground = \"nothex\"\n")
            .expect_err("not a theme")
    }

    #[test]
    fn a_clean_file_says_ok_with_profiles_and_themes() {
        let report = check(
            PATH,
            ConfigSource::Text(
                "default_profile = \"work\"\n[profiles.work]\n[profiles.ops]\n".into(),
            ),
            &two_themes(),
            &[],
            Paint::PLAIN,
            Paint::PLAIN,
        );
        assert_eq!(report.problems, Vec::<String>::new());
        assert_eq!(report.verdict, format!("{PATH}: OK (2 profiles, 2 themes)"));
        assert_eq!(report.code, 0);
    }

    #[test]
    fn a_broken_theme_fails_and_is_named() {
        let report = check(
            PATH,
            ConfigSource::Text(String::new()),
            &ThemeLibrary::default(),
            &[broken_theme()],
            Paint::PLAIN,
            Paint::PLAIN,
        );
        assert_eq!(report.code, 1);
        assert!(
            report.problems[0].starts_with("error: [themes] mine.toml: not a valid theme"),
            "{report:?}"
        );
        assert_eq!(report.verdict, format!("{PATH}: 1 error (0 themes)"));
    }

    #[test]
    fn deprecations_alone_print_but_pass() {
        let report = check_text("[font]\nfamily = \"Fira Code\"\n");
        assert_eq!(report.code, 0);
        assert!(
            report.problems[0].starts_with("warning: [font] is deprecated"),
            "{report:?}"
        );
        assert_eq!(
            report.verdict,
            format!(
                "{PATH}: OK with {} (0 themes)",
                count(report.problems.len(), "warning")
            )
        );
    }

    #[test]
    fn a_syntax_error_names_file_line_and_column() {
        let report = check_text("a = \n");
        assert_eq!(report.code, 1);
        assert!(
            report.problems[0].starts_with("error: config.toml:1:"),
            "{report:?}"
        );
    }

    #[test]
    fn a_missing_file_passes_and_an_unreadable_one_fails() {
        let missing = check(
            PATH,
            ConfigSource::Missing,
            &two_themes(),
            &[],
            Paint::PLAIN,
            Paint::PLAIN,
        );
        assert_eq!(
            missing.verdict,
            format!("{PATH}: not found, using defaults (2 themes)")
        );
        assert_eq!((missing.problems.len(), missing.code), (0, 0));
        let unreadable = check(
            PATH,
            ConfigSource::Unreadable("not valid UTF-8".into()),
            &ThemeLibrary::default(),
            &[],
            Paint::PLAIN,
            Paint::PLAIN,
        );
        assert_eq!(unreadable.code, 1);
        assert_eq!(
            unreadable.problems,
            vec![format!("error: cannot read {PATH}: not valid UTF-8")]
        );
    }

    /// An unreadable config still has the themes folder read and reported.
    #[test]
    fn an_unreadable_file_still_reports_the_themes() {
        let report = check(
            PATH,
            ConfigSource::Unreadable("permission denied".into()),
            &two_themes(),
            &[broken_theme()],
            Paint::PLAIN,
            Paint::PLAIN,
        );
        assert_eq!(report.code, 1);
        assert_eq!(report.problems.len(), 2, "{report:?}");
        assert_eq!(
            report.problems[0],
            format!("error: cannot read {PATH}: permission denied")
        );
        assert!(
            report.problems[1].starts_with("error: [themes] mine.toml: "),
            "{report:?}"
        );
        assert_eq!(report.verdict, format!("{PATH}: 2 errors (2 themes)"));
    }

    #[test]
    fn the_verdict_is_coloured_only_when_asked() {
        let report = check(
            "p",
            ConfigSource::Missing,
            &ThemeLibrary::default(),
            &[],
            Paint::PLAIN,
            Paint::PLAIN,
        );
        assert!(!report.verdict.contains('\x1b'));
        let ok = check(
            "p",
            ConfigSource::Text(String::new()),
            &ThemeLibrary::default(),
            &[],
            Paint::new(true),
            Paint::PLAIN,
        );
        assert!(ok.verdict.contains("\x1b[1m\x1b[32mOK\x1b[0m"), "{ok:?}");
    }

    #[test]
    fn the_home_directory_shows_as_a_tilde() {
        let home = Some(Path::new("/srv/me"));
        assert_eq!(
            display_path(Path::new("/srv/me/.config/tililix/config.toml"), home),
            "~/.config/tililix/config.toml"
        );
        assert_eq!(display_path(Path::new("/etc/x"), home), "/etc/x");
        assert_eq!(display_path(Path::new("/srv/mex/x"), home), "/srv/mex/x");
        assert_eq!(display_path(Path::new("/x"), Some(Path::new("/"))), "/x");
        assert_eq!(display_path(Path::new("/x"), None), "/x");
    }

    #[test]
    fn profiles_include_the_builtin_default() {
        assert_eq!(
            list(
                &Config::default(),
                &ThemeLibrary::default(),
                ListWhat::Profiles,
                false,
                Paint::PLAIN
            )
            .as_deref(),
            Some("default  (default)\n")
        );
        let json: serde_json::Value = serde_json::from_str(
            &list(
                &Config::default(),
                &ThemeLibrary::default(),
                ListWhat::Profiles,
                true,
                Paint::PLAIN,
            )
            .expect("offline"),
        )
        .expect("json");
        assert_eq!(
            json,
            serde_json::json!([{ "name": "default", "default": true }])
        );
    }

    #[test]
    fn schemes_come_from_the_folder_plus_the_built_ins() {
        let out = list(
            &Config::default(),
            &two_themes(),
            ListWhat::Schemes,
            true,
            Paint::PLAIN,
        )
        .expect("offline");
        let names: Vec<String> = serde_json::from_str(&out).expect("json array");
        assert_eq!(names, ["dracula", "nord", "tililix", "tililix-light"]);
        let empty = list(
            &Config::default(),
            &ThemeLibrary::default(),
            ListWhat::Schemes,
            false,
            Paint::PLAIN,
        )
        .expect("offline");
        assert_eq!(
            empty, "tililix\ntililix-light\n",
            "an empty folder lists the built-ins"
        );
    }

    #[test]
    fn keys_show_defaults_and_overrides() {
        let mut config = Config::default();
        config
            .keybindings
            .insert("ctrl+shift+y".into(), "terminal.paste".into());
        let out = list(
            &config,
            &ThemeLibrary::default(),
            ListWhat::Keys,
            false,
            Paint::PLAIN,
        )
        .expect("offline");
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
    fn keys_list_f2_as_rename_tab() {
        let out = list(
            &Config::default(),
            &ThemeLibrary::default(),
            ListWhat::Keys,
            false,
            Paint::PLAIN,
        )
        .expect("offline");
        assert!(
            out.lines().any(|l| l.starts_with("f2 ")
                && l.contains("tab.rename")
                && l.ends_with("Rename Tab")),
            "{out}"
        );
    }

    #[test]
    fn keys_show_only_current_action_names() {
        let (config, _) =
            Config::from_toml("[keybindings]\n\"ctrl+shift+m\" = \"session.toggle-zoom\"\n");
        let out = list(
            &config,
            &ThemeLibrary::default(),
            ListWhat::Keys,
            false,
            Paint::PLAIN,
        )
        .expect("offline");
        for (old, _) in crate::keybinds::RENAMED_ACTIONS {
            assert!(
                !out.split_whitespace().any(|word| word == *old),
                "{old} listed:\n{out}"
            );
        }
        assert!(
            out.lines()
                .any(|l| l.starts_with("ctrl+shift+m") && l.contains("tab.toggle-maximize")),
            "{out}"
        );
    }

    #[test]
    fn panes_and_tabs_are_not_offline_listings() {
        assert_eq!(
            list(
                &Config::default(),
                &ThemeLibrary::default(),
                ListWhat::Panes,
                false,
                Paint::PLAIN
            ),
            None
        );
        assert_eq!(
            list(
                &Config::default(),
                &ThemeLibrary::default(),
                ListWhat::Tabs,
                true,
                Paint::PLAIN
            ),
            None
        );
    }

    #[test]
    fn json_is_never_painted_and_text_is_only_when_asked() {
        let colour = Paint::new(true);
        for what in [ListWhat::Profiles, ListWhat::Schemes, ListWhat::Keys] {
            let json = list(
                &Config::default(),
                &ThemeLibrary::default(),
                what,
                true,
                colour,
            )
            .expect("offline");
            assert!(!json.contains('\x1b'), "{what:?}");
            let plain = list(
                &Config::default(),
                &ThemeLibrary::default(),
                what,
                false,
                Paint::PLAIN,
            )
            .expect("offline");
            assert!(!plain.contains('\x1b'), "{what:?}");
        }
        let keys = list(
            &Config::default(),
            &ThemeLibrary::default(),
            ListWhat::Keys,
            false,
            colour,
        )
        .expect("offline");
        assert!(keys.starts_with("\x1b[1m"), "{keys}");
    }

    #[test]
    fn control_characters_are_escaped() {
        assert_eq!(escape_controls("a\x1b[31mb\u{9b}c"), "a\\x1b[31mb\\x9bc");
    }
}
