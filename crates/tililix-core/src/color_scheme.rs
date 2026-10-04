//! Color scheme definitions and bundled theme data.
//!
//! A color scheme is a named set of 16 ANSI palette colors plus
//! foreground, background, and cursor colors. Bundled schemes are
//! compiled into the binary from embedded TOML files; user-defined
//! schemes in `config.toml` override bundled ones with the same name.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;

use crate::config::HexColor;

/// Slug of the built-in default color scheme (used by `Profile::default()` and
/// as the ultimate fallback in `resolve_color_scheme`).
pub const DEFAULT_SCHEME: &str = "tililix";

/// A named terminal color scheme.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorScheme {
    /// Display name of the scheme (matches the slug / HashMap key).
    pub name: String,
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

/// Raw TOML representation of a theme file.
///
/// Theme files also carry a `name` key; serde skips it because the scheme
/// is named by the slug passed to [`parse_scheme_toml`].
#[derive(Deserialize)]
struct ThemeToml {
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
const BUNDLED_TOML: &[(&str, &str)] = &[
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

/// Parses a TOML theme string into a [`ColorScheme`].
///
/// The `slug` parameter is used as the scheme's `name` (matching the HashMap
/// key convention). A `name` key in the TOML is ignored.
///
/// Returns `None` if the TOML is malformed or any hex color fails to parse.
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

/// Returns all bundled color schemes, keyed by slug.
///
/// Initialized once via `LazyLock`. Each embedded TOML theme file is parsed
/// on first access. User-defined schemes in `config.toml` override bundled
/// ones with the same name.
pub fn bundled_color_schemes() -> &'static HashMap<String, ColorScheme> {
    static BUNDLED: LazyLock<HashMap<String, ColorScheme>> =
        LazyLock::new(|| load_bundled(BUNDLED_TOML));
    &BUNDLED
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
    fn bundled_has_43_schemes() {
        assert_eq!(bundled_color_schemes().len(), 43);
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
