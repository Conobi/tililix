//! Procedural sprites (box drawing, block elements, braille, powerline) rasterised into the
//! R8 atlas at the current cell size instead of coming from a font.

use crate::types::{CellMetrics, GlyphBitmap};

/// Box drawing U+2500–257F, blocks U+2580–259F, braille U+2800–28FF, powerline U+E0B0–E0B3.
pub fn is_sprite(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259F}' | '\u{2800}'..='\u{28FF}' | '\u{E0B0}'..='\u{E0B3}')
}

/// R8 bitmap of `span` cells, line thickness from the underline thickness (whole device px),
/// overdrawn so lines join across cells. None: not a sprite, no ink, span ∉ {1, 2},
/// zero-area cell, side over 4096 px, or a Cairo failure (logged).
/// Not implemented yet: returns `None`.
pub fn rasterize_sprite(_c: char, _metrics: &CellMetrics, _span: u8) -> Option<GlyphBitmap> {
    None
}

/// Rectangle (x, y, w, h) of a block element within a `cw × ch` cell, device px.
/// Not implemented yet: returns `None`.
pub fn block_element_rect(_c: char, _cw: f64, _ch: f64) -> Option<(f64, f64, f64, f64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::is_sprite;

    #[test]
    fn sprite_ranges_and_their_edges() {
        for c in [
            '\u{2500}', '\u{257F}', '\u{2580}', '\u{259F}', '\u{2800}', '\u{28FF}', '\u{E0B0}',
            '\u{E0B3}',
        ] {
            assert!(is_sprite(c), "U+{:04X}", u32::from(c));
        }
        for c in [
            '\u{24FF}', '\u{25A0}', '\u{27FF}', '\u{2900}', '\u{E0AF}', '\u{E0B4}', 'a', ' ', '中',
        ] {
            assert!(!is_sprite(c), "U+{:04X}", u32::from(c));
        }
    }
}
