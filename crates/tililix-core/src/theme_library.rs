//! The themes of the user's `themes/` folder, parsed: what pickers list and what profiles
//! resolve against. The folder is read by tililix-gtk (`theme_folder`); this module holds the
//! rules a file name and its contents must pass, and no I/O.

use std::collections::HashMap;

use crate::color_scheme::{
    built_in_scheme, featured_scheme_names, parse_scheme_toml, ColorScheme, DEFAULT_LIGHT_SCHEME,
    DEFAULT_SCHEME,
};
use crate::config::ConfigWarning;

/// Theme files read from one folder; the rest are skipped with one warning.
pub const MAX_THEME_FILES: usize = 1000;

/// Largest theme file read, in bytes; a bigger one is skipped with a warning.
pub const MAX_THEME_BYTES: usize = 64 * 1024;

/// Longest display name kept, in characters.
pub const MAX_DISPLAY_NAME_CHARS: usize = 64;

/// The extension of a theme file; case-sensitive.
const THEME_SUFFIX: &str = ".toml";

/// Display-name rule: control characters dropped, trimmed, cut to
/// [`MAX_DISPLAY_NAME_CHARS`] characters; empty or missing → `slug`. Markup and entities are
/// kept as typed: every label shows the result as plain text.
pub fn clean_display_name(raw: Option<&str>, slug: &str) -> String {
    let kept: String = raw
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let cut: String = kept.trim().chars().take(MAX_DISPLAY_NAME_CHARS).collect();
    let cut = cut.trim_end();
    if cut.is_empty() {
        slug.to_owned()
    } else {
        cut.to_owned()
    }
}

/// File-name rules: `*.toml`, not hidden, not an editor leftover (`*~`, `*.swp`, `#…#`), and
/// a stem with no control character that passes [`crate::profile::check_shader_name`] (not
/// empty, no NUL or `/`, no leading `.` or `~`, at most 250 bytes). Returns the slug, the
/// key profiles name the theme by.
pub fn theme_slug_of(file_name: &str) -> Option<&str> {
    let leftover = file_name.ends_with('~')
        || file_name.ends_with(".swp")
        || (file_name.starts_with('#') && file_name.ends_with('#'));
    if file_name.starts_with('.') || leftover {
        return None;
    }
    let slug = file_name.strip_suffix(THEME_SUFFIX)?;
    if slug.chars().any(char::is_control) {
        return None;
    }
    crate::profile::check_shader_name(slug).ok()?;
    Some(slug)
}

/// The parsed themes of the folder, keyed by slug. Holds only what the folder holds: the
/// compiled-in `tililix` is added by [`Self::listed`] and by
/// [`crate::color_scheme::resolve_color_scheme`], never stored, so an empty library means an
/// empty or missing folder.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThemeLibrary {
    schemes: HashMap<String, ColorScheme>,
}

impl ThemeLibrary {
    /// Keyed by each scheme's `name` (its slug); a later duplicate replaces an earlier one.
    pub fn from_schemes(schemes: impl IntoIterator<Item = ColorScheme>) -> Self {
        Self {
            schemes: schemes.into_iter().map(|s| (s.name.clone(), s)).collect(),
        }
    }

    /// The theme of file `<slug>.toml`; case-sensitive.
    pub fn get(&self, slug: &str) -> Option<&ColorScheme> {
        self.schemes.get(slug)
    }

    /// Themes read from the folder; the compiled-in default is not counted.
    pub fn len(&self) -> usize {
        self.schemes.len()
    }

    /// Whether the folder gave no theme.
    pub fn is_empty(&self) -> bool {
        self.schemes.is_empty()
    }

    /// Display order: `collate(display_name)`, then slug; adds the compiled-in default when
    /// the library lacks `tililix` or `tililix-light`, so a list is never empty. `collate` gives the locale's
    /// collation key (GTK passes `glib::CollationKey::from`).
    pub fn listed<K: Ord>(&self, collate: impl Fn(&str) -> K) -> Vec<&ColorScheme> {
        let missing: Vec<&ColorScheme> = [DEFAULT_SCHEME, DEFAULT_LIGHT_SCHEME]
            .into_iter()
            .filter(|slug| !self.schemes.contains_key(*slug))
            .filter_map(built_in_scheme)
            .collect();
        let mut keyed: Vec<(K, &ColorScheme)> = self
            .schemes
            .values()
            .chain(missing)
            .map(|s| (collate(&s.display_name), s))
            .collect();
        keyed.sort_by(|(a, sa), (b, sb)| a.cmp(b).then_with(|| sa.name.cmp(&sb.name)));
        keyed.into_iter().map(|(_, s)| s).collect()
    }

    /// [`featured_scheme_names`] in their order, keeping only slugs the library holds.
    pub fn featured(&self) -> Vec<&ColorScheme> {
        featured_scheme_names()
            .iter()
            .filter_map(|slug| self.get(slug))
            .collect()
    }
}

/// `<slug>.toml`'s bytes → its theme. The error is the warning naming the file, shown where
/// config warnings show: over [`MAX_THEME_BYTES`], not UTF-8, or not a theme.
pub fn parse_theme_file(slug: &str, bytes: &[u8]) -> Result<ColorScheme, ConfigWarning> {
    let refuse = |message: &str| ConfigWarning::InvalidValue {
        section: "themes".to_owned(),
        key: format!("{slug}{THEME_SUFFIX}"),
        message: message.to_owned(),
    };
    if bytes.len() > MAX_THEME_BYTES {
        return Err(refuse("larger than 64 KiB"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| refuse("not valid UTF-8"))?;
    parse_scheme_toml(slug, text).ok_or_else(|| {
        refuse(
            "not a valid theme: it needs foreground, background, cursor and a [palette] of 16 \
             colours, each #rrggbb",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color_scheme::{bundled_color_schemes, default_scheme, ColorScheme, DEFAULT_SCHEME};

    /// The compiled-in tililix renamed: `slug` with display name `display`.
    fn named(slug: &str, display: &str) -> ColorScheme {
        ColorScheme {
            name: slug.into(),
            display_name: display.into(),
            ..default_scheme().clone()
        }
    }

    fn slugs(listed: &[&ColorScheme]) -> Vec<String> {
        listed.iter().map(|s| s.name.clone()).collect()
    }

    /// Display name, then slug; tililix and tililix-light added once when missing, so an empty
    /// folder lists them.
    #[test]
    fn the_list_sorts_by_display_name_then_slug_and_adds_tililix() {
        let lib = ThemeLibrary::from_schemes([
            named("zed", "Alpha"),
            named("b-same", "Same"),
            named("a-same", "Same"),
            named("abc", "Zulu"),
        ]);
        assert_eq!(
            slugs(&lib.listed(str::to_owned)),
            [
                "zed",
                "a-same",
                "b-same",
                DEFAULT_SCHEME,
                DEFAULT_LIGHT_SCHEME,
                "abc"
            ]
        );
        let empty = ThemeLibrary::default();
        assert_eq!(
            (empty.len(), slugs(&empty.listed(str::to_owned))),
            (
                0,
                vec![DEFAULT_SCHEME.to_string(), DEFAULT_LIGHT_SCHEME.to_string()]
            )
        );
    }

    #[test]
    fn featured_keeps_the_curated_order_and_skips_missing_files() {
        let some = ThemeLibrary::from_schemes(
            ["nord", "dracula", "aci"].map(|s| bundled_color_schemes()[s].clone()),
        );
        assert_eq!(slugs(&some.featured()), ["dracula", "nord"]);
    }

    /// Adversary: oversized (the limit is exact), non-UTF-8 and broken files are refused with
    /// a warning naming the file.
    #[test]
    fn theme_library_adversary_file_contents() {
        let nord = include_str!("../../../data/themes/nord.toml");
        let mut at_limit = format!("{nord}#");
        at_limit.push_str(&"x".repeat(MAX_THEME_BYTES - at_limit.len() - 1));
        at_limit.push('\n');
        assert!(
            parse_theme_file("big", at_limit.as_bytes()).is_ok(),
            "64 KiB is allowed"
        );
        let refused =
            |slug: &str, bytes: &[u8]| parse_theme_file(slug, bytes).unwrap_err().to_string();
        assert_eq!(
            refused("big", format!("{at_limit}\n").as_bytes()),
            "[themes] big.toml: larger than 64 KiB"
        );
        assert_eq!(
            refused("latin", b"name = \"caf\xe9\"\n"),
            "[themes] latin.toml: not valid UTF-8"
        );
        assert!(refused("half", b"foreground = \"#ffffff\"\n")
            .starts_with("[themes] half.toml: not a valid theme"));
    }

    #[test]
    fn a_display_name_is_cleaned_trimmed_and_cut_else_the_slug() {
        assert_eq!(
            clean_display_name(Some("  No\u{7}rd\u{1b} "), "nord"),
            "Nord"
        );
        assert_eq!(
            clean_display_name(Some(" \u{7} "), "nord"),
            "nord",
            "empty → slug"
        );
        assert_eq!(clean_display_name(None, "nord"), "nord", "missing → slug");
        let long = "é".repeat(MAX_DISPLAY_NAME_CHARS + 10);
        assert_eq!(
            clean_display_name(Some(&long), "x").chars().count(),
            MAX_DISPLAY_NAME_CHARS
        );
    }

    /// Adversary: markup and entities are kept as typed; labels show them as plain text.
    #[test]
    fn theme_library_adversary_a_markup_display_name_is_kept_as_typed() {
        let markup = "<b>Bold</b> &amp; <span foreground='red'>x</span>";
        assert_eq!(clean_display_name(Some(markup), "b"), markup);
    }

    /// Adversary: only `*.toml` with a stem passing the name rules is a theme.
    #[test]
    fn theme_library_adversary_file_names() {
        assert_eq!(theme_slug_of("my theme.v2.toml"), Some("my theme.v2"));
        assert_eq!(theme_slug_of("Nord.toml"), Some("Nord"), "case kept");
        for name in [
            ".nord.toml",
            "nord.toml~",
            "#nord.toml#",
            "nord.toml.swp",
            "nord.TOML",
            "~home.toml",
            "a/b.toml",
            "a\0b.toml",
            "a\u{1b}[31mb.toml",
        ] {
            assert_eq!(theme_slug_of(name), None, "{name:?}");
        }
    }
}
