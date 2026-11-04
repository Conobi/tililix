//! The one small preview of a theme, shared by every place that shows one (the theme list,
//! the profile list and picker, the first-run setup's cards): the theme's background with
//! "Aa" in its foreground, over a strip of its 8 normal palette colours.

use gtk4::prelude::*;

/// Width and height of a swatch in a list row, logical px.
pub(crate) const SWATCH_SIZE: (i32, i32) = (64, 22);

/// Height of the palette strip at the bottom of a swatch, logical px.
const STRIP_HEIGHT: f64 = 5.0;

/// Corner radius of a swatch, logical px.
const RADIUS: f64 = 4.0;

/// The `x` and width of each of the strip's 8 segments across `width`: equal, edge to edge.
pub(crate) fn palette_segments(width: f64) -> [(f64, f64); 8] {
    let step = width / 8.0;
    std::array::from_fn(|i| (step * i as f64, step))
}

/// Paints `scheme`'s 8 normal palette colours as a strip filling `(x, y, width, height)`.
pub(crate) fn draw_palette_strip(
    cr: &gtk4::cairo::Context,
    scheme: &tililix_core::ColorScheme,
    (x, y, width, height): (f64, f64, f64, f64),
) {
    for ((sx, sw), colour) in palette_segments(width)
        .into_iter()
        .zip(&scheme.palette[..8])
    {
        let (r, g, b) = colour.to_f64();
        cr.set_source_rgb(r, g, b);
        // A hair wider, so no seam shows between segments at fractional scales.
        cr.rectangle(x + sx, y, sw + 0.5, height);
        let _ = cr.fill();
    }
}

/// Paints the swatch of `scheme` over `width` × `height`: a rounded rectangle of its
/// background, "Aa" in its foreground, and the palette strip along the bottom.
fn draw_swatch(
    area: &gtk4::DrawingArea,
    cr: &gtk4::cairo::Context,
    scheme: &tililix_core::ColorScheme,
    width: f64,
    height: f64,
) {
    use std::f64::consts::{FRAC_PI_2, PI};
    cr.new_sub_path();
    cr.arc(width - RADIUS, RADIUS, RADIUS, -FRAC_PI_2, 0.0);
    cr.arc(width - RADIUS, height - RADIUS, RADIUS, 0.0, FRAC_PI_2);
    cr.arc(RADIUS, height - RADIUS, RADIUS, FRAC_PI_2, PI);
    cr.arc(RADIUS, RADIUS, RADIUS, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
    cr.save().ok();
    cr.clip();
    let (r, g, b) = scheme.background.to_f64();
    cr.set_source_rgb(r, g, b);
    cr.paint().ok();
    // i18n-ignore: a colour sample, like a palette chip; it shows the theme, not a language
    let layout = area.create_pango_layout(Some("Aa"));
    layout.set_font_description(Some(&gtk4::pango::FontDescription::from_string(
        // i18n-ignore: Pango font description
        "Monospace Bold 7",
    )));
    let (_, text_height) = layout.pixel_size();
    let (r, g, b) = scheme.foreground.to_f64();
    cr.set_source_rgb(r, g, b);
    cr.move_to(
        5.0,
        ((height - STRIP_HEIGHT - f64::from(text_height)) / 2.0).max(0.0),
    );
    pangocairo::functions::show_layout(cr, &layout);
    draw_palette_strip(
        cr,
        scheme,
        (0.0, height - STRIP_HEIGHT, width, STRIP_HEIGHT),
    );
    cr.restore().ok();
}

/// Makes `area` draw `scheme`'s swatch; for list rows that rebind one area to themes.
pub(crate) fn show_on(area: &gtk4::DrawingArea, scheme: &tililix_core::ColorScheme) {
    let scheme = scheme.clone();
    area.set_draw_func(move |area, cr, width, height| {
        draw_swatch(area, cr, &scheme, f64::from(width), f64::from(height));
    });
}

/// A new [`SWATCH_SIZE`] swatch of `scheme`.
pub(crate) fn swatch(scheme: &tililix_core::ColorScheme) -> gtk4::DrawingArea {
    let area = gtk4::DrawingArea::builder()
        .content_width(SWATCH_SIZE.0)
        .content_height(SWATCH_SIZE.1)
        .valign(gtk4::Align::Center)
        .build();
    show_on(&area, scheme);
    area
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_palette_strip_has_eight_equal_segments_edge_to_edge() {
        let segments = palette_segments(80.0);
        assert_eq!(segments.len(), 8);
        assert!(segments.iter().all(|&(_, w)| (w - 10.0).abs() < 1e-9));
        assert_eq!(segments[0].0, 0.0);
        let (last_x, last_w) = segments[7];
        assert!(
            (last_x + last_w - 80.0).abs() < 1e-9,
            "reaches the far edge"
        );
    }
}
