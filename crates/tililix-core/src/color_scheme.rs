//! Colour themes: the `ColorScheme` type, theme-file parsing, the compiled-in themes and
//! the lookup profiles go through. Lookups see the themes folder's library and the
//! compiled-in `tililix` and `tililix-light` only.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;

use crate::config::{ConfigWarning, HexColor};
use crate::theme_library::ThemeLibrary;

/// Slug of the built-in default color scheme (used by `Profile::default()` and
/// as the ultimate fallback in `resolve_color_scheme`).
pub const DEFAULT_SCHEME: &str = "tililix";

/// Slug of the built-in light theme, the default of a new profile on a light desktop.
pub const DEFAULT_LIGHT_SCHEME: &str = "tililix-light";

/// The scheme a new profile starts with: dark desktop gets [`DEFAULT_SCHEME`], light gets
/// [`DEFAULT_LIGHT_SCHEME`].
pub fn default_scheme_for(dark: bool) -> &'static str {
    if dark {
        DEFAULT_SCHEME
    } else {
        DEFAULT_LIGHT_SCHEME
    }
}

/// Whether `slug` is a compiled-in theme that pickers offer even without a file in the
/// themes folder.
pub fn is_built_in(slug: &str) -> bool {
    slug == DEFAULT_SCHEME || slug == DEFAULT_LIGHT_SCHEME
}

/// A terminal colour theme: 16 ANSI colours plus foreground, background and cursor.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorScheme {
    /// The slug: the file stem, the key profiles name the theme by.
    pub name: String,
    /// The file's `name` key under [`crate::theme_library::clean_display_name`]'s rules, else
    /// the slug. Shown as plain text, never markup.
    pub display_name: String,
    /// Default foreground color.
    pub foreground: HexColor,
    /// Default background color.
    pub background: HexColor,
    /// Cursor color.
    pub cursor: HexColor,
    /// 16 ANSI palette colors (indices 0-15).
    pub palette: [HexColor; 16],
}

// ---------------------------------------------------------------------------
// TOML deserialization helpers (private)
// ---------------------------------------------------------------------------

/// Raw TOML representation of a theme file. `name` is read as any value so a non-string
/// title only loses the title, never the theme.
#[derive(Deserialize)]
struct ThemeToml {
    #[serde(default)]
    name: Option<toml::Value>,
    foreground: String,
    background: String,
    cursor: String,
    palette: PaletteToml,
}

/// The `[palette]` table inside a theme TOML file.
#[derive(Deserialize)]
struct PaletteToml {
    black: String,
    red: String,
    green: String,
    yellow: String,
    blue: String,
    magenta: String,
    cyan: String,
    white: String,
    bright_black: String,
    bright_red: String,
    bright_green: String,
    bright_yellow: String,
    bright_blue: String,
    bright_magenta: String,
    bright_cyan: String,
    bright_white: String,
}

// ---------------------------------------------------------------------------
// Embedded TOML theme data
// ---------------------------------------------------------------------------

/// Tuples of `(slug, toml_source)` for every bundled theme.
///
/// The slug is the filename without `.toml` and becomes the HashMap key
/// and `ColorScheme::name`.
pub(crate) const BUNDLED_TOML: &[(&str, &str)] = &[
    ("aci", include_str!("../../../data/themes/aci.toml")),
    ("aco", include_str!("../../../data/themes/aco.toml")),
    (
        "ayu-dark",
        include_str!("../../../data/themes/ayu-dark.toml"),
    ),
    (
        "ayu-light",
        include_str!("../../../data/themes/ayu-light.toml"),
    ),
    (
        "ayu-mirage",
        include_str!("../../../data/themes/ayu-mirage.toml"),
    ),
    (
        "base16-twilight-dark",
        include_str!("../../../data/themes/base16-twilight-dark.toml"),
    ),
    (
        "catppuccin-frappe",
        include_str!("../../../data/themes/catppuccin-frappe.toml"),
    ),
    (
        "catppuccin-latte",
        include_str!("../../../data/themes/catppuccin-latte.toml"),
    ),
    (
        "catppuccin-macchiato",
        include_str!("../../../data/themes/catppuccin-macchiato.toml"),
    ),
    (
        "catppuccin-mocha",
        include_str!("../../../data/themes/catppuccin-mocha.toml"),
    ),
    ("dracula", include_str!("../../../data/themes/dracula.toml")),
    (
        "everforest-dark",
        include_str!("../../../data/themes/everforest-dark.toml"),
    ),
    (
        "everforest-light-medium",
        include_str!("../../../data/themes/everforest-light-medium.toml"),
    ),
    (
        "github-dark",
        include_str!("../../../data/themes/github-dark.toml"),
    ),
    (
        "github-light",
        include_str!("../../../data/themes/github-light.toml"),
    ),
    (
        "gruvbox-dark",
        include_str!("../../../data/themes/gruvbox-dark.toml"),
    ),
    (
        "gruvbox-light",
        include_str!("../../../data/themes/gruvbox-light.toml"),
    ),
    (
        "kanagawa",
        include_str!("../../../data/themes/kanagawa.toml"),
    ),
    (
        "kanagawa-light",
        include_str!("../../../data/themes/kanagawa-light.toml"),
    ),
    ("linux", include_str!("../../../data/themes/linux.toml")),
    (
        "material",
        include_str!("../../../data/themes/material.toml"),
    ),
    (
        "monokai-dark",
        include_str!("../../../data/themes/monokai-dark.toml"),
    ),
    (
        "monokai-pro",
        include_str!("../../../data/themes/monokai-pro.toml"),
    ),
    ("nord", include_str!("../../../data/themes/nord.toml")),
    (
        "one-dark",
        include_str!("../../../data/themes/one-dark.toml"),
    ),
    (
        "one-light",
        include_str!("../../../data/themes/one-light.toml"),
    ),
    ("orchis", include_str!("../../../data/themes/orchis.toml")),
    (
        "palenight",
        include_str!("../../../data/themes/palenight.toml"),
    ),
    ("paper", include_str!("../../../data/themes/paper.toml")),
    (
        "rose-pine",
        include_str!("../../../data/themes/rose-pine.toml"),
    ),
    (
        "rose-pine-dawn",
        include_str!("../../../data/themes/rose-pine-dawn.toml"),
    ),
    (
        "rose-pine-moon",
        include_str!("../../../data/themes/rose-pine-moon.toml"),
    ),
    (
        "selenized-light",
        include_str!("../../../data/themes/selenized-light.toml"),
    ),
    (
        "solarized-dark",
        include_str!("../../../data/themes/solarized-dark.toml"),
    ),
    (
        "solarized-light",
        include_str!("../../../data/themes/solarized-light.toml"),
    ),
    (
        "synthwave-84",
        include_str!("../../../data/themes/synthwave-84.toml"),
    ),
    ("tango", include_str!("../../../data/themes/tango.toml")),
    ("tililix", include_str!("../../../data/themes/tililix.toml")),
    (
        "tililix-light",
        include_str!("../../../data/themes/tililix-light.toml"),
    ),
    (
        "tokyo-night",
        include_str!("../../../data/themes/tokyo-night.toml"),
    ),
    (
        "tokyo-night-day",
        include_str!("../../../data/themes/tokyo-night-day.toml"),
    ),
    (
        "tokyo-night-storm",
        include_str!("../../../data/themes/tokyo-night-storm.toml"),
    ),
    ("ura", include_str!("../../../data/themes/ura.toml")),
    ("yaru", include_str!("../../../data/themes/yaru.toml")),
];

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Returns the names of featured (curated) color schemes, in display order.
///
/// These are shown by default in the scheme picker popover.
/// The full list is available via "All themes".
pub fn featured_scheme_names() -> &'static [&'static str] {
    &[
        "catppuccin-mocha",
        "solarized-dark",
        "dracula",
        "nord",
        "gruvbox-dark",
        "tokyo-night",
        "one-dark",
        "rose-pine",
        "solarized-light",
    ]
}

/// Parses a theme file's text. `slug` (the file stem) becomes `name`; the `name` key, cleaned,
/// becomes `display_name`. `None` when the TOML is malformed or a colour is missing or not
/// `#rrggbb`.
pub fn parse_scheme_toml(slug: &str, toml_str: &str) -> Option<ColorScheme> {
    let raw: ThemeToml = toml::from_str(toml_str).ok()?;

    let foreground = HexColor::from_hex(&raw.foreground)?;
    let background = HexColor::from_hex(&raw.background)?;
    let cursor = HexColor::from_hex(&raw.cursor)?;

    let p = &raw.palette;
    let palette = [
        HexColor::from_hex(&p.black)?,
        HexColor::from_hex(&p.red)?,
        HexColor::from_hex(&p.green)?,
        HexColor::from_hex(&p.yellow)?,
        HexColor::from_hex(&p.blue)?,
        HexColor::from_hex(&p.magenta)?,
        HexColor::from_hex(&p.cyan)?,
        HexColor::from_hex(&p.white)?,
        HexColor::from_hex(&p.bright_black)?,
        HexColor::from_hex(&p.bright_red)?,
        HexColor::from_hex(&p.bright_green)?,
        HexColor::from_hex(&p.bright_yellow)?,
        HexColor::from_hex(&p.bright_blue)?,
        HexColor::from_hex(&p.bright_magenta)?,
        HexColor::from_hex(&p.bright_cyan)?,
        HexColor::from_hex(&p.bright_white)?,
    ];

    Some(ColorScheme {
        name: slug.to_string(),
        display_name: crate::theme_library::clean_display_name(
            raw.name.as_ref().and_then(toml::Value::as_str),
            slug,
        ),
        foreground,
        background,
        cursor,
        palette,
    })
}

/// Parses bundled `(slug, toml)` pairs, skipping and warning about broken ones.
///
/// Public only so the logging integration test can feed it a broken entry.
#[doc(hidden)]
pub fn load_bundled(entries: &[(&str, &str)]) -> HashMap<String, ColorScheme> {
    let mut map = HashMap::with_capacity(entries.len());
    for &(slug, toml_src) in entries {
        match parse_scheme_toml(slug, toml_src) {
            Some(scheme) => {
                map.insert(slug.to_string(), scheme);
            }
            None => log::warn!("failed to parse bundled theme \"{slug}\""),
        }
    }
    map
}

/// The compiled-in themes, keyed by slug, parsed once. Content for the copies a first launch
/// writes and for Restore, plus [`default_scheme`]; lookups never consult the rest.
pub fn bundled_color_schemes() -> &'static HashMap<String, ColorScheme> {
    static BUNDLED: LazyLock<HashMap<String, ColorScheme>> =
        LazyLock::new(|| load_bundled(BUNDLED_TOML));
    &BUNDLED
}

/// The compiled-in `tililix` theme: the fallback of every lookup. See [`built_in_scheme`] for
/// the entries pickers add when the folder lacks them.
pub fn default_scheme() -> &'static ColorScheme {
    bundled_color_schemes()
        .get(DEFAULT_SCHEME)
        .expect("the bundled default theme parses (pinned by a test)")
}

/// The compiled-in copy of `slug` when [`is_built_in`], for pickers to add when the folder
/// lacks it.
pub fn built_in_scheme(slug: &str) -> Option<&'static ColorScheme> {
    if is_built_in(slug) {
        bundled_color_schemes().get(slug)
    } else {
        None
    }
}

/// The theme a profile names: the folder's, else its compiled-in copy, else `tililix`. A name
/// the folder lacks warns, except the [`is_built_in`] ones, which pickers always offer.
pub fn resolve_color_scheme<'a>(
    scheme_name: &str,
    themes: &'a ThemeLibrary,
) -> (&'a ColorScheme, Vec<ConfigWarning>) {
    if let Some(scheme) = themes.get(scheme_name) {
        return (scheme, Vec::new());
    }
    if let Some(scheme) = built_in_scheme(scheme_name) {
        return (scheme, Vec::new());
    }
    let mut warnings = Vec::new();
    if scheme_name != DEFAULT_SCHEME {
        warnings.push(ConfigWarning::InvalidValue {
            section: "themes".to_owned(),
            key: scheme_name.to_owned(),
            message: format!(
                "theme \"{scheme_name}\" is not in the themes folder, using {DEFAULT_SCHEME}"
            ),
        });
    }
    (default_scheme(), warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shorthand to build a `HexColor` from literal RGB bytes (test only).
    const fn hex(r: u8, g: u8, b: u8) -> HexColor {
        HexColor { r, g, b }
    }

    #[test]
    fn bundled_contains_catppuccin_mocha() {
        let schemes = bundled_color_schemes();
        let mocha = schemes
            .get("catppuccin-mocha")
            .expect("catppuccin-mocha should be bundled");
        assert_eq!(mocha.foreground, hex(0xcd, 0xd6, 0xf4));
        assert_eq!(mocha.background, hex(0x1e, 0x1e, 0x2e));
        assert_eq!(mocha.palette.len(), 16);
    }

    #[test]
    fn bundled_has_44_schemes() {
        assert_eq!(bundled_color_schemes().len(), 44);
    }

    #[test]
    fn bundled_schemes_all_have_16_palette_colors() {
        for (name, scheme) in bundled_color_schemes() {
            assert_eq!(
                scheme.palette.len(),
                16,
                "scheme {name} should have 16 palette colors"
            );
            assert_eq!(&scheme.name, name, "scheme name should match key");
        }
    }

    use crate::theme_library::ThemeLibrary;

    /// The folder's theme wins (its tililix too); tililix itself never warns.
    #[test]
    fn a_folder_theme_resolves_without_a_warning() {
        let mut own = default_scheme().clone();
        own.background = HexColor { r: 1, g: 2, b: 3 };
        let themes = ThemeLibrary::from_schemes([own.clone()]);
        assert_eq!(
            resolve_color_scheme(DEFAULT_SCHEME, &themes),
            (&own, Vec::new())
        );
        let none = ThemeLibrary::default();
        assert_eq!(
            resolve_color_scheme(DEFAULT_SCHEME, &none),
            (default_scheme(), Vec::new())
        );
    }

    #[test]
    fn tililix_light_is_ura_under_its_own_name() {
        let light = &bundled_color_schemes()[DEFAULT_LIGHT_SCHEME];
        let ura = &bundled_color_schemes()["ura"];
        assert_eq!(light.display_name, "Tililix Light");
        assert_eq!(
            (
                light.foreground,
                light.background,
                light.cursor,
                light.palette
            ),
            (ura.foreground, ura.background, ura.cursor, ura.palette)
        );
        assert_eq!(default_scheme().display_name, "Tililix");
    }

    /// A profile naming tililix-light with no file gets the compiled-in copy, silently.
    #[test]
    fn tililix_light_resolves_without_a_file_or_a_warning() {
        let none = ThemeLibrary::default();
        let (scheme, warnings) = resolve_color_scheme(DEFAULT_LIGHT_SCHEME, &none);
        assert_eq!(scheme.name, DEFAULT_LIGHT_SCHEME);
        assert!(warnings.is_empty());
    }

    #[test]
    fn a_new_profile_follows_the_desktop_brightness() {
        assert_eq!(default_scheme_for(true), "tililix");
        assert_eq!(default_scheme_for(false), "tililix-light");
        assert!(is_built_in("tililix") && is_built_in("tililix-light") && !is_built_in("ura"));
        assert_eq!(built_in_scheme("ura"), None);
    }

    /// A profile naming a deleted theme gets the compiled-in tililix, with a warning; the
    /// other compiled-in themes are never consulted.
    #[test]
    fn a_deleted_theme_falls_back_to_tililix_with_a_warning() {
        let empty = ThemeLibrary::default();
        let (scheme, warnings) = resolve_color_scheme("dracula", &empty);

        assert_eq!(scheme, default_scheme(), "not the bundled dracula");
        assert_eq!(
            warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
            ["[themes] dracula: theme \"dracula\" is not in the themes folder, using tililix"]
        );
    }

    #[test]
    fn the_name_key_is_the_display_name_and_the_slug_stays_the_name() {
        let nord = parse_scheme_toml("nord", include_str!("../../../data/themes/nord.toml"))
            .expect("nord parses");
        assert_eq!(
            (nord.name.as_str(), nord.display_name.as_str()),
            ("nord", "Nord")
        );
        let body = include_str!("../../../data/themes/nord.toml")
            .split_once('\n')
            .expect("a first line")
            .1;
        let numbered = parse_scheme_toml("mine", &format!("name = 5\n{body}"))
            .expect("a non-string name loses only the title");
        assert_eq!(numbered.display_name, "mine");
        assert_eq!(default_scheme().display_name, "Tililix");
    }

    #[test]
    fn parse_valid_toml() {
        let toml = r##"
name = "Test Theme"
foreground = "#AABBCC"
background = "#112233"
cursor = "#DDEEFF"

[palette]
black = "#000000"
red = "#FF0000"
green = "#00FF00"
yellow = "#FFFF00"
blue = "#0000FF"
magenta = "#FF00FF"
cyan = "#00FFFF"
white = "#FFFFFF"
bright_black = "#808080"
bright_red = "#FF8080"
bright_green = "#80FF80"
bright_yellow = "#FFFF80"
bright_blue = "#8080FF"
bright_magenta = "#FF80FF"
bright_cyan = "#80FFFF"
bright_white = "#F0F0F0"
"##;
        let scheme = parse_scheme_toml("test-theme", toml).expect("should parse");
        assert_eq!(scheme.name, "test-theme");
        assert_eq!(scheme.foreground, hex(0xaa, 0xbb, 0xcc));
        assert_eq!(scheme.background, hex(0x11, 0x22, 0x33));
        assert_eq!(scheme.cursor, hex(0xdd, 0xee, 0xff));
        assert_eq!(scheme.palette[0], hex(0x00, 0x00, 0x00)); // black
        assert_eq!(scheme.palette[1], hex(0xff, 0x00, 0x00)); // red
        assert_eq!(scheme.palette[15], hex(0xf0, 0xf0, 0xf0)); // bright white
    }

    #[test]
    fn parse_invalid_toml_returns_none() {
        assert!(parse_scheme_toml("bad", "not valid toml {{{").is_none());
    }

    #[test]
    fn parse_bad_hex_returns_none() {
        let toml = r##"
name = "Bad"
foreground = "#ZZZZZZ"
background = "#112233"
cursor = "#DDEEFF"

[palette]
black = "#000000"
red = "#FF0000"
green = "#00FF00"
yellow = "#FFFF00"
blue = "#0000FF"
magenta = "#FF00FF"
cyan = "#00FFFF"
white = "#FFFFFF"
bright_black = "#808080"
bright_red = "#FF8080"
bright_green = "#80FF80"
bright_yellow = "#FFFF80"
bright_blue = "#8080FF"
bright_magenta = "#FF80FF"
bright_cyan = "#80FFFF"
bright_white = "#F0F0F0"
"##;
        assert!(parse_scheme_toml("bad-hex", toml).is_none());
    }

    #[test]
    fn parse_missing_palette_field_returns_none() {
        let toml = r##"
name = "Incomplete"
foreground = "#AABBCC"
background = "#112233"
cursor = "#DDEEFF"

[palette]
black = "#000000"
red = "#FF0000"
"##;
        assert!(parse_scheme_toml("incomplete", toml).is_none());
    }

    #[test]
    fn featured_schemes_all_exist_in_bundled() {
        let bundled = bundled_color_schemes();
        for name in featured_scheme_names() {
            assert!(
                bundled.contains_key(*name),
                "featured scheme '{name}' not found in bundled schemes"
            );
        }
    }

    #[test]
    fn featured_schemes_has_expected_count() {
        assert_eq!(featured_scheme_names().len(), 9);
    }
}
