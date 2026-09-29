//! The verbs that never contact a running instance: `list profiles|schemes|keys` and `check`.
//!
//! Pure functions over a [`Config`]; the caller reads the file and prints.

use std::path::Path;

use crate::config::{Config, ConfigWarning};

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
}
