//! The font owner of one rendering thread: its own font map, the font table and the registry
//! entries with their atlases, glyph cache, shaper and feature sets. Nothing Pango-typed leaves it.

use std::collections::HashMap;
use std::marker::PhantomData;

use pango::prelude::FontExt;

use crate::font::atlas::{AtlasPair, Insert};
use crate::font::features::{self, FeatureRegistry};
use crate::font::fonts::{FaceSet, FontTable};
use crate::font::metrics::options_context;
use crate::font::registry::{GridHandle, Registry, RegistryKey};
use crate::font::shape::{self, CellInput, ShapedGlyph, Shaper};
use crate::font::{fit, raster, sprite};
use crate::types::{
    AtlasFormat, AtlasView, CellMetrics, FeatureSetId, FeatureSetting, FontError, FontId, FontSpec,
    FontStats, FontStyle, GlyphEntry, GlyphFlags, GlyphKey, GridId,
};

/// One registry entry: the faces at one size, scale and option set, their atlases and glyph
/// cache. Shaper, feature registry and the face's feature tags are created on first use.
struct GridEntry {
    ctx: pango::Context,
    faces: FaceSet,
    regular: pango::Font,
    metrics: CellMetrics,
    atlases: AtlasPair,
    glyphs: HashMap<GlyphKey, Option<GlyphEntry>>,
    shaper: Option<Shaper>,
    features: Option<FeatureRegistry>,
    feature_tags: Option<Vec<[u8; 4]>>,
    /// Ghostty's grid metrics for fitted icons, measured on the first fitted-glyph miss.
    icon: Option<fit::IconMetrics>,
}

impl GridEntry {
    /// (R8 epoch, RGBA epoch).
    fn epochs(&self) -> [u32; 2] {
        [
            self.atlases.view(AtlasFormat::R8).epoch,
            self.atlases.view(AtlasFormat::Rgba8).epoch,
        ]
    }

    /// Forgets the cached glyphs of every atlas whose epoch moved since `before`, and every
    /// cached miss, so no rect from before a reset is handed out again.
    fn forget_reset(&mut self, before: [u32; 2]) {
        let after = self.epochs();
        if after == before {
            return;
        }
        let reset = |format: AtlasFormat| match format {
            AtlasFormat::R8 => after[0] != before[0],
            AtlasFormat::Rgba8 => after[1] != before[1],
        };
        self.glyphs
            .retain(|_, cached| cached.is_some_and(|entry| !reset(entry.format)));
    }
}

/// The one font owner of a rendering thread: own PangoCairoFontMap + contexts, font table,
/// shapers, rasteriser, sprite drawer, atlases, registry. Never shared across threads (!Send).
pub struct FontSystem {
    font_map: pango::FontMap,
    /// The generation of the thread's shared private configuration `font_map` uses.
    config_generation: u64,
    fonts: FontTable,
    grids: Registry<GridEntry>,
    break_at_blanks: bool,
    glyphs_rasterized: u32,
    max_texture_size: u32,
    _owner_thread: PhantomData<*const ()>,
}

impl Default for FontSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl FontSystem {
    /// A private PangoCairo font map with the renderer's fontconfig configuration (the icon
    /// font and its rules, see `symbols`); create it on the thread that will use it. The
    /// configuration is shared by the thread's font systems: only the first one loads it
    /// (tens of ms).
    pub fn new() -> Self {
        let font_map = pangocairo::FontMap::new();
        let config_generation = crate::font::symbols::attach_private_config(&font_map, None);
        FontSystem {
            font_map,
            config_generation,
            fonts: FontTable::new(),
            grids: Registry::new(),
            break_at_blanks: shape::BREAK_AT_BLANKS,
            glyphs_rasterized: 0,
            max_texture_size: u32::MAX,
            _owner_thread: PhantomData,
        }
    }

    /// Atlas caps become min(constant, `px`), for existing entries and those created later.
    /// Call after every GL load with `GL_MAX_TEXTURE_SIZE`; an atlas already larger is emptied
    /// with a new epoch, so the next frame rebuilds every row of its panes.
    pub fn set_max_texture_size(&mut self, px: u32) {
        self.max_texture_size = px;
        for entry in self.grids.values_mut() {
            let before = entry.epochs();
            entry.atlases.limit_side(px);
            entry.forget_reset(before);
        }
    }

    /// Fontconfig changed: a fresh private font map and configuration (new system fonts, the
    /// icon font re-added); every registry entry dropped (ids reported by `take_dropped`, so
    /// their atlases go) and every handle issued before reaches no entry. Callers re-acquire
    /// their fonts. The thread's
    /// first system to report a change loads the new configuration; the others reuse it, so
    /// call this once per change on every system. The texture cap and blank-break setting
    /// carry over.
    pub fn fontconfig_changed(&mut self) {
        self.font_map = pangocairo::FontMap::new();
        self.config_generation = crate::font::symbols::attach_private_config(
            &self.font_map,
            Some(self.config_generation),
        );
        self.fonts = FontTable::new();
        self.grids.clear();
    }

    /// Drops every registry entry, live or warm, and returns the ids of every entry dropped
    /// since the last `take_dropped`: their GL atlases must go. Handles issued before reach
    /// no entry. The font map stays: this is the cheap teardown of a system about to be
    /// dropped (closing the font picker), not a reload.
    pub fn release_all(&mut self) -> Vec<GridId> {
        self.grids.clear();
        self.take_dropped()
    }

    /// Same registry key → same entry (refcount + 1). Measures metrics once per entry. Runs are
    /// shaped with `shaping_family(<family fontconfig loaded>, spec.family)`, where the loaded
    /// family is `spec.family` itself when it is one of the loaded face's fontconfig names;
    /// metrics, the regular face and features use `spec.family` alone. NoFont when only the icon font matches
    /// a request for another family.
    pub fn acquire(&mut self, spec: &FontSpec) -> Result<GridHandle, FontError> {
        if !(spec.size_px.is_finite() && spec.size_px > 0.0) {
            return Err(FontError::Size(spec.size_px));
        }
        let key = RegistryKey::new(spec);
        let handle = match self.grids.find(&key) {
            Some(handle) => handle,
            None => {
                let ctx = options_context(&self.font_map, spec.options);
                let mut faces = FaceSet::new(spec);
                let regular = ctx
                    .load_font(faces.description(FontStyle::Regular))
                    .ok_or_else(|| FontError::NoFont(spec.family.clone()))?;
                let resolved = regular.describe().family();
                let icon_font = crate::font::symbols::SYMBOLS_FAMILY;
                if resolved.as_deref() == Some(icon_font)
                    && !crate::font::symbols::same_family(&spec.family, icon_font)
                {
                    // Only the icon font matched (no text font installed): refuse, as before
                    // it was built in, rather than draw text with icon metrics. Checked before
                    // measuring, which loads the font set again.
                    return Err(FontError::NoFont(spec.family.clone()));
                }
                let metrics = CellMetrics::measure(&ctx, spec)?;
                // The user's family when it names the loaded face: a face's first name can be
                // another typeface's too (a v2 Nerd patch sharing "Iosevka"), and shaping
                // through it would reach that other file.
                let names_face = crate::ffi::font_family_names(&regular)
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&spec.family));
                let shaped_as = if names_face {
                    Some(spec.family.as_str())
                } else {
                    resolved.as_deref()
                };
                faces.set_shaping_family(&crate::font::symbols::shaping_family(
                    shaped_as.unwrap_or(&spec.family),
                    &spec.family,
                ));
                let entry = GridEntry {
                    ctx,
                    faces,
                    regular,
                    metrics,
                    atlases: limited_atlases(self.max_texture_size),
                    glyphs: HashMap::new(),
                    shaper: None,
                    features: None,
                    feature_tags: None,
                    icon: None,
                };
                self.grids.insert(key, metrics, entry)
            }
        };
        self.grids.sweep();
        Ok(handle)
    }

    /// Device px; measured when the entry was created.
    pub fn metrics(&self, grid: &GridHandle) -> CellMetrics {
        grid.metrics()
    }

    /// The family Fontconfig matched for the entry's regular face, which is a fallback when the
    /// requested family is not installed; None for a handle this system did not issue.
    pub fn family(&self, grid: &GridHandle) -> Option<String> {
        let entry = self.grids.get(grid.id())?;
        entry
            .regular
            .describe()
            .family()
            .map(|family| family.to_string())
    }

    /// Against the entry's regular-face tags: absent tags are not passed. The tag list and the
    /// feature registry are built on first call; `DEFAULT` for a foreign handle.
    pub fn intern_features(
        &mut self,
        grid: &GridHandle,
        user: &[FeatureSetting],
        ligatures: bool,
    ) -> FeatureSetId {
        let Some(entry) = self.grids.get_mut(grid.id()) else {
            return FeatureSetId::DEFAULT;
        };
        let regular = &entry.regular;
        let present = entry
            .feature_tags
            .get_or_insert_with(|| features::font_feature_tags(regular));
        entry
            .features
            .get_or_insert_with(FeatureRegistry::new)
            .intern(user, ligatures, present)
    }

    /// Arms the "one reset per frame" rule: a second overflow in the same frame draws nothing.
    /// An atlas that skipped glyphs last frame is reset here, so the frame starts empty.
    pub fn begin_frame(&mut self) {
        for entry in self.grids.values_mut() {
            let before = entry.epochs();
            entry.atlases.begin_frame();
            entry.forget_reset(before);
        }
    }

    /// Appends the row's glyphs to `out` in column order; the entry's shaper is created on first
    /// use with the current blank-break setting. Fitted icons then get their one- or two-cell
    /// box from this row's cells (`fit::assign_targets`), never from the run cache. Nothing for
    /// a foreign handle.
    pub fn shape_row(
        &mut self,
        grid: &GridHandle,
        features: FeatureSetId,
        cells: &[CellInput<'_>],
        out: &mut Vec<ShapedGlyph>,
    ) {
        let Some(entry) = self.grids.get_mut(grid.id()) else {
            return;
        };
        let break_at_blanks = self.break_at_blanks;
        let shaper = entry.shaper.get_or_insert_with(|| {
            let mut shaper = Shaper::new();
            shaper.set_break_at_blanks(break_at_blanks);
            shaper
        });
        let set = entry
            .features
            .get_or_insert_with(FeatureRegistry::new)
            .get(features);
        let start = out.len();
        shaper.shape_row(&entry.ctx, &mut self.fonts, &entry.faces, set, cells, out);
        if let Some(glyphs) = out.get_mut(start..) {
            fit::assign_targets(cells, glyphs);
        }
    }

    /// Rasterises on a miss (fonts via `raster`, fitted Nerd icons via `fit`, `FontId::SPRITE`
    /// via `sprite`). None = no ink, unknown font, foreign handle, or skipped because the atlas
    /// overflowed twice this frame; once it has, misses for that atlas are not even rasterised
    /// until the next frame.
    pub fn glyph(&mut self, grid: &GridHandle, key: GlyphKey) -> Option<GlyphEntry> {
        let entry = self.grids.get_mut(grid.id())?;
        if let Some(cached) = entry.glyphs.get(&key) {
            return *cached;
        }
        let span = if key.flags.contains(GlyphFlags::WIDE) {
            2
        } else {
            1
        };
        // Sprites and text land in R8, colour glyphs in RGBA (a gray-white one comes back as R8
        // but waits for the next frame too: the RGBA atlas resets then).
        let format = if key.font != FontId::SPRITE && key.flags.contains(GlyphFlags::COLOR) {
            AtlasFormat::Rgba8
        } else {
            AtlasFormat::R8
        };
        if entry.atlases.skipping(format) {
            return None;
        }
        let bitmap = if key.font == FontId::SPRITE {
            sprite::rasterize_glyph(key.glyph, &entry.metrics, span)
        } else {
            // The packer adds a 1 px gutter, so a bitmap must stay one below the atlas cap.
            let cap = entry.atlases.cap(format).saturating_sub(1);
            if key.flags.contains(GlyphFlags::FIT) && !key.flags.contains(GlyphFlags::COLOR) {
                let icon = *entry.icon.get_or_insert_with(|| {
                    let regular = entry.faces.description(FontStyle::Regular);
                    fit::IconMetrics::measure(&entry.ctx, regular, &entry.metrics)
                });
                let font = if fit::constraint(key.constraint).does_anything() {
                    self.fonts.unhinted(key.font)?
                } else {
                    self.fonts.font(key.font)?
                };
                fit::rasterize(font, key, &icon, entry.metrics.baseline, cap)
            } else {
                raster::rasterize(self.fonts.font(key.font)?, key, &entry.metrics, cap)
            }
        };
        let Some(bitmap) = bitmap else {
            entry.glyphs.insert(key, None);
            return None;
        };
        self.glyphs_rasterized = self.glyphs_rasterized.saturating_add(1);
        let before = entry.epochs();
        let outcome = entry.atlases.insert(&bitmap);
        entry.forget_reset(before);
        let cached = match outcome {
            Insert::Placed(placed) => Some(placed),
            Insert::Rejected => None,
            Insert::Skipped => return None,
        };
        entry.glyphs.insert(key, cached);
        cached
    }

    /// Both atlases' epochs come from one clock per entry; any reset changes this value, and a
    /// change means every glyph rect of this grid is stale. 0 for a handle this system did not issue.
    pub fn epoch(&self, grid: &GridHandle) -> u32 {
        self.grids
            .get(grid.id())
            .map_or(0, |entry| entry.atlases.epoch())
    }

    /// An atlas of this grid skipped glyphs after its one reset this frame: the next frame
    /// resets it and can draw them, so a frame drawn now is missing glyphs. False for a
    /// handle this system did not issue.
    pub fn reset_pending(&self, grid: &GridHandle) -> bool {
        self.grids.get(grid.id()).is_some_and(|entry| {
            entry.atlases.skipping(AtlasFormat::R8) || entry.atlases.skipping(AtlasFormat::Rgba8)
        })
    }

    /// The CPU atlas for upload, borrowed until the next mutation; an empty view (side 0) for a
    /// handle this system did not issue.
    pub fn atlas(&self, grid: &GridHandle, format: AtlasFormat) -> AtlasView<'_> {
        match self.grids.get(grid.id()) {
            Some(entry) => entry.atlases.view(format),
            None => AtlasView {
                format,
                side: 0,
                pixels: &[],
                dirty: &[],
                epoch: 0,
                modified: 0,
            },
        }
    }

    /// Clears the dirty list after the GL side uploaded it.
    pub fn mark_synced(&mut self, grid: &GridHandle, format: AtlasFormat) {
        if let Some(entry) = self.grids.get_mut(grid.id()) {
            entry.atlases.mark_synced(format);
        }
    }

    /// (current, peak) CPU bytes of the entry's atlases.
    pub fn atlas_memory(&self, grid: &GridHandle) -> (u64, u64) {
        self.grids
            .get(grid.id())
            .map_or((0, 0), |entry| entry.atlases.memory())
    }

    /// Test hook: applies to existing shapers and to those created later.
    pub fn set_break_at_blanks(&mut self, on: bool) {
        self.break_at_blanks = on;
        for entry in self.grids.values_mut() {
            if let Some(shaper) = entry.shaper.as_mut() {
                shaper.set_break_at_blanks(on);
            }
        }
    }

    /// Counters since the last call, summed over every entry.
    pub fn take_stats(&mut self) -> FontStats {
        let mut stats = FontStats {
            glyphs_rasterized: std::mem::take(&mut self.glyphs_rasterized),
            ..FontStats::default()
        };
        for entry in self.grids.values_mut() {
            let (growths, resets) = entry.atlases.take_counts();
            stats.atlas_growths = stats.atlas_growths.saturating_add(growths);
            stats.atlas_resets = stats.atlas_resets.saturating_add(resets);
            if let Some(shaper) = entry.shaper.as_mut() {
                let shaped = shaper.take_stats();
                stats.shape_hits = stats.shape_hits.saturating_add(shaped.hits);
                stats.shape_misses = stats.shape_misses.saturating_add(shaped.misses);
            }
        }
        stats
    }

    /// Entries dropped since the last call; their GL textures must go (`Gl::drop_atlas`).
    pub fn take_dropped(&mut self) -> Vec<GridId> {
        self.grids.sweep();
        self.grids.take_dropped()
    }

    /// The family list `grid`'s runs are shaped with; None for a dropped entry. Test hook,
    /// outside the supported API.
    #[doc(hidden)]
    pub fn shaping_family(&self, grid: &GridHandle) -> Option<String> {
        let entry = self.grids.get(grid.id())?;
        entry
            .faces
            .shaping_description(FontStyle::Regular)
            .family()
            .map(|family| family.to_string())
    }

    /// Live and warm registry entries. Test hook, outside the supported API: the font
    /// picker's preview must hold at most the family it shows and one warm one.
    #[doc(hidden)]
    pub fn entry_count(&self) -> usize {
        self.grids.len()
    }
}

/// A fresh atlas pair capped at the current GL texture limit.
fn limited_atlases(max_texture_size: u32) -> AtlasPair {
    let mut atlases = AtlasPair::new();
    atlases.limit_side(max_texture_size);
    atlases
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::atlas::{R8_CAP, RGBA_CAP};
    use crate::font::fonts::font_common;
    use crate::types::{FontId, FontRenderOptions, GlyphFlags, HintStyle};

    /// A system with one Fira Mono entry at `points` and the FontId of its regular face,
    /// interned as the shaper would (size, scale and render options of the entry's spec).
    fn setup(points: f64) -> (FontSystem, GridHandle, FontId) {
        font_common::init();
        let mut fonts = FontSystem::new();
        let spec = FontSpec::new(
            "Fira Mono",
            points,
            96.0,
            1.0,
            FontRenderOptions {
                hint_style: HintStyle::Slight,
            },
        );
        let grid = fonts.acquire(&spec).expect("bundled font");
        let entry = fonts.grids.get(grid.id()).expect("entry");
        let spec = entry.faces.spec();
        let id = fonts
            .fonts
            .intern(&entry.regular, spec.size_px, spec.scale, spec.options);
        (fonts, grid, id)
    }

    /// Glyph id of `c` in the entry's regular face.
    fn glyph_id(fonts: &FontSystem, grid: &GridHandle, c: char) -> u32 {
        let entry = fonts.grids.get(grid.id()).expect("entry");
        let text = c.to_string();
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrFontDesc::new(
            entry.faces.description(FontStyle::Regular),
        ));
        let len = i32::try_from(text.len()).expect("one char");
        let items = pango::itemize(&entry.ctx, &text, 0, len, &attrs, None);
        let item = items.first().expect("one item");
        let mut glyphs = pango::GlyphString::new();
        pango::shape(&text, item.analysis(), &mut glyphs);
        glyphs.glyph_info().first().expect("one glyph").glyph()
    }

    fn key(font: FontId, glyph: u32) -> GlyphKey {
        GlyphKey {
            font,
            glyph,
            flags: GlyphFlags::empty(),
            constraint: 0,
        }
    }

    #[test]
    fn a_glyph_is_rasterised_once() {
        let (mut fonts, grid, id) = setup(20.0);
        fonts.begin_frame();
        let m = key(id, glyph_id(&fonts, &grid, 'M'));
        let first = fonts.glyph(&grid, m).expect("M has ink");
        assert_eq!(fonts.glyph(&grid, m), Some(first));
        assert_eq!(first.format, AtlasFormat::R8);
        assert_eq!(fonts.take_stats().glyphs_rasterized, 1);
        assert_eq!(
            fonts.atlas(&grid, AtlasFormat::R8).dirty.to_vec(),
            vec![first.rect]
        );
        fonts.mark_synced(&grid, AtlasFormat::R8);
        assert!(fonts.atlas(&grid, AtlasFormat::R8).dirty.is_empty());
    }

    #[test]
    fn blanks_unknown_fonts_and_foreign_handles_give_none() {
        let (mut fonts, grid, id) = setup(20.0);
        let space = key(id, glyph_id(&fonts, &grid, ' '));
        assert_eq!(fonts.glyph(&grid, space), None);
        assert_eq!(fonts.glyph(&grid, space), None);
        assert_eq!(fonts.glyph(&grid, key(FontId(999), 1)), None);
        let (_, foreign, _) = setup(20.0);
        assert_eq!(fonts.glyph(&foreign, space), None);
        assert_eq!(fonts.take_stats().glyphs_rasterized, 0);
    }

    #[test]
    fn a_reset_forgets_the_rects_of_that_atlas() {
        let (mut fonts, grid, id) = setup(40.0);
        fonts.grids.get_mut(grid.id()).expect("entry").atlases = AtlasPair::with_sides(48, 48, 48);
        let keys: Vec<GlyphKey> = "MNHEF"
            .chars()
            .map(|c| key(id, glyph_id(&fonts, &grid, c)))
            .collect();
        fonts.begin_frame();
        for k in &keys {
            fonts.glyph(&grid, *k);
        }
        assert_eq!(
            fonts.epoch(&grid),
            1,
            "one 40 pt capital fills a 48 px atlas: one reset"
        );
        assert_eq!(
            fonts.take_stats().glyphs_rasterized,
            3,
            "M placed, N placed after the reset, H skipped; E and F are not rasterised"
        );
        assert!(
            fonts.reset_pending(&grid),
            "H was skipped: a reset is pending"
        );
        fonts.begin_frame();
        assert_eq!(
            fonts.epoch(&grid),
            2,
            "glyphs were skipped: this frame starts empty"
        );
        assert!(
            !fonts.reset_pending(&grid),
            "the frame spent the pending reset"
        );
        assert!(fonts.glyph(&grid, keys[0]).is_some());
        assert_eq!(
            fonts.take_stats().glyphs_rasterized,
            1,
            "M's old rect was forgotten"
        );
    }

    #[test]
    fn take_stats_drains_atlas_counters() {
        let (mut fonts, grid, id) = setup(20.0);
        fonts.grids.get_mut(grid.id()).expect("entry").atlases = AtlasPair::with_sides(16, 64, 64);
        fonts.begin_frame();
        fonts
            .glyph(&grid, key(id, glyph_id(&fonts, &grid, 'M')))
            .expect("M fits a 64 px atlas");
        let stats = fonts.take_stats();
        assert_eq!((stats.glyphs_rasterized, stats.atlas_resets), (1, 0));
        assert!(stats.atlas_growths >= 1, "{stats:?}");
        assert_eq!(fonts.take_stats(), FontStats::default());
    }

    #[test]
    fn shaping_state_is_built_on_first_use() {
        let (mut fonts, grid, _) = setup(20.0);
        assert_eq!(fonts.break_at_blanks, shape::BREAK_AT_BLANKS);
        fonts.set_break_at_blanks(!shape::BREAK_AT_BLANKS);
        assert_eq!(fonts.break_at_blanks, !shape::BREAK_AT_BLANKS);
        {
            let entry = fonts.grids.get(grid.id()).expect("entry");
            assert!(
                entry.shaper.is_none() && entry.features.is_none() && entry.feature_tags.is_none()
            );
        }
        assert_eq!(
            fonts.intern_features(&grid, &[], true),
            FeatureSetId::DEFAULT
        );
        let mut out = Vec::new();
        fonts.shape_row(&grid, FeatureSetId::DEFAULT, &[], &mut out);
        assert!(out.is_empty(), "an empty row shapes to nothing");
        let entry = fonts.grids.get(grid.id()).expect("entry");
        assert!(entry.shaper.is_some() && entry.features.is_some() && entry.feature_tags.is_some());
    }

    #[test]
    fn family_names_the_match_not_the_request() {
        let (mut fonts, grid, _) = setup(20.0);
        assert_eq!(fonts.family(&grid).as_deref(), Some("Fira Mono"));
        let unknown = FontSpec::new(
            "Tililix No Such Family",
            20.0,
            96.0,
            1.0,
            FontRenderOptions::default(),
        );
        let fallback = fonts
            .acquire(&unknown)
            .expect("Fontconfig always matches a font");
        let family = fonts.family(&fallback).expect("an entry of this system");
        assert_ne!(
            family, "Tililix No Such Family",
            "the match, not the request"
        );
        let (_, foreign, _) = setup(20.0);
        assert_eq!(fonts.family(&foreign), None);
    }

    #[test]
    fn fontconfig_changed_drops_every_entry_and_moves_epochs() {
        let spec = |points: f64| {
            FontSpec::new(
                "Fira Mono",
                points,
                96.0,
                1.0,
                FontRenderOptions {
                    hint_style: HintStyle::Slight,
                },
            )
        };
        let (mut fonts, grid, id) = setup(20.0);
        fonts.begin_frame();
        let m = key(id, glyph_id(&fonts, &grid, 'M'));
        assert!(fonts.glyph(&grid, m).is_some(), "M has ink");
        // Released at once: the warm entry.
        let warm = fonts.acquire(&spec(30.0)).expect("bundled font").id();
        assert!(
            fonts.take_dropped().is_empty(),
            "precondition: one live, one warm"
        );
        let old_map = fonts.font_map.clone();

        fonts.fontconfig_changed();

        let mut dropped = fonts.take_dropped();
        dropped.sort_unstable_by_key(|id| id.0);
        let mut expected = vec![grid.id(), warm];
        expected.sort_unstable_by_key(|id| id.0);
        assert_eq!(
            dropped, expected,
            "live and warm entries go, and their atlases with them"
        );
        assert_ne!(fonts.font_map, old_map, "a fresh font map");
        assert!(fonts.fonts.is_empty(), "no font of the old map is kept");
        assert_eq!(
            fonts.glyph(&grid, m),
            None,
            "the old handle reaches no entry"
        );
        assert_eq!(fonts.epoch(&grid), 0);
        assert_eq!(fonts.atlas(&grid, AtlasFormat::R8).side, 0);
        let again = fonts.acquire(&spec(20.0)).expect("bundled font");
        assert_ne!(
            again.id(),
            grid.id(),
            "a new grid id: every frame keyed by (grid, epoch) rebuilds"
        );
        assert_eq!(fonts.family(&again).as_deref(), Some("Fira Mono"));
    }

    #[test]
    fn the_texture_limit_reaches_every_entry() {
        let (mut fonts, grid, _) = setup(20.0);
        fonts.set_max_texture_size(1024);
        let caps = |fonts: &FontSystem, grid: &GridHandle| {
            let atlases = &fonts.grids.get(grid.id()).expect("entry").atlases;
            (
                atlases.cap(AtlasFormat::R8),
                atlases.cap(AtlasFormat::Rgba8),
            )
        };
        assert_eq!(caps(&fonts, &grid), (1024, 1024));
        let spec = FontSpec::new(
            "Fira Mono",
            30.0,
            96.0,
            1.0,
            FontRenderOptions {
                hint_style: HintStyle::Slight,
            },
        );
        let later = fonts.acquire(&spec).expect("bundled font");
        assert_eq!(
            caps(&fonts, &later),
            (1024, 1024),
            "entries created later get the limit too"
        );
        fonts.set_max_texture_size(16_384);
        assert_eq!(caps(&fonts, &grid), (R8_CAP, RGBA_CAP));
    }

    #[test]
    fn entry_count_counts_live_and_warm_entries() {
        let (mut fonts, small, _) = setup(12.0);
        assert_eq!(fonts.entry_count(), 1);
        let spec = FontSpec::new(
            "Fira Mono",
            14.0,
            96.0,
            1.0,
            FontRenderOptions {
                hint_style: HintStyle::Slight,
            },
        );
        let large = fonts.acquire(&spec).expect("bundled font");
        assert_eq!(fonts.entry_count(), 2, "both live");
        drop(small);
        drop(large);
        assert_eq!(fonts.take_dropped().len(), 1, "one idle entry stays warm");
        assert_eq!(fonts.entry_count(), 1);
    }
}
