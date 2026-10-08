//! The one font owner of a rendering thread.

use std::marker::PhantomData;

use crate::font::registry::GridHandle;
use crate::font::shape::{CellInput, ShapedGlyph};
use crate::types::{
    AtlasFormat, AtlasView, CellMetrics, FeatureSetId, FeatureSetting, FontError, FontSpec,
    FontStats, GlyphEntry, GlyphKey, GridId,
};

/// The one font owner of a rendering thread: own PangoCairoFontMap + context, font table,
/// shapers, rasteriser, sprites, atlases, registry. Never shared across threads.
pub struct FontSystem {
    _not_send: PhantomData<*const ()>,
}

impl FontSystem {
    /// Own fontmap and context, no registry entry. Not implemented yet: returns an empty system.
    pub fn new() -> Self {
        Self {
            _not_send: PhantomData,
        }
    }

    /// Atlas caps become min(constant, `px`); called after every GL load.
    /// Not implemented yet: does nothing.
    pub fn set_max_texture_size(&mut self, _px: u32) {}

    /// Same registry key → same entry (refcount + 1); metrics measured once per entry.
    /// Not implemented yet: returns `FontError::Unavailable`.
    pub fn acquire(&mut self, _spec: &FontSpec) -> Result<GridHandle, FontError> {
        Err(FontError::Unavailable("font registry"))
    }

    /// Metrics measured when the entry was created. Not implemented yet: returns zero metrics.
    pub fn metrics(&self, _grid: &GridHandle) -> CellMetrics {
        CellMetrics::default()
    }

    /// Against the entry's regular-face tags: absent tags are not passed.
    /// Not implemented yet: returns `FeatureSetId::DEFAULT`.
    pub fn intern_features(
        &mut self,
        _grid: &GridHandle,
        _user: &[FeatureSetting],
        _ligatures: bool,
    ) -> FeatureSetId {
        FeatureSetId::DEFAULT
    }

    /// Arms "one reset per frame": a second overflow in the same frame draws nothing.
    /// Not implemented yet: does nothing.
    pub fn begin_frame(&mut self) {}

    /// Shapes one row with the entry's shaper and feature set. Not implemented yet: appends nothing.
    pub fn shape_row(
        &mut self,
        _grid: &GridHandle,
        _features: FeatureSetId,
        _cells: &[CellInput<'_>],
        _out: &mut Vec<ShapedGlyph>,
    ) {
    }

    /// Rasterises on a miss (fonts via `raster`, `FontId::SPRITE` via `sprite`); None = no ink
    /// or skipped. Not implemented yet: returns `None`.
    pub fn glyph(&mut self, _grid: &GridHandle, _key: GlyphKey) -> Option<GlyphEntry> {
        None
    }

    /// Both atlases' epochs come from one clock per entry; any reset changes this value.
    /// Not implemented yet: returns 0.
    pub fn epoch(&self, _grid: &GridHandle) -> u32 {
        0
    }

    /// The CPU atlas of `format`, borrowed until the next mutation.
    /// Not implemented yet: returns an empty view (side 0).
    pub fn atlas(&self, _grid: &GridHandle, format: AtlasFormat) -> AtlasView<'_> {
        AtlasView {
            format,
            side: 0,
            pixels: &[],
            dirty: &[],
            epoch: 0,
            modified: 0,
        }
    }

    /// Clears the dirty list after the GL side uploaded it. Not implemented yet: does nothing.
    pub fn mark_synced(&mut self, _grid: &GridHandle, _format: AtlasFormat) {}

    /// (current, peak) CPU bytes of the entry's atlases. Not implemented yet: returns (0, 0).
    pub fn atlas_memory(&self, _grid: &GridHandle) -> (u64, u64) {
        (0, 0)
    }

    /// Test hook applied to every entry's shaper. Not implemented yet: does nothing.
    pub fn set_break_at_blanks(&mut self, _on: bool) {}

    /// Counters since the last call, which resets them. Not implemented yet: returns zeros.
    pub fn take_stats(&mut self) -> FontStats {
        FontStats::default()
    }

    /// Entries dropped since the last call; their GL textures must go (`Gl::drop_atlas`).
    /// Not implemented yet: returns an empty list.
    pub fn take_dropped(&mut self) -> Vec<GridId> {
        Vec::new()
    }
}

impl Default for FontSystem {
    fn default() -> Self {
        Self::new()
    }
}
