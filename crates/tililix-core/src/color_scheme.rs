//! Color scheme definitions and bundled theme data.
//!
//! A color scheme is a named set of 16 ANSI palette colors plus
//! foreground, background, and cursor colors. Bundled schemes are
//! compiled into the binary; user-defined schemes in `config.toml`
//! override bundled ones with the same name.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::config::HexColor;

/// A named terminal color scheme.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorScheme {
    /// Display name of the scheme.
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

/// Shorthand to build a `HexColor` from literal RGB bytes.
const fn hex(r: u8, g: u8, b: u8) -> HexColor {
    HexColor { r, g, b }
}

/// Returns all bundled color schemes, keyed by name.
///
/// Initialized once via `LazyLock`. User-defined schemes in `config.toml`
/// override bundled ones with the same name.
pub fn bundled_color_schemes() -> &'static HashMap<String, ColorScheme> {
    static BUNDLED: LazyLock<HashMap<String, ColorScheme>> = LazyLock::new(|| {
        let schemes = bundled_scheme_list();
        let mut map = HashMap::with_capacity(schemes.len());
        for s in schemes {
            map.insert(s.name.clone(), s);
        }
        map
    });
    &BUNDLED
}

/// Builds the list of all bundled color schemes.
fn bundled_scheme_list() -> Vec<ColorScheme> {
    vec![
        // --- Catppuccin ---
        ColorScheme {
            name: "catppuccin-mocha".to_string(),
            foreground: hex(0xcd, 0xd6, 0xf4),
            background: hex(0x1e, 0x1e, 0x2e),
            cursor: hex(0xf5, 0xe0, 0xdc),
            palette: [
                hex(0x45, 0x47, 0x5a), // 0: black
                hex(0xf3, 0x8b, 0xa8), // 1: red
                hex(0xa6, 0xe3, 0xa1), // 2: green
                hex(0xf9, 0xe2, 0xaf), // 3: yellow
                hex(0x89, 0xb4, 0xfa), // 4: blue
                hex(0xf5, 0xc2, 0xe7), // 5: magenta
                hex(0x94, 0xe2, 0xd5), // 6: cyan
                hex(0xba, 0xc2, 0xde), // 7: white
                hex(0x58, 0x5b, 0x70), // 8: bright black
                hex(0xf3, 0x8b, 0xa8), // 9: bright red
                hex(0xa6, 0xe3, 0xa1), // 10: bright green
                hex(0xf9, 0xe2, 0xaf), // 11: bright yellow
                hex(0x89, 0xb4, 0xfa), // 12: bright blue
                hex(0xf5, 0xc2, 0xe7), // 13: bright magenta
                hex(0x94, 0xe2, 0xd5), // 14: bright cyan
                hex(0xa6, 0xad, 0xc8), // 15: bright white
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
