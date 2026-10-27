//! One text run through Pango: run text with a byte → cell table, font description and
//! feature attributes, itemize (fallback, script), shape each item, then anchor.

use pango::prelude::*;

use super::anchor::{anchor, RawGlyph};
use super::{shaped_char, CellInput, CellKind, ShapedGlyph};
use crate::font::features::FeatureSet;
use crate::font::fit::fit_flags;
use crate::font::fonts::{FaceSet, FontTable};

/// Glyph Pango emits for default-ignorable characters (ZWJ, VS16 …); never inked.
const GLYPH_EMPTY: u32 = pango_sys::PANGO_GLYPH_EMPTY;

/// Buffers reused across runs, so a miss allocates only what Pango allocates.
#[derive(Debug, Default)]
pub(super) struct RunScratch {
    text: String,
    byte_cell: Vec<u16>,
    wide: Vec<bool>,
    raw: Vec<RawGlyph>,
}

/// Shapes `cells` (one run: one style and colour, no break inside) and appends its inked glyphs
/// to `out` with run-relative cells, in column order. Fonts it meets are interned in `fonts`.
pub(super) fn shape_run(
    ctx: &pango::Context,
    fonts: &mut FontTable,
    faces: &FaceSet,
    features: &FeatureSet,
    cells: &[CellInput<'_>],
    scratch: &mut RunScratch,
    out: &mut Vec<ShapedGlyph>,
) {
    let Some(style) = cells
        .iter()
        .find(|c| c.kind != CellKind::Spacer)
        .map(|c| c.style)
    else {
        return;
    };
    scratch.text.clear();
    scratch.byte_cell.clear();
    scratch.wide.clear();
    scratch.raw.clear();
    for (rel, cell) in cells.iter().enumerate() {
        scratch.wide.push(cell.kind == CellKind::Wide);
        if cell.kind == CellKind::Spacer {
            continue;
        }
        match cell.extra {
            Some(chars) if !chars.is_empty() => {
                scratch.text.extend(chars.iter().map(|&c| shaped_char(c)))
            }
            _ => scratch.text.push(shaped_char(cell.c)),
        }
        let rel = u16::try_from(rel).expect("rows are capped at u16::MAX cells");
        scratch.byte_cell.resize(scratch.text.len(), rel);
    }
    let text = scratch.text.as_str();
    let Ok(len) = i32::try_from(text.len()) else {
        return;
    };
    let attrs = pango::AttrList::new();
    attrs.insert(pango::AttrFontDesc::new(faces.shaping_description(style)));
    if !features.pango_features().is_empty() {
        attrs.insert(pango::AttrFontFeatures::new(features.pango_features()));
    }
    let spec = faces.spec();
    let mut glyphs = pango::GlyphString::new();
    for item in pango::itemize(ctx, text, 0, len, &attrs, None) {
        let (Ok(start), Ok(length)) = (
            usize::try_from(item.offset()),
            usize::try_from(item.length()),
        ) else {
            continue;
        };
        let Some(item_text) = text.get(start..start + length) else {
            continue;
        };
        let analysis = item.analysis();
        let font = analysis.font();
        let font_id = fonts.intern(&font, spec.size_px, spec.scale, spec.options);
        pango::shape_with_flags(
            item_text,
            Some(text),
            analysis,
            &mut glyphs,
            pango::ShapeFlags::NONE,
        );
        let clusters = glyphs.log_clusters();
        let item_cells = scratch.byte_cell.get(start..).unwrap_or(&[]);
        for (info, &cluster) in glyphs.glyph_info().iter().zip(clusters) {
            let Ok(cluster) = usize::try_from(cluster) else {
                continue;
            };
            let glyph = info.glyph();
            let geometry = info.geometry();
            let color = crate::ffi::glyph_is_color(info);
            let inked = glyph != GLYPH_EMPTY && has_ink(&font, glyph);
            let fit = inked
                .then(|| cluster_fit(item_text, clusters, cluster, item_cells, color))
                .flatten();
            scratch.raw.push(RawGlyph {
                font: font_id,
                glyph,
                byte: start + cluster,
                width: geometry.width(),
                x_offset: geometry.x_offset(),
                y_offset: geometry.y_offset(),
                color,
                inked,
                fit,
            });
        }
    }
    anchor(&scratch.raw, &scratch.byte_cell, &scratch.wide, out);
}

/// Constraint index of a glyph whose cluster starts at byte `cluster` of `item_text`: that of
/// the cluster's first scalar (`fit::fit_flags`) when the cluster lies in one cell and the
/// glyph is not colour; None otherwise, so a ligature over several cells keeps its natural
/// size. Later scalars (variation selectors, marks) do not count. `clusters` are the item's
/// log clusters; `item_cells[b]` is the cell of item byte `b`.
fn cluster_fit(
    item_text: &str,
    clusters: &[i32],
    cluster: usize,
    item_cells: &[u16],
    color: bool,
) -> Option<u16> {
    if color {
        return None;
    }
    let fit = fit_flags(item_text.get(cluster..)?.chars().next()?)?;
    let end = clusters
        .iter()
        .filter_map(|&c| usize::try_from(c).ok())
        .filter(|&c| c > cluster)
        .min()
        .unwrap_or(item_text.len());
    let first = item_cells.get(cluster)?;
    (Some(first) == item_cells.get(end - 1)).then_some(fit)
}

/// Whether `glyph` draws anything: `calt` spacer glyphs and spaces have an empty ink box.
fn has_ink(font: &pango::Font, glyph: u32) -> bool {
    let (ink, _) = font.glyph_extents(glyph);
    ink.width() > 0 && ink.height() > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_cluster_in_one_cell_is_fitted() {
        // U+F013 is 3 bytes in cell 0, then ' ' in cell 1, 'x' in cell 2.
        let fit = cluster_fit("\u{F013} x", &[0, 3, 4], 0, &[0, 0, 0, 1, 2], false);
        assert_eq!(fit, fit_flags('\u{F013}'));
        assert!(fit.is_some());
    }

    #[test]
    fn a_cluster_over_two_cells_is_not_fitted() {
        let fit = cluster_fit("\u{F013}\u{F013}", &[0], 0, &[0, 0, 0, 1, 1, 1], false);
        assert_eq!(fit, None);
    }

    #[test]
    fn a_variation_selector_leaves_its_base_fitted() {
        let fit = cluster_fit("\u{F013}\u{FE0E}", &[0, 0], 0, &[0; 6], false);
        assert_eq!(fit, fit_flags('\u{F013}'));
    }

    #[test]
    fn colour_text_and_sprite_clusters_are_not_fitted() {
        assert_eq!(
            cluster_fit("\u{F013}", &[0], 0, &[0; 3], true),
            None,
            "colour"
        );
        assert_eq!(cluster_fit("a", &[0], 0, &[0], false), None);
        assert_eq!(
            cluster_fit("\u{E0B0}", &[0], 0, &[0; 3], false),
            None,
            "sprite"
        );
    }
}
