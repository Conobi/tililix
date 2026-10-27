//! Symbol fit, ported from Ghostty: a codepoint with a Nerd Font constraint (size mode,
//! alignment, padding, patcher scale group) gets it applied to the glyph's ink box inside one
//! cell, or two when the row leaves room (`assign_targets`); any other Ghostty symbol is only
//! scaled down to fit. Applies whatever font supplied the glyph, except sprites and colour
//! glyphs. The constraint index travels in the `GlyphKey`.
//!
//! The constraint maths port Ghostty's `src/font/Glyph.zig` and `src/renderer/cell.zig`
//! (MIT, Copyright (c) 2024 Mitchell Hashimoto, Ghostty contributors; full text in
//! `crates/tililix-vt/ghostty/LICENSE`).

use std::cmp::Ordering;

use pango::prelude::*;

use crate::font::nerd_constraints::{CONSTRAINTS, RANGES};
use crate::font::raster::{self, Ink, Target};
use crate::font::shape::{CellInput, CellKind, ShapedGlyph};
use crate::font::sprite::is_sprite;
use crate::types::{CellMetrics, GlyphBitmap, GlyphFlags, GlyphKey};

/// How a constrained glyph is sized (Ghostty `Constraint.Size`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Size {
    None,
    /// Scaled down to fit, aspect kept.
    Fit,
    /// Scaled up or down to fit, aspect kept.
    Cover,
    /// Like `Cover`, but in two cells never larger than the one-cell size allows (Nerd Fonts).
    FitCover1,
    /// Both axes scaled to the box, aspect not kept (capped by `max_xy_ratio`).
    Stretch,
}

/// Placement on one axis (Ghostty `Constraint.Align`); `Center1` centres in the first cell
/// even in a two-cell box, which left-aligns a glyph wider than a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Align {
    None,
    Start,
    End,
    /// Kept for parity with Ghostty, whose generator can emit it: today's table does not, so
    /// only tests build it. When a regenerated table does, this `expect` fails the build and
    /// should simply go.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Ghostty's mode, unused by today's Nerd Font table"
        )
    )]
    Center,
    Center1,
}

/// The height a constraint scales to: the face height, or Ghostty's icon height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Height {
    Cell,
    Icon,
}

/// Ghostty's `RenderOptions.Constraint`: how one icon is sized and placed. `relative_*`
/// place the glyph inside its patcher scale group's box, so the whole group is sized as one
/// and its icons keep their relative sizes. Pads are fractions of the face (negative = overlap).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Constraint {
    pub(crate) size: Size,
    pub(crate) align_vertical: Align,
    pub(crate) align_horizontal: Align,
    pub(crate) pad_top: f64,
    pub(crate) pad_left: f64,
    pub(crate) pad_right: f64,
    pub(crate) pad_bottom: f64,
    pub(crate) relative_width: f64,
    pub(crate) relative_height: f64,
    pub(crate) relative_x: f64,
    pub(crate) relative_y: f64,
    pub(crate) max_xy_ratio: Option<f64>,
    pub(crate) max_constraint_width: u8,
    pub(crate) height: Height,
}

/// A glyph's box in device px, Ghostty's convention: `x` from the cell's left edge, `y` up
/// from the cell's bottom edge to the box's bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GlyphBox {
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) x: f64,
    pub(crate) y: f64,
}

/// The part of Ghostty's grid `Metrics` the constraints read, device px. `cell_baseline` and
/// `face_y` are measured up from the cell's bottom edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct IconMetrics {
    pub(crate) cell_width: f64,
    pub(crate) cell_height: f64,
    pub(crate) cell_baseline: f64,
    pub(crate) face_width: f64,
    pub(crate) face_height: f64,
    pub(crate) face_y: f64,
    pub(crate) icon_height: f64,
    pub(crate) icon_height_single: f64,
}

impl IconMetrics {
    /// Ghostty's metrics for a Tililix cell: the face width is the cell width (advances are
    /// hinted, so Ghostty's centring of a narrower face in the cell is a no-op), the face height is ascent + descent (cells have no line gap), and icon heights
    /// follow Ghostty (`Metrics.zig` 306–307) with `cap` the cap height.
    pub(crate) fn from_face(cell: &CellMetrics, ascent: f64, descent: f64, cap: f64) -> Self {
        let (width, height) = (f64::from(cell.width), f64::from(cell.height));
        let cell_baseline = height - f64::from(cell.baseline);
        let face_height = ascent + descent;
        Self {
            cell_width: width,
            cell_height: height,
            cell_baseline,
            face_width: width,
            face_height,
            face_y: cell_baseline - descent,
            icon_height: face_height,
            icon_height_single: (2.0 * cap + face_height) / 3.0,
        }
    }

    /// Measures the face behind `desc` on `ctx`: ascent and descent from its metrics, cap
    /// height from the ink of 'H' (75 % of the ascent when it has none, as in Ghostty).
    /// Without a font, the cell itself stands in for the face.
    pub(crate) fn measure(
        ctx: &pango::Context,
        desc: &pango::FontDescription,
        cell: &CellMetrics,
    ) -> Self {
        let unit = f64::from(pango::SCALE);
        let Some(font) = ctx.load_font(desc) else {
            let ascent = f64::from(cell.baseline);
            let descent = f64::from(cell.height) - ascent;
            return Self::from_face(cell, ascent, descent, 0.75 * ascent);
        };
        let m = font.metrics(None);
        let (ascent, descent) = (f64::from(m.ascent()) / unit, f64::from(m.descent()) / unit);
        let cap = cap_height(ctx, desc)
            .filter(|&cap| cap > 0.0)
            .unwrap_or(0.75 * ascent);
        Self::from_face(cell, ascent, descent, cap)
    }
}

impl Constraint {
    /// Changes nothing (Ghostty `.none`); the base of every generated constraint.
    pub(crate) const NONE: Constraint = Constraint {
        size: Size::None,
        align_vertical: Align::None,
        align_horizontal: Align::None,
        pad_top: 0.0,
        pad_left: 0.0,
        pad_right: 0.0,
        pad_bottom: 0.0,
        relative_width: 1.0,
        relative_height: 1.0,
        relative_x: 0.0,
        relative_y: 0.0,
        max_xy_ratio: None,
        max_constraint_width: 2,
        height: Height::Cell,
    };

    /// What Ghostty gives a symbol with no Nerd constraint: scaled down to fit, never up.
    pub(crate) const SYMBOL_FIT: Constraint = Constraint {
        size: Size::Fit,
        ..Constraint::NONE
    };

    /// False when the glyph keeps its natural size and place (Ghostty `doesAnything`); such a
    /// glyph is also drawn hinted.
    pub(crate) fn does_anything(&self) -> bool {
        self.size != Size::None
            || self.align_horizontal != Align::None
            || self.align_vertical != Align::None
    }

    /// The box `glyph` is moved and scaled to inside `constraint_width` cells (Ghostty
    /// `Constraint.constrain`). A stretched glyph is sized against the cell itself, not the
    /// face, and overlap padding is dropped so it ends exactly on the grid.
    pub(crate) fn constrain(
        &self,
        glyph: GlyphBox,
        m: &IconMetrics,
        constraint_width: u8,
    ) -> GlyphBox {
        if !self.does_anything() {
            return glyph;
        }
        if self.size == Size::Stretch {
            let grid = IconMetrics {
                face_width: m.cell_width,
                face_height: m.cell_height,
                face_y: 0.0,
                ..*m
            };
            let unpadded = Constraint {
                pad_bottom: self.pad_bottom.max(0.0),
                pad_top: self.pad_top.max(0.0),
                pad_left: self.pad_left.max(0.0),
                pad_right: self.pad_right.max(0.0),
                ..*self
            };
            return unpadded.constrain_inner(glyph, &grid, constraint_width);
        }
        self.constrain_inner(glyph, m, constraint_width)
    }

    /// Scales and aligns the glyph's scale-group box, then maps the glyph back into it.
    fn constrain_inner(&self, glyph: GlyphBox, m: &IconMetrics, constraint_width: u8) -> GlyphBox {
        // Like the patcher: never stretch across two cells in an extra-wide face.
        let cells = if self.size == Size::Stretch && m.face_width > 0.9 * m.face_height {
            1
        } else {
            self.max_constraint_width.min(constraint_width)
        };
        let (group_w, group_h) = (
            glyph.width / self.relative_width,
            glyph.height / self.relative_height,
        );
        let mut group = GlyphBox {
            width: group_w,
            height: group_h,
            x: glyph.x - group_w * self.relative_x,
            y: glyph.y - group_h * self.relative_y,
        };
        let (wf, hf) = self.scale_factors(group, m, cells);
        let (cx, cy) = (group.x + group.width / 2.0, group.y + group.height / 2.0);
        group.width *= wf;
        group.height *= hf;
        group.x = cx - group.width / 2.0;
        group.y = cy - group.height / 2.0;
        group.y = self.aligned_y(group, m);
        group.x = self.aligned_x(group, m, cells);
        GlyphBox {
            width: wf * glyph.width,
            height: hf * glyph.height,
            x: group.x + group.width * self.relative_x,
            y: group.y + group.height * self.relative_y,
        }
    }

    /// (width, height) scale factors of the group box in `cells` cells.
    fn scale_factors(&self, group: GlyphBox, m: &IconMetrics, cells: u8) -> (f64, f64) {
        if self.size == Size::None {
            return (1.0, 1.0);
        }
        let multi_cell = cells > 1;
        let target_w = (f64::from(cells) - (self.pad_left + self.pad_right)) * m.face_width;
        let height = match self.height {
            Height::Cell => m.face_height,
            Height::Icon if multi_cell => m.icon_height,
            Height::Icon => m.icon_height_single,
        };
        let target_h = (1.0 - (self.pad_bottom + self.pad_top)) * height;
        let mut wf = target_w / group.width;
        let mut hf = target_h / group.height;
        match self.size {
            Size::None | Size::Stretch => {}
            Size::Fit => {
                hf = 1.0_f64.min(wf).min(hf);
                wf = hf;
            }
            Size::Cover => {
                hf = wf.min(hf);
                wf = hf;
            }
            Size::FitCover1 => {
                hf = wf.min(hf);
                if multi_cell && hf > 1.0 {
                    // Ghostty fixes the patcher here: room in a second cell never grows an
                    // icon past its one-cell size.
                    let (_, single) = self.scale_factors(group, m, 1);
                    hf = single.max(1.0);
                }
                wf = hf;
            }
        }
        if let Some(ratio) = self.max_xy_ratio {
            if group.width * wf > group.height * hf * ratio {
                wf = group.height * hf * ratio / group.width;
            }
        }
        (wf, hf)
    }

    /// Bottom of the group box, inside the padded face box.
    fn aligned_y(&self, group: GlyphBox, m: &IconMetrics) -> f64 {
        if self.size == Size::None && self.align_vertical == Align::None {
            return group.y;
        }
        let start = m.face_y + self.pad_bottom * m.face_height;
        let end = m.face_y + (m.face_height - group.height - self.pad_top * m.face_height);
        let center = (start + end) / 2.0;
        match self.align_vertical {
            Align::None if end < start => center,
            Align::None => start.max(group.y.min(end)),
            Align::Start => start,
            Align::End => end,
            Align::Center | Align::Center1 => center,
        }
    }

    /// Left of the group box; a glyph never starts left of the padded cell.
    fn aligned_x(&self, group: GlyphBox, m: &IconMetrics, cells: u8) -> f64 {
        if self.size == Size::None && self.align_horizontal == Align::None {
            return group.x;
        }
        let span = m.face_width + f64::from(cells.saturating_sub(1)) * m.cell_width;
        let pad_right = self.pad_right * m.face_width;
        let start = self.pad_left * m.face_width;
        let end = span - group.width - pad_right;
        match self.align_horizontal {
            Align::None => start.max(group.x.min(end)),
            Align::Start => start,
            Align::End => start.max(end),
            Align::Center => start.max((start + end) / 2.0),
            Align::Center1 => start.max((start + m.face_width - group.width - pad_right) / 2.0),
        }
    }
}

/// Constraint index of a symbol Ghostty's table does not cover: `Constraint::SYMBOL_FIT`.
pub(crate) const SYMBOL_FIT_ID: u16 = u16::MAX;

/// The constraint `id` names: `CONSTRAINTS[id]`, `SYMBOL_FIT` for any other value.
pub(crate) fn constraint(id: u16) -> &'static Constraint {
    CONSTRAINTS
        .get(usize::from(id))
        .unwrap_or(&Constraint::SYMBOL_FIT)
}

/// Constraint index for a cluster whose first scalar is `c`, Ghostty's rule
/// (`renderer/generic.zig`, `addGlyph`): the Nerd constraint of `c` when the table has one,
/// else `SYMBOL_FIT_ID` when `c` is a symbol (`is_symbol`: private use, which holds the old
/// Material icons up to U+F8FF, arrows, dingbats…), else None. Sprites are never fitted:
/// they are drawn to the cell already.
pub(crate) fn fit_flags(c: char) -> Option<u16> {
    if is_sprite(c) {
        return None;
    }
    let cp = u32::from(c);
    let row = RANGES
        .binary_search_by(|&(lo, hi, _)| {
            if hi < cp {
                Ordering::Less
            } else if lo > cp {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })
        .ok()
        .and_then(|i| RANGES.get(i));
    match row {
        Some(&(_, _, index)) => Some(index),
        None => is_symbol(c).then_some(SYMBOL_FIT_ID),
    }
}

/// Row pass: adds WIDE to FIT glyphs, as Ghostty does, when the glyph's constraint allows 2
/// cells and Ghostty's `constraintWidth` gives the cell two: the next cell is blank
/// ('\0', ' ' or U+2002, narrow, no extra), the previous cell is not a symbol, and it is not
/// the last column. The blank cell's colours, selection and cursor do not count. A wide
/// cell's icon already has WIDE from the shaper.
pub(crate) fn assign_targets(cells: &[CellInput<'_>], glyphs: &mut [ShapedGlyph]) {
    for glyph in glyphs.iter_mut() {
        let flags = glyph.key.flags;
        if !flags.contains(GlyphFlags::FIT) || flags.contains(GlyphFlags::WIDE) {
            continue;
        }
        if constraint(glyph.key.constraint).max_constraint_width >= 2
            && has_room(cells, usize::from(glyph.cell))
        {
            glyph.key.flags |= GlyphFlags::WIDE;
        }
    }
}

/// Ghostty's `constraintWidth` = 2 for the narrow cell at `col` (`cell.zig` 250–289).
fn has_room(cells: &[CellInput<'_>], col: usize) -> bool {
    let Some(cell) = cells.get(col) else {
        return false;
    };
    if cell.kind != CellKind::Narrow || !is_symbol(cell.c) {
        return false;
    }
    let Some(next) = cells.get(col + 1) else {
        return false;
    };
    let after_symbol = col
        .checked_sub(1)
        .and_then(|prev| cells.get(prev))
        .is_some_and(|prev| {
            prev.kind != CellKind::Spacer && is_symbol(prev.c) && !is_graphics_element(prev.c)
        });
    !after_symbol
        && next.kind == CellKind::Narrow
        && matches!(next.c, '\0' | ' ' | '\u{2002}')
        && next.extra.is_none_or(<[char]>::is_empty)
}

/// Ghostty's `isSymbol`: private use, or the Arrows, Enclosed Alphanumerics, Miscellaneous
/// Symbols, Dingbats, Enclosed Alphanumeric Supplement, Miscellaneous Symbols and Pictographs,
/// Emoticons, or Transport and Map Symbols blocks.
fn is_symbol(c: char) -> bool {
    matches!(
        c,
        '\u{E000}'..='\u{F8FF}'
            | '\u{F0000}'..='\u{FFFFD}'
            | '\u{100000}'..='\u{10FFFD}'
            | '\u{2190}'..='\u{21FF}'
            | '\u{2460}'..='\u{24FF}'
            | '\u{2600}'..='\u{26FF}'
            | '\u{2700}'..='\u{27BF}'
            | '\u{1F100}'..='\u{1F1FF}'
            | '\u{1F300}'..='\u{1F5FF}'
            | '\u{1F600}'..='\u{1F64F}'
            | '\u{1F680}'..='\u{1F6FF}'
    )
}

/// Ghostty's `isGraphicsElement`: box drawing, blocks, legacy computing, Powerline. A symbol
/// of these before an icon still leaves it room.
fn is_graphics_element(c: char) -> bool {
    matches!(
        c,
        '\u{2500}'..='\u{259F}'
            | '\u{1FB00}'..='\u{1FBFF}'
            | '\u{1CC00}'..='\u{1CEBF}'
            | '\u{E0B0}'..='\u{E0D7}'
    )
}

/// Height of the ink of 'H' above the baseline in the face behind `desc`, device px.
fn cap_height(ctx: &pango::Context, desc: &pango::FontDescription) -> Option<f64> {
    let attrs = pango::AttrList::new();
    attrs.insert(pango::AttrFontDesc::new(desc));
    let item = pango::itemize(ctx, "H", 0, 1, &attrs, None)
        .into_iter()
        .next()?;
    let mut glyphs = pango::GlyphString::new();
    pango::shape("H", item.analysis(), &mut glyphs);
    let glyph = glyphs.glyph_info().first()?.glyph();
    let (ink, _) = item.analysis().font().glyph_extents(glyph);
    Some(-f64::from(ink.y()) / f64::from(pango::SCALE))
}

/// A FIT key's bitmap: the glyph's ink box (Ghostty's glyph rect) constrained by its
/// constraint in one cell, two with WIDE, then drawn there by Pango (`raster::draw_fitted`).
/// `font` must be unhinted (`FontTable::unhinted`) when the constraint does anything: hinting
/// at one size and drawing at another only shifts its edges. `baseline` is the cell's
/// baseline below its top. None: no ink (under a quarter pixel, as in Ghostty), or over `cap`.
pub(crate) fn rasterize(
    font: &pango::Font,
    key: GlyphKey,
    icon: &IconMetrics,
    baseline: u32,
    cap: u32,
) -> Option<GlyphBitmap> {
    let rule = constraint(key.constraint);
    let (extents, _) = font.glyph_extents(key.glyph);
    let unit = f64::from(pango::SCALE);
    let ink = Ink {
        x: f64::from(extents.x()) / unit,
        y: f64::from(extents.y()) / unit,
        w: f64::from(extents.width()) / unit,
        h: f64::from(extents.height()) / unit,
    };
    if !(ink.w >= 0.25 && ink.h >= 0.25) {
        return None;
    }
    let cells = if key.flags.contains(GlyphFlags::WIDE) {
        2
    } else {
        1
    };
    let glyph = GlyphBox {
        width: ink.w,
        height: ink.h,
        x: ink.x,
        y: icon.cell_baseline - (ink.y + ink.h),
    };
    let placed = rule.constrain(glyph, icon, cells);
    let target = Target {
        x: placed.x,
        top: icon.cell_height - (placed.y + placed.height),
        width: placed.width,
        height: placed.height,
    };
    raster::draw_fitted(font, key.glyph, ink, target, baseline, cap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{FontId, FontStyle, GlyphFlags, GlyphKey};

    /// Ghostty's test grid (JetBrains Mono, CoreText, 12 pt at 96 dpi).
    pub(super) const JETBRAINS: IconMetrics = IconMetrics {
        cell_width: 10.0,
        cell_height: 22.0,
        cell_baseline: 5.0,
        face_width: 9.6,
        face_height: 21.12,
        face_y: 0.2,
        icon_height: 21.12,
        icon_height_single: 44.48 / 3.0,
    };

    pub(super) fn assert_near(expected: GlyphBox, actual: GlyphBox) {
        for (e, a) in [
            (expected.width, actual.width),
            (expected.height, actual.height),
            (expected.x, actual.x),
            (expected.y, actual.y),
        ] {
            assert!(
                (e - a).abs() < 1e-6,
                "expected {expected:?}, got {actual:?}"
            );
        }
    }

    #[test]
    fn no_constraint_leaves_the_glyph_alone() {
        let x = GlyphBox {
            width: 6.784,
            height: 15.28,
            x: 1.408,
            y: 4.84,
        };
        for width in [1, 2] {
            assert_near(x, Constraint::NONE.constrain(x, &JETBRAINS, width));
        }
    }

    #[test]
    fn symbol_fit_only_scales_down() {
        let square = GlyphBox {
            width: 10.272,
            height: 10.272,
            x: 2.864,
            y: 5.304,
        };
        assert_near(
            GlyphBox {
                width: 9.6,
                height: 9.6,
                x: 0.0,
                y: 5.64,
            },
            Constraint::SYMBOL_FIT.constrain(square, &JETBRAINS, 1),
        );
        assert_near(
            square,
            Constraint::SYMBOL_FIT.constrain(square, &JETBRAINS, 2),
        );
    }

    #[test]
    fn cover_with_padding_centres_in_two_cells() {
        let emoji = Constraint {
            size: Size::Cover,
            align_horizontal: Align::Center,
            align_vertical: Align::Center,
            pad_left: 0.025,
            pad_right: 0.025,
            ..Constraint::NONE
        };
        let glyph = GlyphBox {
            width: 20.0,
            height: 20.0,
            x: 0.46,
            y: 1.0,
        };
        assert_near(
            GlyphBox {
                width: 18.72,
                height: 18.72,
                x: 0.44,
                y: 1.4,
            },
            emoji.constrain(glyph, &JETBRAINS, 2),
        );
    }

    /// A glyph a quarter of its group's height is sized and placed as part of the group: the
    /// group box covers the cell, the glyph keeps its share and offset inside it.
    #[test]
    fn a_scale_group_sizes_the_group_box_not_the_glyph() {
        let member = Constraint {
            size: Size::Cover,
            align_horizontal: Align::Start,
            align_vertical: Align::Start,
            relative_width: 0.5,
            relative_height: 0.25,
            relative_x: 0.25,
            relative_y: 0.5,
            ..Constraint::NONE
        };
        let glyph = GlyphBox {
            width: 2.0,
            height: 2.0,
            x: 3.0,
            y: 6.0,
        };
        // Group 4 × 8 scaled by min(9.6 / 4, 21.12 / 8) = 2.4 to 9.6 × 19.2 at (0, 0.2).
        assert_near(
            GlyphBox {
                width: 4.8,
                height: 4.8,
                x: 2.4,
                y: 9.8,
            },
            member.constrain(glyph, &JETBRAINS, 1),
        );
        let alone = Constraint {
            relative_width: 1.0,
            relative_height: 1.0,
            relative_x: 0.0,
            relative_y: 0.0,
            ..member
        };
        assert_near(
            GlyphBox {
                width: 9.6,
                height: 9.6,
                x: 0.0,
                y: 0.2,
            },
            alone.constrain(glyph, &JETBRAINS, 1),
        );
    }

    #[test]
    fn icon_metrics_follow_ghostty_from_the_cell_and_face() {
        let cell = crate::types::CellMetrics {
            width: 10,
            height: 22,
            baseline: 17,
            underline_position: 19,
            underline_thickness: 1,
            strikethrough_position: 12,
            strikethrough_thickness: 1,
        };
        let m = IconMetrics::from_face(&cell, 16.5, 4.62, 7.0);
        assert_eq!(
            (m.cell_width, m.cell_height, m.cell_baseline),
            (10.0, 22.0, 5.0)
        );
        assert_eq!(
            m.face_width, 10.0,
            "advances are hinted: the face is the cell"
        );
        assert!((m.face_height - 21.12).abs() < 1e-9);
        assert!(
            (m.face_y - 0.38).abs() < 1e-9,
            "baseline 5 above the cell bottom, descent 4.62"
        );
        assert!((m.icon_height - 21.12).abs() < 1e-9);
        assert!((m.icon_height_single - (14.0 + 21.12) / 3.0).abs() < 1e-9);
    }

    #[test]
    fn the_table_has_ghosttys_constraints_sorted_by_codepoint() {
        assert_eq!(CONSTRAINTS.len(), 276);
        assert_eq!(RANGES.len(), 413);
        let mut previous: Option<u32> = None;
        for &(lo, hi, index) in &RANGES {
            assert!(lo <= hi && previous.is_none_or(|p| p < lo), "U+{lo:04X}");
            assert!(usize::from(index) < CONSTRAINTS.len(), "U+{lo:04X}");
            previous = Some(hi);
        }
    }

    #[test]
    fn icons_get_their_constraint_and_everything_else_none() {
        let flame = constraint(fit_flags('\u{E0C0}').expect("an icon"));
        assert_eq!(
            (
                flame.size,
                flame.height,
                flame.align_horizontal,
                flame.align_vertical
            ),
            (Size::Stretch, Height::Cell, Align::Start, Align::Center1)
        );
        let bulb = constraint(fit_flags('\u{EA61}').expect("an icon"));
        assert_eq!(
            (bulb.size, bulb.height, bulb.align_horizontal),
            (Size::FitCover1, Height::Icon, Align::Center1)
        );
        assert_eq!(
            constraint(fit_flags('\u{E0D2}').expect("an icon")).max_constraint_width,
            1
        );
        assert_eq!(
            fit_flags('\u{E6B9}'),
            Some(SYMBOL_FIT_ID),
            "an icon Ghostty's table lacks is fitted like a symbol"
        );
        assert_eq!(*constraint(SYMBOL_FIT_ID), Constraint::SYMBOL_FIT);
        for c in [
            'a', ' ', '1', '\u{E0B0}', '\u{E0B3}', '\u{2500}', '\u{2588}',
        ] {
            assert_eq!(fit_flags(c), None, "U+{:04X}", u32::from(c));
        }
    }

    /// Ghostty's rule: the table's constraint, else a plain fit for any symbol, so text
    /// symbols and the old Material icons of a v2 patch fit too, as far as they lie in the
    /// private use area (U+F534–F8FF past the Octicons; their tail U+F900–FD46 is CJK and Arabic, left alone).
    #[test]
    fn symbols_outside_the_table_get_the_plain_fit() {
        for c in ['\u{2665}', '\u{2630}', '\u{276F}'] {
            let id = fit_flags(c).expect("in Ghostty's table");
            assert_ne!(id, SYMBOL_FIT_ID, "U+{:04X}", u32::from(c));
        }
        for c in [
            '\u{F534}',
            '\u{F8A0}',
            '\u{F8FF}',
            '\u{2192}',
            '\u{2460}',
            '\u{2713}',
            '\u{1F100}',
            '\u{1F600}',
            '\u{1F680}',
            '\u{F1AF1}',
            '\u{10FFFD}',
        ] {
            assert_eq!(fit_flags(c), Some(SYMBOL_FIT_ID), "U+{:04X}", u32::from(c));
        }
        for c in [
            '\u{218F}',
            '\u{2200}',
            '\u{25A0}',
            '\u{F900}',
            '\u{FD46}',
            '\u{1F0A0}',
            '\u{1F700}',
            '\u{FE0F}',
        ] {
            assert_eq!(fit_flags(c), None, "U+{:04X}", u32::from(c));
        }
    }

    #[test]
    fn ghosttys_nerd_font_cases() {
        let bulb = constraint(fit_flags('\u{EA61}').expect("an icon"));
        let glyph = GlyphBox {
            width: 9.015625,
            height: 13.015625,
            x: 3.015625,
            y: 3.76525,
        };
        assert_near(
            GlyphBox {
                width: 7.2125,
                height: 10.4125,
                x: 0.8125,
                y: 5.950695224719102,
            },
            bulb.constrain(glyph, &JETBRAINS, 1),
        );
        assert_near(
            GlyphBox {
                x: 1.015625,
                y: 4.7483690308988775,
                ..glyph
            },
            bulb.constrain(glyph, &JETBRAINS, 2),
        );
        let flame = constraint(fit_flags('\u{E0C0}').expect("an icon"));
        let glyph = GlyphBox {
            width: 16.796875,
            height: 16.46875,
            x: -0.796875,
            y: 1.7109375,
        };
        for (cells, width) in [(1, 10.0), (2, 20.0)] {
            assert_near(
                GlyphBox {
                    width,
                    height: 22.0,
                    x: 0.0,
                    y: 0.0,
                },
                flame.constrain(glyph, &JETBRAINS, cells),
            );
        }
    }

    fn cell(c: char) -> CellInput<'static> {
        CellInput {
            c,
            extra: None,
            kind: CellKind::Narrow,
            style: FontStyle::Regular,
            fg: [200, 200, 200, 255],
            is_cursor: false,
        }
    }

    /// The fitted glyph of the icon on column `col`, as the shaper emits it.
    fn icon_at(col: u16, c: char) -> ShapedGlyph {
        ShapedGlyph {
            cell: col,
            key: GlyphKey {
                font: FontId(0),
                glyph: 7,
                flags: GlyphFlags::FIT,
                constraint: fit_flags(c).expect("an icon"),
            },
            dx: 0,
            dy: 0,
        }
    }

    /// Whether the icon on column `col` gets the two-cell box.
    fn widened(cells: &[CellInput<'_>], col: u16) -> bool {
        let mut glyphs = [icon_at(col, cells[usize::from(col)].c)];
        assign_targets(cells, &mut glyphs);
        glyphs[0].key.flags.contains(GlyphFlags::WIDE)
    }

    #[test]
    fn double_widens_an_icon_into_a_blank_next_cell() {
        let gear = cell('\u{F013}');
        assert!(widened(&[gear, cell(' '), cell('x')], 0));
        assert!(widened(&[gear, cell('\0')], 0));
        assert!(widened(&[gear, cell('\u{2002}'), cell('x')], 0), "EN SPACE");
        let cursor = CellInput {
            is_cursor: true,
            fg: [255, 0, 0, 255],
            style: FontStyle::Bold,
            ..cell(' ')
        };
        assert!(
            widened(&[gear, cursor], 0),
            "the blank's looks do not count"
        );
        assert!(
            widened(&[cell('\u{E0B0}'), gear, cell(' ')], 1),
            "a Powerline graphic before the icon does not count as a symbol"
        );
        assert!(
            widened(&[cell('x'), gear, cell(' ')], 1),
            "text before the icon"
        );
    }

    #[test]
    fn an_icon_stays_one_cell_otherwise() {
        let gear = cell('\u{F013}');
        assert!(!widened(&[gear, cell('x')], 0), "text after");
        assert!(!widened(&[gear], 0), "last column");
        assert!(
            !widened(&[gear, gear, cell(' ')], 0),
            "adjacent icons: the first has no blank after it"
        );
        assert!(
            !widened(&[gear, gear, cell(' ')], 1),
            "adjacent icons: the second follows a symbol"
        );
        assert!(
            !widened(&[cell('\u{2764}'), gear, cell(' ')], 1),
            "a dingbat before the icon is a symbol"
        );
        let mark = [' ', '\u{301}'];
        let grapheme = CellInput {
            extra: Some(&mark),
            ..cell(' ')
        };
        assert!(!widened(&[gear, grapheme], 0), "a grapheme is not blank");
        assert!(
            !widened(&[cell('\u{E0D2}'), cell(' ')], 0),
            "E0D2 is limited to one cell"
        );
        assert!(
            !widened(&[cell('\u{23FB}'), cell(' ')], 0),
            "IEC power symbols are not Ghostty symbols"
        );
    }

    #[test]
    fn only_fitted_glyphs_of_narrow_cells_change() {
        let gear = icon_at(0, '\u{F013}');
        let plain = ShapedGlyph {
            key: GlyphKey {
                flags: GlyphFlags::empty(),
                constraint: 0,
                ..gear.key
            },
            ..gear
        };
        let mut glyphs = [plain];
        assign_targets(&[cell('\u{F013}'), cell(' ')], &mut glyphs);
        assert_eq!(glyphs[0], plain, "a glyph without FIT is left alone");
        let wide_cells = [
            CellInput {
                kind: CellKind::Wide,
                ..cell('\u{F013}')
            },
            CellInput {
                kind: CellKind::Spacer,
                ..cell(' ')
            },
            cell(' '),
        ];
        let mut glyphs = [gear];
        assign_targets(&wide_cells, &mut glyphs);
        assert_eq!(
            glyphs[0], gear,
            "a wide cell's icon gets WIDE from the shaper"
        );
    }

    #[test]
    fn powerline_separators_are_sprites_not_fitted() {
        for c in '\u{E0B0}'..='\u{E0BF}' {
            assert_eq!(fit_flags(c), None, "U+{:04X}", u32::from(c));
        }
    }
}
