//! Glyph rasterisation through Cairo; the key's COLOR flag selects ARGB32, else A8. No FFI.

use crate::types::{CellMetrics, GlyphBitmap, GlyphKey};

/// Ink extents + 1 px pad; emoji fitted to cover 1 or 2 cells (WIDE) with a 2.5 % side pad;
/// an all-gray-white colour raster comes back as R8. None: no ink, or larger than `cap`.
/// Not implemented yet: returns `None`.
pub fn rasterize(
    _font: &pango::Font,
    _key: GlyphKey,
    _metrics: &CellMetrics,
    _cap: u32,
) -> Option<GlyphBitmap> {
    None
}
