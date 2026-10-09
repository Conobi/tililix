//! CellMetrics::measure against a Pango-layout oracle at 1, 1.25, 1.5 and 2, and on two contexts.

mod font_common;

use pango::prelude::*;
use tililix_render::font::fonts::FaceSet;
use tililix_render::types::{
    CellMetrics, FontError, FontRenderOptions, FontSpec, FontStyle, HintStyle,
};

const SCALES: [f64; 4] = [1.0, 1.25, 1.5, 2.0];

fn spec(family: &str, scale: f64) -> FontSpec {
    FontSpec::new(
        family,
        11.0,
        96.0,
        scale,
        FontRenderOptions {
            hint_style: HintStyle::Slight,
        },
    )
}

/// The bundled fonts with the Cairo options `measure` applies, positions unrounded.
fn oracle_context(scale: f64) -> pango::Context {
    font_common::init();
    let ctx = font_common::context(scale);
    let mut options = cairo::FontOptions::new().expect("font options");
    options.set_antialias(cairo::Antialias::Gray);
    options.set_hint_metrics(cairo::HintMetrics::On);
    options.set_hint_style(cairo::HintStyle::Slight);
    pangocairo::functions::context_set_font_options(&ctx, Some(&options));
    ctx.set_round_glyph_positions(false);
    ctx
}

/// Widest one-character layout over printable ASCII, rounded: shares no code with `measure`.
fn layout_cell_width(ctx: &pango::Context, spec: &FontSpec) -> u32 {
    let layout = pango::Layout::new(ctx);
    layout.set_font_description(Some(FaceSet::new(spec).description(FontStyle::Regular)));
    let widest = (0x20_u8..=0x7e)
        .map(|byte| {
            layout.set_text(&char::from(byte).to_string());
            layout.extents().1.width()
        })
        .max()
        .expect("printable ASCII is not empty");
    (f64::from(widest) / f64::from(pango::SCALE)).round() as u32
}

/// (rounded ascent + descent, rounded ascent) of the regular face.
fn font_height(ctx: &pango::Context, spec: &FontSpec) -> (u32, u32) {
    let font = ctx
        .load_font(FaceSet::new(spec).description(FontStyle::Regular))
        .expect("bundled font loads");
    let m = font.metrics(None);
    let px = |v: i32| f64::from(v) / f64::from(pango::SCALE);
    (
        (px(m.ascent()) + px(m.descent())).round() as u32,
        px(m.ascent()).round() as u32,
    )
}

#[test]
fn width_is_the_widest_ascii_advance_at_every_scale() {
    for family in ["Fira Mono", "Cascadia Code"] {
        for scale in SCALES {
            let ctx = oracle_context(scale);
            let spec = spec(family, scale);
            let m = CellMetrics::measure(&ctx, &spec).expect("bundled font measures");
            assert_eq!(
                m.width,
                layout_cell_width(&ctx, &spec),
                "{family} at {scale}"
            );
            assert_eq!(
                (m.height, m.baseline),
                font_height(&ctx, &spec),
                "{family} at {scale}"
            );
        }
    }
}

#[test]
fn metrics_follow_the_device_size() {
    let ctx = oracle_context(1.0);
    let one = CellMetrics::measure(&ctx, &spec("Fira Mono", 1.0)).expect("measure");
    let two = CellMetrics::measure(&ctx, &spec("Fira Mono", 2.0)).expect("measure");
    assert!(two.width.abs_diff(2 * one.width) <= 1, "{one:?} vs {two:?}");
    assert!(
        two.height.abs_diff(2 * one.height) <= 2,
        "{one:?} vs {two:?}"
    );
}

#[test]
fn two_contexts_measure_the_same() {
    font_common::init();
    let plain = font_common::context(1.0);
    let other = font_common::context(1.0);
    pangocairo::functions::context_set_resolution(&other, 192.0);
    let mut options = cairo::FontOptions::new().expect("font options");
    options.set_hint_style(cairo::HintStyle::Full);
    pangocairo::functions::context_set_font_options(&other, Some(&options));
    for scale in SCALES {
        let spec = spec("Fira Code", scale);
        assert_eq!(
            CellMetrics::measure(&plain, &spec).expect("measure"),
            CellMetrics::measure(&other, &spec).expect("measure"),
            "scale {scale}"
        );
    }
}

#[test]
fn decorations_fit_in_the_cell() {
    for scale in SCALES {
        let m = CellMetrics::measure(&oracle_context(scale), &spec("Fira Mono", scale))
            .expect("measure");
        assert!(
            m.underline_thickness >= 1 && m.strikethrough_thickness >= 1,
            "{m:?}"
        );
        assert!(
            m.underline_position + m.underline_thickness <= m.height,
            "{m:?}"
        );
        assert!(m.strikethrough_position < m.baseline, "{m:?}");
    }
}

#[test]
fn an_invalid_size_is_an_error() {
    let ctx = oracle_context(1.0);
    let bad = FontSpec {
        size_px: f64::NAN,
        ..spec("Fira Mono", 1.0)
    };
    assert!(matches!(
        CellMetrics::measure(&ctx, &bad),
        Err(FontError::Size(_))
    ));
}
