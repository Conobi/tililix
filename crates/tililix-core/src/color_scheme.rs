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
        // --- Aci (Gogh) ---
        ColorScheme {
            name: "aci".to_string(),
            foreground: hex(0xb4, 0xe1, 0xfd),
            background: hex(0x0d, 0x19, 0x26),
            cursor: hex(0xb4, 0xe1, 0xfd),
            palette: [
                hex(0x36, 0x36, 0x36), // 0: black
                hex(0xff, 0x08, 0x83), // 1: red
                hex(0x83, 0xff, 0x08), // 2: green
                hex(0xff, 0x83, 0x08), // 3: yellow
                hex(0x08, 0x83, 0xff), // 4: blue
                hex(0x83, 0x08, 0xff), // 5: magenta
                hex(0x08, 0xff, 0x83), // 6: cyan
                hex(0xb6, 0xb6, 0xb6), // 7: white
                hex(0x42, 0x42, 0x42), // 8: bright black
                hex(0xff, 0x1e, 0x8e), // 9: bright red
                hex(0x8e, 0xff, 0x1e), // 10: bright green
                hex(0xff, 0x8e, 0x1e), // 11: bright yellow
                hex(0x1e, 0x8e, 0xff), // 12: bright blue
                hex(0x8e, 0x1e, 0xff), // 13: bright magenta
                hex(0x1e, 0xff, 0x8e), // 14: bright cyan
                hex(0xc2, 0xc2, 0xc2), // 15: bright white
            ],
        },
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
        ColorScheme {
            name: "catppuccin-macchiato".to_string(),
            foreground: hex(0xca, 0xd3, 0xf5),
            background: hex(0x24, 0x27, 0x3a),
            cursor: hex(0xf4, 0xdb, 0xd6),
            palette: [
                hex(0x49, 0x4d, 0x64), // 0: black
                hex(0xed, 0x87, 0x96), // 1: red
                hex(0xa6, 0xda, 0x95), // 2: green
                hex(0xee, 0xd4, 0x9f), // 3: yellow
                hex(0x8a, 0xad, 0xf4), // 4: blue
                hex(0xf5, 0xbd, 0xe6), // 5: magenta
                hex(0x8b, 0xd5, 0xca), // 6: cyan
                hex(0xb8, 0xc0, 0xe0), // 7: white
                hex(0x5b, 0x60, 0x78), // 8: bright black
                hex(0xed, 0x87, 0x96), // 9: bright red
                hex(0xa6, 0xda, 0x95), // 10: bright green
                hex(0xee, 0xd4, 0x9f), // 11: bright yellow
                hex(0x8a, 0xad, 0xf4), // 12: bright blue
                hex(0xf5, 0xbd, 0xe6), // 13: bright magenta
                hex(0x8b, 0xd5, 0xca), // 14: bright cyan
                hex(0xa5, 0xad, 0xcb), // 15: bright white
            ],
        },
        ColorScheme {
            name: "catppuccin-frappe".to_string(),
            foreground: hex(0xc6, 0xd0, 0xf5),
            background: hex(0x30, 0x34, 0x46),
            cursor: hex(0xf2, 0xd5, 0xcf),
            palette: [
                hex(0x51, 0x57, 0x6d), // 0: black
                hex(0xe7, 0x82, 0x84), // 1: red
                hex(0xa6, 0xd1, 0x89), // 2: green
                hex(0xe5, 0xc8, 0x90), // 3: yellow
                hex(0x8c, 0xaa, 0xee), // 4: blue
                hex(0xf4, 0xb8, 0xe4), // 5: magenta
                hex(0x81, 0xc8, 0xbe), // 6: cyan
                hex(0xb5, 0xbf, 0xe2), // 7: white
                hex(0x62, 0x68, 0x80), // 8: bright black
                hex(0xe7, 0x82, 0x84), // 9: bright red
                hex(0xa6, 0xd1, 0x89), // 10: bright green
                hex(0xe5, 0xc8, 0x90), // 11: bright yellow
                hex(0x8c, 0xaa, 0xee), // 12: bright blue
                hex(0xf4, 0xb8, 0xe4), // 13: bright magenta
                hex(0x81, 0xc8, 0xbe), // 14: bright cyan
                hex(0xa5, 0xad, 0xce), // 15: bright white
            ],
        },
        ColorScheme {
            name: "catppuccin-latte".to_string(),
            foreground: hex(0x4c, 0x4f, 0x69),
            background: hex(0xef, 0xf1, 0xf5),
            cursor: hex(0xdc, 0x8a, 0x78),
            palette: [
                hex(0x5c, 0x5f, 0x77), // 0: black
                hex(0xd2, 0x0f, 0x39), // 1: red
                hex(0x40, 0xa0, 0x2b), // 2: green
                hex(0xdf, 0x8e, 0x1d), // 3: yellow
                hex(0x1e, 0x66, 0xf5), // 4: blue
                hex(0xea, 0x76, 0xcb), // 5: magenta
                hex(0x17, 0x92, 0x99), // 6: cyan
                hex(0xac, 0xb0, 0xbe), // 7: white
                hex(0xac, 0xb0, 0xbe), // 8: bright black
                hex(0xd2, 0x0f, 0x39), // 9: bright red
                hex(0x40, 0xa0, 0x2b), // 10: bright green
                hex(0xdf, 0x8e, 0x1d), // 11: bright yellow
                hex(0x1e, 0x66, 0xf5), // 12: bright blue
                hex(0xea, 0x76, 0xcb), // 13: bright magenta
                hex(0x17, 0x92, 0x99), // 14: bright cyan
                hex(0xbc, 0xc0, 0xcc), // 15: bright white
            ],
        },
        // --- Dracula ---
        ColorScheme {
            name: "dracula".to_string(),
            foreground: hex(0xf8, 0xf8, 0xf2),
            background: hex(0x28, 0x2a, 0x36),
            cursor: hex(0xf8, 0xf8, 0xf2),
            palette: [
                hex(0x21, 0x22, 0x2c), // 0: black
                hex(0xff, 0x55, 0x55), // 1: red
                hex(0x50, 0xfa, 0x7b), // 2: green
                hex(0xf1, 0xfa, 0x8c), // 3: yellow
                hex(0xbd, 0x93, 0xf9), // 4: blue
                hex(0xff, 0x79, 0xc6), // 5: magenta
                hex(0x8b, 0xe9, 0xfd), // 6: cyan
                hex(0xf8, 0xf8, 0xf2), // 7: white
                hex(0x62, 0x72, 0xa4), // 8: bright black
                hex(0xff, 0x6e, 0x6e), // 9: bright red
                hex(0x69, 0xff, 0x94), // 10: bright green
                hex(0xff, 0xff, 0xa5), // 11: bright yellow
                hex(0xd6, 0xac, 0xff), // 12: bright blue
                hex(0xff, 0x92, 0xdf), // 13: bright magenta
                hex(0xa4, 0xff, 0xff), // 14: bright cyan
                hex(0xff, 0xff, 0xff), // 15: bright white
            ],
        },
        // --- Gruvbox ---
        ColorScheme {
            name: "gruvbox-dark".to_string(),
            foreground: hex(0xeb, 0xdb, 0xb2),
            background: hex(0x28, 0x28, 0x28),
            cursor: hex(0xeb, 0xdb, 0xb2),
            palette: [
                hex(0x28, 0x28, 0x28), // 0: black
                hex(0xcc, 0x24, 0x1d), // 1: red
                hex(0x98, 0x97, 0x1a), // 2: green
                hex(0xd7, 0x99, 0x21), // 3: yellow
                hex(0x45, 0x85, 0x88), // 4: blue
                hex(0xb1, 0x62, 0x86), // 5: magenta
                hex(0x68, 0x9d, 0x6a), // 6: cyan
                hex(0xa8, 0x99, 0x84), // 7: white
                hex(0x92, 0x83, 0x74), // 8: bright black
                hex(0xfb, 0x49, 0x34), // 9: bright red
                hex(0xb8, 0xbb, 0x26), // 10: bright green
                hex(0xfa, 0xbd, 0x2f), // 11: bright yellow
                hex(0x83, 0xa5, 0x98), // 12: bright blue
                hex(0xd3, 0x86, 0x9b), // 13: bright magenta
                hex(0x8e, 0xc0, 0x7c), // 14: bright cyan
                hex(0xfb, 0xf1, 0xc7), // 15: bright white
            ],
        },
        ColorScheme {
            name: "gruvbox-light".to_string(),
            foreground: hex(0x3c, 0x38, 0x36),
            background: hex(0xfb, 0xf1, 0xc7),
            cursor: hex(0x3c, 0x38, 0x36),
            palette: [
                hex(0xfb, 0xf1, 0xc7), // 0: black
                hex(0xcc, 0x24, 0x1d), // 1: red
                hex(0x98, 0x97, 0x1a), // 2: green
                hex(0xd7, 0x99, 0x21), // 3: yellow
                hex(0x45, 0x85, 0x88), // 4: blue
                hex(0xb1, 0x62, 0x86), // 5: magenta
                hex(0x68, 0x9d, 0x6a), // 6: cyan
                hex(0x7c, 0x6f, 0x64), // 7: white
                hex(0x92, 0x83, 0x74), // 8: bright black
                hex(0x9d, 0x00, 0x06), // 9: bright red
                hex(0x79, 0x74, 0x0e), // 10: bright green
                hex(0xb5, 0x76, 0x14), // 11: bright yellow
                hex(0x07, 0x66, 0x78), // 12: bright blue
                hex(0x8f, 0x3f, 0x71), // 13: bright magenta
                hex(0x42, 0x7b, 0x58), // 14: bright cyan
                hex(0x3c, 0x38, 0x36), // 15: bright white
            ],
        },
        // --- Nord ---
        ColorScheme {
            name: "nord".to_string(),
            foreground: hex(0xd8, 0xde, 0xe9),
            background: hex(0x2e, 0x34, 0x40),
            cursor: hex(0xd8, 0xde, 0xe9),
            palette: [
                hex(0x3b, 0x42, 0x52), // 0: black
                hex(0xbf, 0x61, 0x6a), // 1: red
                hex(0xa3, 0xbe, 0x8c), // 2: green
                hex(0xeb, 0xcb, 0x8b), // 3: yellow
                hex(0x81, 0xa1, 0xc1), // 4: blue
                hex(0xb4, 0x8e, 0xad), // 5: magenta
                hex(0x88, 0xc0, 0xd0), // 6: cyan
                hex(0xe5, 0xe9, 0xf0), // 7: white
                hex(0x4c, 0x56, 0x6a), // 8: bright black
                hex(0xbf, 0x61, 0x6a), // 9: bright red
                hex(0xa3, 0xbe, 0x8c), // 10: bright green
                hex(0xeb, 0xcb, 0x8b), // 11: bright yellow
                hex(0x81, 0xa1, 0xc1), // 12: bright blue
                hex(0xb4, 0x8e, 0xad), // 13: bright magenta
                hex(0x8f, 0xbc, 0xbb), // 14: bright cyan
                hex(0xec, 0xef, 0xf4), // 15: bright white
            ],
        },
        // --- Solarized ---
        ColorScheme {
            name: "solarized-dark".to_string(),
            foreground: hex(0x83, 0x94, 0x96),
            background: hex(0x00, 0x2b, 0x36),
            cursor: hex(0x93, 0xa1, 0xa1),
            palette: [
                hex(0x07, 0x36, 0x42), // 0: black
                hex(0xdc, 0x32, 0x2f), // 1: red
                hex(0x85, 0x99, 0x00), // 2: green
                hex(0xb5, 0x89, 0x00), // 3: yellow
                hex(0x26, 0x8b, 0xd2), // 4: blue
                hex(0xd3, 0x36, 0x82), // 5: magenta
                hex(0x2a, 0xa1, 0x98), // 6: cyan
                hex(0xee, 0xe8, 0xd5), // 7: white
                hex(0x00, 0x2b, 0x36), // 8: bright black
                hex(0xcb, 0x4b, 0x16), // 9: bright red
                hex(0x58, 0x6e, 0x75), // 10: bright green
                hex(0x65, 0x7b, 0x83), // 11: bright yellow
                hex(0x83, 0x94, 0x96), // 12: bright blue
                hex(0x6c, 0x71, 0xc4), // 13: bright magenta
                hex(0x93, 0xa1, 0xa1), // 14: bright cyan
                hex(0xfd, 0xf6, 0xe3), // 15: bright white
            ],
        },
        ColorScheme {
            name: "solarized-light".to_string(),
            foreground: hex(0x65, 0x7b, 0x83),
            background: hex(0xfd, 0xf6, 0xe3),
            cursor: hex(0x58, 0x6e, 0x75),
            palette: [
                hex(0xee, 0xe8, 0xd5), // 0: black
                hex(0xdc, 0x32, 0x2f), // 1: red
                hex(0x85, 0x99, 0x00), // 2: green
                hex(0xb5, 0x89, 0x00), // 3: yellow
                hex(0x26, 0x8b, 0xd2), // 4: blue
                hex(0xd3, 0x36, 0x82), // 5: magenta
                hex(0x2a, 0xa1, 0x98), // 6: cyan
                hex(0x07, 0x36, 0x42), // 7: white
                hex(0xfd, 0xf6, 0xe3), // 8: bright black
                hex(0xcb, 0x4b, 0x16), // 9: bright red
                hex(0x93, 0xa1, 0xa1), // 10: bright green
                hex(0x83, 0x94, 0x96), // 11: bright yellow
                hex(0x65, 0x7b, 0x83), // 12: bright blue
                hex(0x6c, 0x71, 0xc4), // 13: bright magenta
                hex(0x58, 0x6e, 0x75), // 14: bright cyan
                hex(0x00, 0x2b, 0x36), // 15: bright white
            ],
        },
        // --- Tokyo Night ---
        ColorScheme {
            name: "tokyo-night".to_string(),
            foreground: hex(0xc0, 0xca, 0xf5),
            background: hex(0x1a, 0x1b, 0x26),
            cursor: hex(0xc0, 0xca, 0xf5),
            palette: [
                hex(0x15, 0x16, 0x1e), // 0: black
                hex(0xf7, 0x76, 0x8e), // 1: red
                hex(0x9e, 0xce, 0x6a), // 2: green
                hex(0xe0, 0xaf, 0x68), // 3: yellow
                hex(0x7a, 0xa2, 0xf7), // 4: blue
                hex(0xbb, 0x9a, 0xf7), // 5: magenta
                hex(0x7d, 0xcf, 0xff), // 6: cyan
                hex(0xa9, 0xb1, 0xd6), // 7: white
                hex(0x41, 0x48, 0x68), // 8: bright black
                hex(0xff, 0x89, 0x9d), // 9: bright red
                hex(0x9f, 0xe0, 0x44), // 10: bright green
                hex(0xfa, 0xba, 0x4a), // 11: bright yellow
                hex(0x8d, 0xb0, 0xff), // 12: bright blue
                hex(0xc7, 0xa9, 0xff), // 13: bright magenta
                hex(0xa4, 0xda, 0xff), // 14: bright cyan
                hex(0xc0, 0xca, 0xf5), // 15: bright white
            ],
        },
        ColorScheme {
            name: "tokyo-night-storm".to_string(),
            foreground: hex(0xc0, 0xca, 0xf5),
            background: hex(0x24, 0x28, 0x3b),
            cursor: hex(0xc0, 0xca, 0xf5),
            palette: [
                hex(0x1d, 0x20, 0x2f), // 0: black
                hex(0xf7, 0x76, 0x8e), // 1: red
                hex(0x9e, 0xce, 0x6a), // 2: green
                hex(0xe0, 0xaf, 0x68), // 3: yellow
                hex(0x7a, 0xa2, 0xf7), // 4: blue
                hex(0xbb, 0x9a, 0xf7), // 5: magenta
                hex(0x7d, 0xcf, 0xff), // 6: cyan
                hex(0xa9, 0xb1, 0xd6), // 7: white
                hex(0x41, 0x48, 0x68), // 8: bright black
                hex(0xff, 0x89, 0x9d), // 9: bright red
                hex(0x9f, 0xe0, 0x44), // 10: bright green
                hex(0xfa, 0xba, 0x4a), // 11: bright yellow
                hex(0x8d, 0xb0, 0xff), // 12: bright blue
                hex(0xc7, 0xa9, 0xff), // 13: bright magenta
                hex(0xa4, 0xda, 0xff), // 14: bright cyan
                hex(0xc0, 0xca, 0xf5), // 15: bright white
            ],
        },
        ColorScheme {
            name: "tokyo-night-day".to_string(),
            foreground: hex(0x37, 0x60, 0xbf),
            background: hex(0xe1, 0xe2, 0xe7),
            cursor: hex(0x37, 0x60, 0xbf),
            palette: [
                hex(0xb4, 0xb5, 0xb9), // 0: black
                hex(0xf5, 0x2a, 0x65), // 1: red
                hex(0x58, 0x75, 0x39), // 2: green
                hex(0x8c, 0x6c, 0x3e), // 3: yellow
                hex(0x2e, 0x7d, 0xe9), // 4: blue
                hex(0x98, 0x54, 0xf1), // 5: magenta
                hex(0x00, 0x71, 0x97), // 6: cyan
                hex(0x61, 0x72, 0xb0), // 7: white
                hex(0xa1, 0xa6, 0xc5), // 8: bright black
                hex(0xff, 0x47, 0x74), // 9: bright red
                hex(0x5c, 0x85, 0x24), // 10: bright green
                hex(0xa2, 0x76, 0x29), // 11: bright yellow
                hex(0x35, 0x8a, 0xff), // 12: bright blue
                hex(0xa4, 0x63, 0xff), // 13: bright magenta
                hex(0x00, 0x7e, 0xa8), // 14: bright cyan
                hex(0x37, 0x60, 0xbf), // 15: bright white
            ],
        },
        // --- One ---
        ColorScheme {
            name: "one-dark".to_string(),
            foreground: hex(0xab, 0xb2, 0xbf),
            background: hex(0x1e, 0x21, 0x21),
            cursor: hex(0xbb, 0xbb, 0xbb),
            palette: [
                hex(0x1e, 0x21, 0x21), // 0: black
                hex(0xe0, 0x6c, 0x73), // 1: red
                hex(0x98, 0xc3, 0x79), // 2: green
                hex(0xd1, 0x9a, 0x66), // 3: yellow
                hex(0x61, 0xaf, 0xef), // 4: blue
                hex(0xc6, 0x78, 0xdd), // 5: magenta
                hex(0x56, 0xb6, 0xc2), // 6: cyan
                hex(0xab, 0xb2, 0xbf), // 7: white
                hex(0x5c, 0x63, 0x70), // 8: bright black
                hex(0xe0, 0x6c, 0x73), // 9: bright red
                hex(0x98, 0xc3, 0x79), // 10: bright green
                hex(0xd1, 0x9a, 0x66), // 11: bright yellow
                hex(0x61, 0xaf, 0xef), // 12: bright blue
                hex(0xc6, 0x78, 0xdd), // 13: bright magenta
                hex(0x56, 0xb6, 0xc2), // 14: bright cyan
                hex(0xff, 0xff, 0xff), // 15: bright white
            ],
        },
        ColorScheme {
            name: "one-light".to_string(),
            foreground: hex(0x2a, 0x2b, 0x2b),
            background: hex(0xf9, 0xf9, 0xf9),
            cursor: hex(0xbb, 0xbb, 0xbb),
            palette: [
                hex(0x00, 0x00, 0x00), // 0: black
                hex(0xdb, 0x3f, 0x3f), // 1: red
                hex(0x42, 0x8a, 0x3e), // 2: green
                hex(0x85, 0x54, 0x16), // 3: yellow
                hex(0x32, 0x57, 0xef), // 4: blue
                hex(0x93, 0x0a, 0x93), // 5: magenta
                hex(0x0e, 0x6f, 0xae), // 6: cyan
                hex(0x8f, 0x8f, 0x94), // 7: white
                hex(0x2a, 0x2b, 0x2b), // 8: bright black
                hex(0xdb, 0x3f, 0x3f), // 9: bright red
                hex(0x42, 0x8a, 0x3e), // 10: bright green
                hex(0x85, 0x54, 0x16), // 11: bright yellow
                hex(0x32, 0x57, 0xef), // 12: bright blue
                hex(0x93, 0x0a, 0x93), // 13: bright magenta
                hex(0x0e, 0x6f, 0xae), // 14: bright cyan
                hex(0xff, 0xff, 0xff), // 15: bright white
            ],
        },
        // --- Kanagawa ---
        ColorScheme {
            name: "kanagawa".to_string(),
            foreground: hex(0xdc, 0xd7, 0xba),
            background: hex(0x1f, 0x1f, 0x28),
            cursor: hex(0xc8, 0xc0, 0x93),
            palette: [
                hex(0x16, 0x16, 0x1d), // 0: black
                hex(0xc3, 0x40, 0x43), // 1: red
                hex(0x76, 0x94, 0x6a), // 2: green
                hex(0xc0, 0xa3, 0x6e), // 3: yellow
                hex(0x7e, 0x9c, 0xd8), // 4: blue
                hex(0x95, 0x7f, 0xb8), // 5: magenta
                hex(0x6a, 0x95, 0x89), // 6: cyan
                hex(0xc8, 0xc0, 0x93), // 7: white
                hex(0x72, 0x71, 0x69), // 8: bright black
                hex(0xe8, 0x24, 0x24), // 9: bright red
                hex(0x98, 0xbb, 0x6c), // 10: bright green
                hex(0xe6, 0xc3, 0x84), // 11: bright yellow
                hex(0x7f, 0xb4, 0xca), // 12: bright blue
                hex(0x93, 0x8a, 0xa9), // 13: bright magenta
                hex(0x7a, 0xa8, 0x9f), // 14: bright cyan
                hex(0xdc, 0xd7, 0xba), // 15: bright white
            ],
        },
        ColorScheme {
            name: "kanagawa-light".to_string(),
            foreground: hex(0x54, 0x54, 0x64),
            background: hex(0xf2, 0xec, 0xbc),
            cursor: hex(0x54, 0x54, 0x64),
            palette: [
                hex(0x1f, 0x1f, 0x28), // 0: black
                hex(0xc8, 0x40, 0x53), // 1: red
                hex(0x6f, 0x89, 0x4e), // 2: green
                hex(0x77, 0x71, 0x3f), // 3: yellow
                hex(0x4d, 0x69, 0x9b), // 4: blue
                hex(0xb3, 0x5b, 0x79), // 5: magenta
                hex(0x59, 0x7b, 0x75), // 6: cyan
                hex(0x54, 0x54, 0x64), // 7: white
                hex(0x8a, 0x89, 0x80), // 8: bright black
                hex(0xd7, 0x47, 0x4b), // 9: bright red
                hex(0x6e, 0x91, 0x5f), // 10: bright green
                hex(0x83, 0x6f, 0x4a), // 11: bright yellow
                hex(0x66, 0x93, 0xbf), // 12: bright blue
                hex(0x62, 0x4c, 0x83), // 13: bright magenta
                hex(0x5e, 0x85, 0x7a), // 14: bright cyan
                hex(0x43, 0x43, 0x6c), // 15: bright white
            ],
        },
        // --- Everforest ---
        ColorScheme {
            name: "everforest-dark".to_string(),
            foreground: hex(0xd3, 0xc6, 0xaa),
            background: hex(0x2d, 0x35, 0x3b),
            cursor: hex(0xd3, 0xc6, 0xaa),
            palette: [
                hex(0x47, 0x52, 0x58), // 0: black
                hex(0xe6, 0x7e, 0x80), // 1: red
                hex(0xa7, 0xc0, 0x80), // 2: green
                hex(0xdb, 0xbc, 0x7f), // 3: yellow
                hex(0x7f, 0xbb, 0xb3), // 4: blue
                hex(0xd6, 0x99, 0xb6), // 5: magenta
                hex(0x83, 0xc0, 0x92), // 6: cyan
                hex(0xd3, 0xc6, 0xaa), // 7: white
                hex(0x47, 0x52, 0x58), // 8: bright black
                hex(0xe6, 0x7e, 0x80), // 9: bright red
                hex(0xa7, 0xc0, 0x80), // 10: bright green
                hex(0xdb, 0xbc, 0x7f), // 11: bright yellow
                hex(0x7f, 0xbb, 0xb3), // 12: bright blue
                hex(0xd6, 0x99, 0xb6), // 13: bright magenta
                hex(0x83, 0xc0, 0x92), // 14: bright cyan
                hex(0xd3, 0xc6, 0xaa), // 15: bright white
            ],
        },
        ColorScheme {
            name: "everforest-light".to_string(),
            foreground: hex(0x5c, 0x6a, 0x72),
            background: hex(0xfd, 0xf6, 0xe3),
            cursor: hex(0x5c, 0x6a, 0x72),
            palette: [
                hex(0x5c, 0x6a, 0x72), // 0: black
                hex(0xf8, 0x55, 0x52), // 1: red
                hex(0x8d, 0xa1, 0x01), // 2: green
                hex(0xdf, 0xa0, 0x00), // 3: yellow
                hex(0x3a, 0x94, 0xc5), // 4: blue
                hex(0xdf, 0x69, 0xba), // 5: magenta
                hex(0x35, 0xa7, 0x7c), // 6: cyan
                hex(0xe0, 0xdc, 0xc7), // 7: white
                hex(0x5c, 0x6a, 0x72), // 8: bright black
                hex(0xf8, 0x55, 0x52), // 9: bright red
                hex(0x8d, 0xa1, 0x01), // 10: bright green
                hex(0xdf, 0xa0, 0x00), // 11: bright yellow
                hex(0x3a, 0x94, 0xc5), // 12: bright blue
                hex(0xdf, 0x69, 0xba), // 13: bright magenta
                hex(0x35, 0xa7, 0x7c), // 14: bright cyan
                hex(0xe0, 0xdc, 0xc7), // 15: bright white
            ],
        },
        // --- Rose Pine ---
        ColorScheme {
            name: "rose-pine".to_string(),
            foreground: hex(0xe0, 0xde, 0xf4),
            background: hex(0x19, 0x17, 0x24),
            cursor: hex(0x52, 0x4f, 0x67),
            palette: [
                hex(0x26, 0x23, 0x3a), // 0: black
                hex(0xeb, 0x6f, 0x92), // 1: red
                hex(0x31, 0x74, 0x8f), // 2: green
                hex(0xf6, 0xc1, 0x77), // 3: yellow
                hex(0x9c, 0xcf, 0xd8), // 4: blue
                hex(0xc4, 0xa7, 0xe7), // 5: magenta
                hex(0xeb, 0xbc, 0xba), // 6: cyan
                hex(0xe0, 0xde, 0xf4), // 7: white
                hex(0x6e, 0x6a, 0x86), // 8: bright black
                hex(0xeb, 0x6f, 0x92), // 9: bright red
                hex(0x31, 0x74, 0x8f), // 10: bright green
                hex(0xf6, 0xc1, 0x77), // 11: bright yellow
                hex(0x9c, 0xcf, 0xd8), // 12: bright blue
                hex(0xc4, 0xa7, 0xe7), // 13: bright magenta
                hex(0xeb, 0xbc, 0xba), // 14: bright cyan
                hex(0xe0, 0xde, 0xf4), // 15: bright white
            ],
        },
        ColorScheme {
            name: "rose-pine-moon".to_string(),
            foreground: hex(0xe0, 0xde, 0xf4),
            background: hex(0x23, 0x21, 0x36),
            cursor: hex(0x56, 0x52, 0x6e),
            palette: [
                hex(0x39, 0x35, 0x52), // 0: black
                hex(0xeb, 0x6f, 0x92), // 1: red
                hex(0x3e, 0x8f, 0xb0), // 2: green
                hex(0xf6, 0xc1, 0x77), // 3: yellow
                hex(0x9c, 0xcf, 0xd8), // 4: blue
                hex(0xc4, 0xa7, 0xe7), // 5: magenta
                hex(0xea, 0x9a, 0x97), // 6: cyan
                hex(0xe0, 0xde, 0xf4), // 7: white
                hex(0x6e, 0x6a, 0x86), // 8: bright black
                hex(0xeb, 0x6f, 0x92), // 9: bright red
                hex(0x3e, 0x8f, 0xb0), // 10: bright green
                hex(0xf6, 0xc1, 0x77), // 11: bright yellow
                hex(0x9c, 0xcf, 0xd8), // 12: bright blue
                hex(0xc4, 0xa7, 0xe7), // 13: bright magenta
                hex(0xea, 0x9a, 0x97), // 14: bright cyan
                hex(0xe0, 0xde, 0xf4), // 15: bright white
            ],
        },
        ColorScheme {
            name: "rose-pine-dawn".to_string(),
            foreground: hex(0x57, 0x52, 0x79),
            background: hex(0xfa, 0xf4, 0xed),
            cursor: hex(0xce, 0xca, 0xcd),
            palette: [
                hex(0xf2, 0xe9, 0xe1), // 0: black
                hex(0xb4, 0x63, 0x7a), // 1: red
                hex(0x28, 0x69, 0x83), // 2: green
                hex(0xea, 0x9d, 0x34), // 3: yellow
                hex(0x56, 0x94, 0x9f), // 4: blue
                hex(0x90, 0x7a, 0xa9), // 5: magenta
                hex(0xd7, 0x82, 0x7e), // 6: cyan
                hex(0x57, 0x52, 0x79), // 7: white
                hex(0x98, 0x93, 0xa5), // 8: bright black
                hex(0xb4, 0x63, 0x7a), // 9: bright red
                hex(0x28, 0x69, 0x83), // 10: bright green
                hex(0xea, 0x9d, 0x34), // 11: bright yellow
                hex(0x56, 0x94, 0x9f), // 12: bright blue
                hex(0x90, 0x7a, 0xa9), // 13: bright magenta
                hex(0xd7, 0x82, 0x7e), // 14: bright cyan
                hex(0x57, 0x52, 0x79), // 15: bright white
            ],
        },
        // --- Monokai Pro ---
        ColorScheme {
            name: "monokai-pro".to_string(),
            foreground: hex(0xff, 0xf1, 0xf3),
            background: hex(0x2d, 0x2a, 0x2e),
            cursor: hex(0xff, 0xf1, 0xf3),
            palette: [
                hex(0x2c, 0x25, 0x25), // 0: black
                hex(0xfd, 0x68, 0x83), // 1: red
                hex(0xad, 0xda, 0x78), // 2: green
                hex(0xf9, 0xcc, 0x6c), // 3: yellow
                hex(0xf3, 0x8d, 0x70), // 4: blue
                hex(0xa8, 0xa9, 0xeb), // 5: magenta
                hex(0x85, 0xda, 0xcc), // 6: cyan
                hex(0xff, 0xf1, 0xf3), // 7: white
                hex(0x72, 0x69, 0x6a), // 8: bright black
                hex(0xfd, 0x68, 0x83), // 9: bright red
                hex(0xad, 0xda, 0x78), // 10: bright green
                hex(0xf9, 0xcc, 0x6c), // 11: bright yellow
                hex(0xf3, 0x8d, 0x70), // 12: bright blue
                hex(0xa8, 0xa9, 0xeb), // 13: bright magenta
                hex(0x85, 0xda, 0xcc), // 14: bright cyan
                hex(0xff, 0xf1, 0xf3), // 15: bright white
            ],
        },
        // --- Ayu ---
        ColorScheme {
            name: "ayu-dark".to_string(),
            foreground: hex(0xb3, 0xb1, 0xad),
            background: hex(0x0a, 0x0e, 0x14),
            cursor: hex(0xb3, 0xb1, 0xad),
            palette: [
                hex(0x01, 0x06, 0x0e), // 0: black
                hex(0xea, 0x6c, 0x73), // 1: red
                hex(0x91, 0xb3, 0x62), // 2: green
                hex(0xf9, 0xaf, 0x4f), // 3: yellow
                hex(0x53, 0xbd, 0xfa), // 4: blue
                hex(0xfa, 0xe9, 0x94), // 5: magenta
                hex(0x90, 0xe1, 0xc6), // 6: cyan
                hex(0xc7, 0xc7, 0xc7), // 7: white
                hex(0x68, 0x68, 0x68), // 8: bright black
                hex(0xf0, 0x71, 0x78), // 9: bright red
                hex(0xc2, 0xd9, 0x4c), // 10: bright green
                hex(0xff, 0xb4, 0x54), // 11: bright yellow
                hex(0x59, 0xc2, 0xff), // 12: bright blue
                hex(0xff, 0xee, 0x99), // 13: bright magenta
                hex(0x95, 0xe6, 0xcb), // 14: bright cyan
                hex(0xff, 0xff, 0xff), // 15: bright white
            ],
        },
        ColorScheme {
            name: "ayu-light".to_string(),
            foreground: hex(0x5c, 0x61, 0x66),
            background: hex(0xfc, 0xfc, 0xfc),
            cursor: hex(0x5c, 0x61, 0x66),
            palette: [
                hex(0x01, 0x01, 0x01), // 0: black
                hex(0xe7, 0x66, 0x6a), // 1: red
                hex(0x80, 0xab, 0x24), // 2: green
                hex(0xeb, 0xa5, 0x4d), // 3: yellow
                hex(0x41, 0x96, 0xdf), // 4: blue
                hex(0x98, 0x70, 0xc3), // 5: magenta
                hex(0x51, 0xb8, 0x91), // 6: cyan
                hex(0xc1, 0xc1, 0xc1), // 7: white
                hex(0x34, 0x34, 0x34), // 8: bright black
                hex(0xee, 0x92, 0x95), // 9: bright red
                hex(0x9f, 0xd3, 0x2f), // 10: bright green
                hex(0xf0, 0xbc, 0x7b), // 11: bright yellow
                hex(0x6d, 0xae, 0xe6), // 12: bright blue
                hex(0xb2, 0x94, 0xd2), // 13: bright magenta
                hex(0x75, 0xc7, 0xa8), // 14: bright cyan
                hex(0xdb, 0xdb, 0xdb), // 15: bright white
            ],
        },
        ColorScheme {
            name: "ayu-mirage".to_string(),
            foreground: hex(0xcb, 0xcc, 0xc6),
            background: hex(0x1f, 0x24, 0x30),
            cursor: hex(0xcb, 0xcc, 0xc6),
            palette: [
                hex(0x21, 0x27, 0x33), // 0: black
                hex(0xf0, 0x87, 0x78), // 1: red
                hex(0x53, 0xbf, 0x97), // 2: green
                hex(0xfd, 0xcc, 0x60), // 3: yellow
                hex(0x60, 0xb8, 0xd6), // 4: blue
                hex(0xec, 0x71, 0x71), // 5: magenta
                hex(0x98, 0xe6, 0xca), // 6: cyan
                hex(0xfa, 0xfa, 0xfa), // 7: white
                hex(0x68, 0x68, 0x68), // 8: bright black
                hex(0xf5, 0x8c, 0x7d), // 9: bright red
                hex(0x58, 0xc4, 0x9c), // 10: bright green
                hex(0xff, 0xd1, 0x65), // 11: bright yellow
                hex(0x65, 0xbd, 0xdb), // 12: bright blue
                hex(0xf1, 0x76, 0x76), // 13: bright magenta
                hex(0x9d, 0xeb, 0xcf), // 14: bright cyan
                hex(0xff, 0xff, 0xff), // 15: bright white
            ],
        },
        // --- Palenight ---
        ColorScheme {
            name: "palenight".to_string(),
            foreground: hex(0xd0, 0xd0, 0xd0),
            background: hex(0x29, 0x2d, 0x3e),
            cursor: hex(0xd0, 0xd0, 0xd0),
            palette: [
                hex(0x29, 0x2d, 0x3e), // 0: black
                hex(0xf0, 0x71, 0x78), // 1: red
                hex(0xc3, 0xe8, 0x8d), // 2: green
                hex(0xff, 0xcb, 0x6b), // 3: yellow
                hex(0x82, 0xaa, 0xff), // 4: blue
                hex(0xc7, 0x92, 0xea), // 5: magenta
                hex(0x89, 0xdd, 0xff), // 6: cyan
                hex(0xd0, 0xd0, 0xd0), // 7: white
                hex(0x43, 0x47, 0x58), // 8: bright black
                hex(0xff, 0x8b, 0x92), // 9: bright red
                hex(0xdd, 0xff, 0xa7), // 10: bright green
                hex(0xff, 0xe5, 0x85), // 11: bright yellow
                hex(0x9c, 0xc4, 0xff), // 12: bright blue
                hex(0xe1, 0xac, 0xff), // 13: bright magenta
                hex(0xa3, 0xf7, 0xff), // 14: bright cyan
                hex(0xff, 0xff, 0xff), // 15: bright white
            ],
        },
        // --- Synthwave '84 ---
        ColorScheme {
            name: "synthwave-84".to_string(),
            foreground: hex(0xff, 0xff, 0xff),
            background: hex(0x26, 0x23, 0x35),
            cursor: hex(0xff, 0xff, 0xff),
            palette: [
                hex(0x26, 0x23, 0x35), // 0: black
                hex(0xfe, 0x44, 0x50), // 1: red
                hex(0x72, 0xf1, 0xb8), // 2: green
                hex(0xf3, 0xe7, 0x0f), // 3: yellow
                hex(0x03, 0xed, 0xf9), // 4: blue
                hex(0xff, 0x7e, 0xdb), // 5: magenta
                hex(0x03, 0xed, 0xf9), // 6: cyan
                hex(0xff, 0xff, 0xff), // 7: white
                hex(0x61, 0x4d, 0x85), // 8: bright black
                hex(0xfe, 0x44, 0x50), // 9: bright red
                hex(0x72, 0xf1, 0xb8), // 10: bright green
                hex(0xfe, 0xde, 0x5d), // 11: bright yellow
                hex(0x03, 0xed, 0xf9), // 12: bright blue
                hex(0xff, 0x7e, 0xdb), // 13: bright magenta
                hex(0x03, 0xed, 0xf9), // 14: bright cyan
                hex(0xff, 0xff, 0xff), // 15: bright white
            ],
        },
        // --- GitHub ---
        ColorScheme {
            name: "github-dark".to_string(),
            foreground: hex(0xd1, 0xd5, 0xda),
            background: hex(0x24, 0x29, 0x2e),
            cursor: hex(0xd1, 0xd5, 0xda),
            palette: [
                hex(0x58, 0x60, 0x69), // 0: black
                hex(0xea, 0x4a, 0x5a), // 1: red
                hex(0x34, 0xd0, 0x58), // 2: green
                hex(0xff, 0xea, 0x7f), // 3: yellow
                hex(0x21, 0x88, 0xff), // 4: blue
                hex(0xb3, 0x92, 0xf0), // 5: magenta
                hex(0x39, 0xc5, 0xcf), // 6: cyan
                hex(0xd1, 0xd5, 0xda), // 7: white
                hex(0x95, 0x9d, 0xa5), // 8: bright black
                hex(0xf9, 0x75, 0x83), // 9: bright red
                hex(0x85, 0xe8, 0x9d), // 10: bright green
                hex(0xff, 0xea, 0x7f), // 11: bright yellow
                hex(0x79, 0xb8, 0xff), // 12: bright blue
                hex(0xb3, 0x92, 0xf0), // 13: bright magenta
                hex(0x56, 0xd4, 0xdd), // 14: bright cyan
                hex(0xfa, 0xfb, 0xfc), // 15: bright white
            ],
        },
        ColorScheme {
            name: "github-light".to_string(),
            foreground: hex(0x24, 0x29, 0x2f),
            background: hex(0xff, 0xff, 0xff),
            cursor: hex(0x24, 0x29, 0x2f),
            palette: [
                hex(0x24, 0x29, 0x2e), // 0: black
                hex(0xd7, 0x3a, 0x49), // 1: red
                hex(0x28, 0xa7, 0x45), // 2: green
                hex(0xdb, 0xab, 0x09), // 3: yellow
                hex(0x03, 0x66, 0xd6), // 4: blue
                hex(0x5a, 0x32, 0xa3), // 5: magenta
                hex(0x05, 0x98, 0xbc), // 6: cyan
                hex(0x6a, 0x73, 0x7d), // 7: white
                hex(0x95, 0x9d, 0xa5), // 8: bright black
                hex(0xcb, 0x24, 0x31), // 9: bright red
                hex(0x22, 0x86, 0x3a), // 10: bright green
                hex(0xb0, 0x88, 0x00), // 11: bright yellow
                hex(0x00, 0x5c, 0xc5), // 12: bright blue
                hex(0x5a, 0x32, 0xa3), // 13: bright magenta
                hex(0x31, 0x92, 0xaa), // 14: bright cyan
                hex(0xd1, 0xd5, 0xda), // 15: bright white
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
    fn bundled_has_31_schemes() {
        assert_eq!(bundled_color_schemes().len(), 31);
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
