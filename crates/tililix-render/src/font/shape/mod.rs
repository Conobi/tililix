//! Run segmentation, Pango itemize + shape, anchoring of glyphs to cells, and the run cache.

use crate::font::features::FeatureSet;
use crate::font::fonts::{FaceSet, FontTable};
use crate::types::{FontStyle, GlyphKey};

/// Runs also break at blank cells. Off unless measurement shows a hit-rate gain.
pub const BREAK_AT_BLANKS: bool = false;
/// Bound on run-cache entries per registry entry.
pub const RUN_CACHE_CAPACITY: usize = 2048;

/// How a cell takes part in shaping: one column, the first of two, or the second column of
/// a wide cell (skipped, keeps its column).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    Narrow,
    Wide,
    Spacer,
}

/// One viewport cell after colour resolution.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellInput<'a> {
    /// Primary scalar; '\0' or ' ' shapes as a space. Ignored for spacers.
    pub c: char,
    /// Full grapheme when present, `c` first.
    pub extra: Option<&'a [char]>,
    pub kind: CellKind,
    pub style: FontStyle,
    /// Final straight-sRGB fg after inverse, dim, unfocused effects and reverse screen;
    /// any change breaks the run.
    pub fg: [u8; 4],
    /// The cursor's cell, whatever the blink phase or visibility: its own run.
    pub is_cursor: bool,
}

/// A positioned glyph of a row. `cell` = column it is anchored to; `dx` = device px from
/// that cell's left edge (the advance accumulator resets at every cell); `dy` = device px
/// from the baseline. A ligature is one inked glyph on the cell its font puts it on (first
/// cell for Cascadia Code, last for Fira Code); its ink may extend left or right. Glyphs
/// without ink are not emitted. Sprites: `key.font == FontId::SPRITE`, `key.glyph` =
/// codepoint, dx = dy = 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapedGlyph {
    pub cell: u16,
    pub key: GlyphKey,
    pub dx: i16,
    pub dy: i16,
}

/// Run-cache lookups since the last `take_stats`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShapeStats {
    pub hits: u32,
    pub misses: u32,
}

/// Run segmentation, itemize + shape, anchoring and the run cache (keyed by feature-set id;
/// values relative to the run start, flags included). One per registry entry.
pub struct Shaper {
    _private: (),
}

impl Shaper {
    /// An empty run cache. Not implemented yet: returns an empty shaper.
    pub fn new() -> Self {
        Self { _private: () }
    }

    /// Test hook for the blank-cell run break. Not implemented yet: does nothing.
    pub fn set_break_at_blanks(&mut self, _on: bool) {}

    /// Appends the row's glyphs to `out` in column order; work bounded by `cells.len()`.
    /// Not implemented yet: appends nothing.
    pub fn shape_row(
        &mut self,
        _ctx: &pango::Context,
        _fonts: &mut FontTable,
        _faces: &FaceSet,
        _features: &FeatureSet,
        _cells: &[CellInput<'_>],
        _out: &mut Vec<ShapedGlyph>,
    ) {
    }

    /// Hits and misses since the last call, which resets them.
    /// Not implemented yet: returns zero counts.
    pub fn take_stats(&mut self) -> ShapeStats {
        ShapeStats::default()
    }
}

impl Default for Shaper {
    fn default() -> Self {
        Self::new()
    }
}
