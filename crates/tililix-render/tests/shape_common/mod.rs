//! Shared shaping rig: one bundled family, its feature tags, a shaper. Including tests
//! declare `mod font_common;` and `mod shape_common;` at their root.
#![allow(dead_code)]

use tililix_render::font::features::{font_feature_tags, FeatureRegistry};
use tililix_render::font::fonts::{FaceSet, FontTable};
use tililix_render::font::shape::{CellInput, CellKind, ShapedGlyph, Shaper};
use tililix_render::types::{FontRenderOptions, FontSpec, FontStyle};

pub const FG: [u8; 4] = [220, 220, 220, 255];

/// A shaper on one bundled family at 12 pt and 96 dpi, with that family's feature tags.
pub struct Rig {
    pub ctx: pango::Context,
    pub fonts: FontTable,
    pub faces: FaceSet,
    pub features: FeatureRegistry,
    pub present: Vec<[u8; 4]>,
    pub shaper: Shaper,
}

impl Rig {
    pub fn new(family: &str, scale: f64) -> Self {
        crate::font_common::init();
        let ctx = crate::font_common::context(scale);
        let faces = FaceSet::new(&FontSpec::new(
            family,
            12.0,
            96.0,
            scale,
            FontRenderOptions::default(),
        ));
        let regular = ctx
            .load_font(faces.description(FontStyle::Regular))
            .expect("bundled regular face");
        let present = font_feature_tags(&regular);
        Self {
            ctx,
            fonts: FontTable::new(),
            faces,
            features: FeatureRegistry::new(),
            present,
            shaper: Shaper::new(),
        }
    }

    /// Shapes one row with no user switch.
    pub fn shape(&mut self, cells: &[CellInput<'_>], ligatures: bool) -> Vec<ShapedGlyph> {
        let id = self.features.intern(&[], ligatures, &self.present);
        let mut out = Vec::new();
        self.shaper.shape_row(
            &self.ctx,
            &mut self.fonts,
            &self.faces,
            self.features.get(id),
            cells,
            &mut out,
        );
        out
    }

    /// The cmap glyph of `c` in `style`: a one-cell row cannot ligate.
    pub fn alone(&mut self, c: char, style: FontStyle) -> ShapedGlyph {
        *self
            .shape(&[CellInput { style, ..cell(c) }], true)
            .first()
            .expect("an inked glyph")
    }
}

/// A narrow regular cell in the default colour.
pub fn cell(c: char) -> CellInput<'static> {
    CellInput {
        c,
        extra: None,
        kind: CellKind::Narrow,
        style: FontStyle::Regular,
        fg: FG,
        is_cursor: false,
    }
}

/// One narrow cell per scalar of `s`.
pub fn row(s: &str) -> Vec<CellInput<'static>> {
    s.chars().map(cell).collect()
}

/// (cell, glyph id) of each shaped glyph.
pub fn pairs(out: &[ShapedGlyph]) -> Vec<(u16, u32)> {
    out.iter().map(|g| (g.cell, g.key.glyph)).collect()
}
