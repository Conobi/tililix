//! TOML configuration model for Tililix.
//!
//! Pure parsing, validation, and diffing — no I/O, no GTK.

use std::fmt;

/// Parsed RGB color from a hex string like `"#cdd6f4"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HexColor {
    /// Red channel (0-255).
    pub r: u8,
    /// Green channel (0-255).
    pub g: u8,
    /// Blue channel (0-255).
    pub b: u8,
}

impl HexColor {
    /// Parse a hex color string like `"#cdd6f4"`.
    ///
    /// Accepts `#rrggbb` (case-insensitive hex digits). Returns `None` on
    /// any other format.
    pub fn from_hex(s: &str) -> Option<Self> {
        let s = s.strip_prefix('#')?;
        if s.len() != 6 || !s.is_ascii() {
            return None;
        }
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        Some(Self { r, g, b })
    }

    /// Format as `"#rrggbb"` (lowercase).
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Convert to `(f64, f64, f64)` in `[0.0, 1.0]` range for Cairo/Pango.
    pub fn to_f64(self) -> (f64, f64, f64) {
        (
            self.r as f64 / 255.0,
            self.g as f64 / 255.0,
            self.b as f64 / 255.0,
        )
    }
}

impl fmt::Display for HexColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_color_valid_lowercase() {
        let c = HexColor::from_hex("#cdd6f4").unwrap();
        assert_eq!(
            c,
            HexColor {
                r: 0xcd,
                g: 0xd6,
                b: 0xf4
            }
        );
    }

    #[test]
    fn hex_color_valid_uppercase() {
        let c = HexColor::from_hex("#CDD6F4").unwrap();
        assert_eq!(
            c,
            HexColor {
                r: 0xcd,
                g: 0xd6,
                b: 0xf4
            }
        );
    }

    #[test]
    fn hex_color_round_trip() {
        let original = HexColor {
            r: 0xab,
            g: 0xcd,
            b: 0xef,
        };
        assert_eq!(HexColor::from_hex(&original.to_hex()), Some(original));
    }

    #[test]
    fn hex_color_no_hash() {
        assert_eq!(HexColor::from_hex("cdd6f4"), None);
    }

    #[test]
    fn hex_color_too_short() {
        assert_eq!(HexColor::from_hex("#cdd"), None);
    }

    #[test]
    fn hex_color_too_long() {
        assert_eq!(HexColor::from_hex("#cdd6f4ff"), None);
    }

    #[test]
    fn hex_color_invalid_chars() {
        assert_eq!(HexColor::from_hex("#xyzxyz"), None);
    }

    #[test]
    fn hex_color_empty() {
        assert_eq!(HexColor::from_hex(""), None);
    }

    #[test]
    fn hex_color_just_hash() {
        assert_eq!(HexColor::from_hex("#"), None);
    }

    #[test]
    fn hex_color_to_f64_black() {
        let c = HexColor { r: 0, g: 0, b: 0 };
        assert_eq!(c.to_f64(), (0.0, 0.0, 0.0));
    }

    #[test]
    fn hex_color_to_f64_white() {
        let c = HexColor {
            r: 255,
            g: 255,
            b: 255,
        };
        assert_eq!(c.to_f64(), (1.0, 1.0, 1.0));
    }

    #[test]
    fn hex_color_multibyte_utf8_returns_none() {
        assert_eq!(HexColor::from_hex("#aébcd"), None);
        assert_eq!(HexColor::from_hex("#café!"), None);
    }
}
