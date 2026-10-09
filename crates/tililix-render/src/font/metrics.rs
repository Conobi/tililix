//! Cell metrics measured from the regular face: integer device px, the same on any context.

use pango::prelude::*;

use crate::font::fonts::FaceSet;
use crate::types::{CellMetrics, FontError, FontRenderOptions, FontSpec, FontStyle, HintStyle};

/// Largest cell side accepted, device px; anything wider or taller is a broken font.
const MAX_CELL_PX: f64 = 4096.0;

/// Regular-face metrics in device px before rounding. Positions keep Pango's sign: distance of
/// the line's top above the baseline, negative below it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RawMetrics {
    pub(crate) ascent: f64,
    pub(crate) descent: f64,
    pub(crate) underline_position: f64,
    pub(crate) underline_thickness: f64,
    pub(crate) strikethrough_position: f64,
    pub(crate) strikethrough_thickness: f64,
}

/// Rounds raw metrics into a cell: width = widest finite advance, height = ascent + descent,
/// decoration tops measured down from the cell top and clamped inside it, thickness ≥ 1.
/// None when the cell would be empty, non-finite or wider/taller than 4096 px.
pub(crate) fn assemble(advances: &[f64], raw: RawMetrics) -> Option<CellMetrics> {
    let widest = advances
        .iter()
        .copied()
        .filter(|a| a.is_finite())
        .fold(0.0_f64, f64::max);
    let width = widest.round();
    let height = (raw.ascent + raw.descent).round();
    let valid = |v: f64| (1.0..=MAX_CELL_PX).contains(&v);
    if !valid(width) || !valid(height) {
        return None;
    }
    let baseline = raw.ascent.round().clamp(0.0, height);
    let line = |position: f64, thickness: f64| {
        let thickness = if thickness.is_finite() {
            thickness.round().clamp(1.0, height)
        } else {
            1.0
        };
        let top = if position.is_finite() {
            baseline - position.round()
        } else {
            baseline
        };
        (top.clamp(0.0, height - thickness), thickness)
    };
    let (underline_position, underline_thickness) =
        line(raw.underline_position, raw.underline_thickness);
    let (strikethrough_position, strikethrough_thickness) =
        line(raw.strikethrough_position, raw.strikethrough_thickness);
    Some(CellMetrics {
        width: width as u32,
        height: height as u32,
        baseline: baseline as u32,
        underline_position: underline_position as u32,
        underline_thickness: underline_thickness as u32,
        strikethrough_position: strikethrough_position as u32,
        strikethrough_thickness: strikethrough_thickness as u32,
    })
}

impl CellMetrics {
    /// Measures `spec`'s regular face on a fresh context sharing `ctx`'s font map, so `ctx`'s own
    /// options and resolution never matter: equal inputs give equal metrics on any context or
    /// thread. Width = widest advance over U+0020–U+007E, each shaped alone.
    pub fn measure(ctx: &pango::Context, spec: &FontSpec) -> Result<CellMetrics, FontError> {
        if !(spec.size_px.is_finite() && spec.size_px > 0.0) {
            return Err(FontError::Size(spec.size_px));
        }
        let no_font = || FontError::NoFont(spec.family.clone());
        let font_map = ctx.font_map().ok_or_else(no_font)?;
        let ctx = options_context(&font_map, spec.options);
        let faces = FaceSet::new(spec);
        let desc = faces.description(FontStyle::Regular);
        let font = ctx.load_font(desc).ok_or_else(no_font)?;
        let m = font.metrics(None);
        let raw = RawMetrics {
            ascent: px(m.ascent()),
            descent: px(m.descent()),
            underline_position: px(m.underline_position()),
            underline_thickness: px(m.underline_thickness()),
            strikethrough_position: px(m.strikethrough_position()),
            strikethrough_thickness: px(m.strikethrough_thickness()),
        };
        assemble(&ascii_advances(&ctx, desc), raw).ok_or(FontError::Size(spec.size_px))
    }
}

/// A context on `font_map` with gray antialiasing, hint metrics on and `options`' hint style.
/// Fonts loaded through it carry these options into shaping and rasterisation.
pub(crate) fn options_context(
    font_map: &pango::FontMap,
    options: FontRenderOptions,
) -> pango::Context {
    let ctx = font_map.create_context();
    match cairo::FontOptions::new() {
        Ok(mut cairo_options) => {
            cairo_options.set_antialias(cairo::Antialias::Gray);
            cairo_options.set_subpixel_order(cairo::SubpixelOrder::Default);
            cairo_options.set_hint_metrics(cairo::HintMetrics::On);
            cairo_options.set_hint_style(match options.hint_style {
                HintStyle::Default => cairo::HintStyle::Default,
                HintStyle::None => cairo::HintStyle::None,
                HintStyle::Slight => cairo::HintStyle::Slight,
                HintStyle::Medium => cairo::HintStyle::Medium,
                HintStyle::Full => cairo::HintStyle::Full,
            });
            pangocairo::functions::context_set_font_options(&ctx, Some(&cairo_options));
        }
        Err(err) => log::warn!("cannot create Cairo font options, using the font map's: {err}"),
    }
    ctx
}

/// Pango units to device px.
fn px(units: i32) -> f64 {
    f64::from(units) / f64::from(pango::SCALE)
}

/// Logical advance of each printable ASCII character shaped alone, device px.
fn ascii_advances(ctx: &pango::Context, desc: &pango::FontDescription) -> Vec<f64> {
    let attrs = pango::AttrList::new();
    attrs.insert(pango::AttrFontDesc::new(desc));
    let mut glyphs = pango::GlyphString::new();
    (0x20_u8..=0x7e)
        .map(|byte| {
            let text = char::from(byte).to_string();
            pango::itemize(ctx, &text, 0, 1, &attrs, None)
                .iter()
                .map(|item| {
                    pango::shape(&text, item.analysis(), &mut glyphs);
                    px(glyphs.width())
                })
                .sum()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw() -> RawMetrics {
        RawMetrics {
            ascent: 10.4,
            descent: 3.3,
            underline_position: -1.6,
            underline_thickness: 0.3,
            strikethrough_position: 4.2,
            strikethrough_thickness: 1.4,
        }
    }

    #[test]
    fn width_is_the_widest_advance_rounded() {
        assert_eq!(assemble(&[7.2, 9.6, 8.0], raw()).expect("valid").width, 10);
        assert_eq!(
            assemble(&[8.5], raw()).expect("valid").width,
            9,
            "half rounds up"
        );
        assert_eq!(
            assemble(&[f64::NAN, 6.4], raw()).expect("valid").width,
            6,
            "non-finite advances are ignored"
        );
    }

    #[test]
    fn height_and_baseline_round_the_font_metrics() {
        let m = assemble(&[8.0], raw()).expect("valid");
        assert_eq!((m.height, m.baseline), (14, 10));
    }

    #[test]
    fn decorations_are_measured_down_from_the_cell_top() {
        let m = assemble(&[8.0], raw()).expect("valid");
        assert_eq!((m.underline_position, m.underline_thickness), (12, 1));
        assert_eq!(
            (m.strikethrough_position, m.strikethrough_thickness),
            (6, 1)
        );
    }

    #[test]
    fn decorations_stay_inside_the_cell() {
        let deep = RawMetrics {
            underline_position: -40.0,
            underline_thickness: 3.0,
            strikethrough_position: 99.0,
            ..raw()
        };
        let m = assemble(&[8.0], deep).expect("valid");
        assert_eq!(
            m.underline_position, 11,
            "clamped to height minus thickness"
        );
        assert_eq!(m.strikethrough_position, 0);
    }

    #[test]
    fn empty_or_absurd_cells_are_rejected() {
        assert_eq!(assemble(&[], raw()), None);
        assert_eq!(assemble(&[0.4], raw()), None);
        assert_eq!(
            assemble(
                &[8.0],
                RawMetrics {
                    ascent: f64::NAN,
                    ..raw()
                }
            ),
            None
        );
        assert_eq!(assemble(&[1.0e6], raw()), None);
    }
}
