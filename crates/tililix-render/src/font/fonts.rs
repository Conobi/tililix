//! Font interning for one fontmap and the four face descriptions of a `FontSpec`.

use std::collections::HashMap;

use pango::prelude::*;

use crate::types::{FontId, FontRenderOptions, FontSpec, FontStyle, HintStyle};

/// Ids `0..LIMIT` are handed out; `FontId::SPRITE` (`u16::MAX`) stays reserved.
const LIMIT: usize = u16::MAX as usize;

/// What makes two `pango::Font`s one atlas font: the resolved description (family, style,
/// weight, synthetic slant or weight, variations, size), the face, the device size and scale,
/// and the hint style (one face under two hint styles rasterises differently).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FontKey {
    description: String,
    face: String,
    size_bits: u64,
    scale_bits: u64,
    hint_style: HintStyle,
}

impl FontKey {
    /// Built from what the font resolved to, never from its pointer, so equal fonts of two
    /// fontmaps give equal keys.
    fn of(font: &pango::Font, size_px: f64, scale: f64, options: FontRenderOptions) -> Self {
        Self {
            description: font.describe_with_absolute_size().to_string(),
            face: crate::ffi::font_face_name(font),
            size_bits: size_px.to_bits(),
            scale_bits: scale.to_bits(),
            hint_style: options.hint_style,
        }
    }
}

/// The id of the `index`-th interned font; `index < LIMIT`, so never `FontId::SPRITE`.
fn id_at(index: usize) -> FontId {
    FontId(u16::try_from(index).expect("a font index below LIMIT fits in u16"))
}

/// Font interning for one fontmap. Owner thread only.
pub struct FontTable {
    ids: HashMap<FontKey, FontId>,
    fonts: Vec<pango::Font>,
    /// `raster::unhinted` of a font, loaded on first use; None when it could not be loaded.
    unhinted: HashMap<FontId, Option<pango::Font>>,
    /// Unhinted loads so far.
    unhinted_loads: u32,
    limit: usize,
    full_logged: bool,
}

impl FontTable {
    /// An empty table.
    pub fn new() -> Self {
        Self::with_limit(LIMIT)
    }

    /// A table handing out at most `limit` ids, clamped to `1..=LIMIT`.
    fn with_limit(limit: usize) -> Self {
        Self {
            ids: HashMap::new(),
            fonts: Vec::new(),
            unhinted: HashMap::new(),
            unhinted_loads: 0,
            limit: limit.clamp(1, LIMIT),
            full_logged: false,
        }
    }

    /// Same (description at absolute size, face, size, scale, hint style) → same id; one face
    /// under two hint styles is two fonts. `FontId::SPRITE` is never returned. Once the table
    /// is full (65 535 fonts) a new font gets the last id, logged once: wrong glyphs for that
    /// font, never a panic.
    pub fn intern(
        &mut self,
        font: &pango::Font,
        size_px: f64,
        scale: f64,
        options: FontRenderOptions,
    ) -> FontId {
        let key = FontKey::of(font, size_px, scale, options);
        if let Some(&id) = self.ids.get(&key) {
            return id;
        }
        if self.fonts.len() >= self.limit {
            if !self.full_logged {
                log::error!(
                    "font table full ({} fonts); reusing the last font id",
                    self.limit
                );
                self.full_logged = true;
            }
            return id_at(self.limit - 1);
        }
        let id = id_at(self.fonts.len());
        self.fonts.push(font.clone());
        self.ids.insert(key, id);
        id
    }

    /// The font behind `id`; `None` for `FontId::SPRITE` and ids this table never handed out.
    pub fn font(&self, id: FontId) -> Option<&pango::Font> {
        self.fonts.get(usize::from(id.0))
    }

    /// The font behind `id` loaded without hinting (`raster::unhinted`), as fitted glyphs whose
    /// constraint moves or resizes them are drawn; `font(id)` itself when that load fails.
    /// Loaded once per font: a load builds a Pango context and a fontset. None as `font`.
    pub(crate) fn unhinted(&mut self, id: FontId) -> Option<&pango::Font> {
        let font = self.fonts.get(usize::from(id.0))?;
        let unhinted = self.unhinted.entry(id).or_insert_with(|| {
            self.unhinted_loads = self.unhinted_loads.saturating_add(1);
            crate::font::raster::unhinted(font)
        });
        Some(unhinted.as_ref().unwrap_or(font))
    }

    /// Unhinted loads since the table was made.
    #[cfg(test)]
    pub(crate) fn unhinted_loads(&self) -> u32 {
        self.unhinted_loads
    }

    /// Fonts interned so far.
    pub fn len(&self) -> usize {
        self.fonts.len()
    }

    /// No font interned yet.
    pub fn is_empty(&self) -> bool {
        self.fonts.is_empty()
    }
}

impl Default for FontTable {
    fn default() -> Self {
        Self::new()
    }
}

/// The four variant descriptions of a `FontSpec`, absolute size in device px
/// (`set_absolute_size`; the context resolution is not used).
pub struct FaceSet {
    spec: FontSpec,
    descriptions: [pango::FontDescription; 4],
    /// `descriptions` with the family list runs are shaped with: `pango_run` shapes with them,
    /// `FontSystem::shaping_family` reports their family.
    shaping: [pango::FontDescription; 4],
}

impl FaceSet {
    /// Builds the four descriptions once; each weight reaches Pango unrounded.
    pub fn new(spec: &FontSpec) -> Self {
        let descriptions = spec.styles.map(|style| {
            let mut desc = pango::FontDescription::new();
            desc.set_family(&spec.family);
            desc.set_weight(pango_weight(style.weight));
            desc.set_style(if style.italic {
                pango::Style::Italic
            } else {
                pango::Style::Normal
            });
            desc.set_absolute_size(spec.size_px * f64::from(pango::SCALE));
            desc
        });
        Self {
            spec: spec.clone(),
            shaping: descriptions.clone(),
            descriptions,
        }
    }

    /// The description of `style`, sized `spec().size_px` device px.
    pub fn description(&self, style: FontStyle) -> &pango::FontDescription {
        &self.descriptions[style as usize]
    }

    /// The spec these descriptions were built from.
    pub fn spec(&self) -> &FontSpec {
        &self.spec
    }

    /// Sets the family of the four shaping descriptions to `family_list` (comma-separated, in
    /// fallback order); their weight, style and size stay those of `description`.
    pub fn set_shaping_family(&mut self, family_list: &str) {
        for desc in &mut self.shaping {
            desc.set_family(family_list);
        }
    }

    /// The description runs of `style` are shaped with: `description(style)` until
    /// `set_shaping_family`. Metrics, the regular face and font features never read it.
    pub fn shaping_description(&self, style: FontStyle) -> &pango::FontDescription {
        &self.shaping[style as usize]
    }
}

/// The exact Pango weight for `css`, clamped to 100–1000, so SemiLight (350), Book (380) and a
/// variable font's in-between values reach fontconfig unrounded.
fn pango_weight(css: u16) -> pango::Weight {
    let css = css.clamp(crate::types::MIN_WEIGHT, crate::types::MAX_WEIGHT);
    crate::ffi::pango_weight_from_raw(i32::from(css))
}

/// The lib test binary's only copy of the test-font helper (one `OnceLock`, one `set_var`);
/// other unit tests use `crate::font::fonts::font_common`.
#[cfg(test)]
#[path = "../../tests/font_common/mod.rs"]
pub(crate) mod font_common;

#[cfg(test)]
mod tests {
    use super::*;

    /// A full table hands out its last id again, never a fresh one or the sprite id.
    #[test]
    fn a_full_table_reuses_its_last_id() {
        font_common::init();
        let ctx = font_common::context(1.0);
        let spec = FontSpec::new("Fira Code", 12.0, 96.0, 1.0, Default::default());
        let faces = FaceSet::new(&spec);
        let load = |style| {
            ctx.load_font(faces.description(style))
                .expect("bundled face")
        };
        let mut table = FontTable::with_limit(2);
        let ids = [
            table.intern(&load(FontStyle::Regular), spec.size_px, 1.0, spec.options),
            table.intern(&load(FontStyle::Bold), spec.size_px, 1.0, spec.options),
            table.intern(&load(FontStyle::Italic), spec.size_px, 1.0, spec.options),
        ];
        assert_eq!(ids, [FontId(0), FontId(1), FontId(1)]);
        assert_eq!(table.len(), 2);
    }

    #[test]
    fn a_font_is_loaded_unhinted_once() {
        font_common::init();
        let ctx = font_common::context(1.0);
        let spec = FontSpec::new("Fira Mono", 12.0, 96.0, 1.0, Default::default());
        let faces = FaceSet::new(&spec);
        let font = ctx
            .load_font(faces.description(FontStyle::Regular))
            .expect("bundled face");
        let mut table = FontTable::new();
        let id = table.intern(&font, spec.size_px, 1.0, spec.options);
        let first = table.unhinted(id).expect("an interned id").clone();
        assert_eq!(table.unhinted(id), Some(&first), "the same font again");
        assert_eq!(table.unhinted_loads(), 1);
        assert_eq!(table.unhinted(FontId(7)), None, "an id never handed out");
        assert_eq!(table.unhinted_loads(), 1);
    }

    #[test]
    fn weights_reach_pango_unrounded_within_100_to_1000() {
        use glib::translate::IntoGlib;
        for (css, want) in [
            (0, 100),
            (100, 100),
            (350, 350),
            (380, 380),
            (449, 449),
            (450, 450),
            (700, 700),
            (1000, 1000),
            (u16::MAX, 1000),
        ] {
            assert_eq!(pango_weight(css).into_glib(), want, "{css}");
        }
        assert_eq!(
            pango_weight(350),
            pango::Weight::Semilight,
            "named weights keep their variant"
        );
        assert_eq!(pango_weight(400), pango::Weight::Normal);
    }

    #[test]
    fn each_face_description_carries_its_exact_weight_and_slant() {
        use glib::translate::IntoGlib;
        let spec =
            FontSpec::new("Fira Code", 12.0, 96.0, 1.0, Default::default()).with_weights(350, 650);
        let faces = FaceSet::new(&spec);
        for (style, weight, italic) in [
            (FontStyle::Regular, 350, false),
            (FontStyle::Bold, 650, false),
            (FontStyle::Italic, 350, true),
            (FontStyle::BoldItalic, 650, true),
        ] {
            let desc = faces.description(style);
            assert_eq!(desc.weight().into_glib(), weight, "{style:?}");
            assert_eq!(desc.style() == pango::Style::Italic, italic, "{style:?}");
        }
    }
}
