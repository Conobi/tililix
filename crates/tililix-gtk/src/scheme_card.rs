//! A swatch card for a color scheme, rendered with Cairo.
//!
//! Each card shows the scheme's background color as a fill, the name
//! in the foreground color, and 6 palette dots along the bottom.

use cairo::Context as CairoContext;
use gtk4::prelude::*;
use tililix_core::color_scheme::ColorScheme;
use tililix_core::config::HexColor;

/// Fixed height for scheme cards in the flow box.
pub const CARD_HEIGHT: i32 = 70;

/// Builds a `GtkDrawingArea` that renders a color scheme swatch card.
///
/// The card fills its allocation with the scheme's background, renders
/// the scheme name in the foreground color, and draws 6 palette dots
/// along the bottom edge. If `selected` is true, a 2px accent border
/// is drawn around the card.
pub fn build_scheme_card(scheme: &ColorScheme, selected: bool) -> gtk4::DrawingArea {
    let area = gtk4::DrawingArea::new();
    area.set_content_height(CARD_HEIGHT);
    area.set_hexpand(true);

    let bg = scheme.background;
    let fg = scheme.foreground;
    let dots: Vec<HexColor> = scheme.palette[1..7].to_vec();
    let name = scheme.name.clone();
    let is_selected = selected;

    area.set_draw_func(move |_area, cr, width, height| {
        draw_card(cr, width, height, &bg, &fg, &dots, &name, is_selected);
    });

    area.set_tooltip_text(Some(&scheme.name));
    area
}

/// Renders a scheme swatch card onto the given Cairo context.
#[allow(clippy::too_many_arguments)]
fn draw_card(
    cr: &CairoContext,
    width: i32,
    height: i32,
    bg: &HexColor,
    fg: &HexColor,
    dots: &[HexColor],
    name: &str,
    selected: bool,
) {
    let w = width as f64;
    let h = height as f64;

    // Background fill
    let (br, bg_g, bb) = bg.to_f64();
    cr.set_source_rgb(br, bg_g, bb);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    // Scheme name (Pango layout)
    let (fr, fg_g, fb) = fg.to_f64();
    cr.set_source_rgb(fr, fg_g, fb);
    let layout = pangocairo::functions::create_layout(cr);
    let font_desc = pango::FontDescription::from_string("Sans 9");
    layout.set_font_description(Some(&font_desc));
    layout.set_text(name);
    layout.set_width((w as i32 - 16) * pango::SCALE);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    cr.move_to(8.0, h - 28.0);
    pangocairo::functions::show_layout(cr, &layout);

    // Palette dots (6 circles along the bottom)
    let dot_radius = 5.0;
    let dot_y = h - 10.0;
    let dot_count = dots.len().min(6);
    let dot_spacing = if dot_count > 1 {
        ((w - 16.0) - dot_radius * 2.0 * dot_count as f64) / (dot_count as f64 - 1.0)
    } else {
        0.0
    };

    for (i, color) in dots.iter().take(6).enumerate() {
        let (dr, dg, db) = color.to_f64();
        cr.set_source_rgb(dr, dg, db);
        let x = 8.0 + dot_radius + i as f64 * (dot_radius * 2.0 + dot_spacing);
        cr.arc(x, dot_y, dot_radius, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }

    // Selection indicator (2px accent border)
    if selected {
        cr.set_source_rgb(0.32, 0.55, 0.89);
        cr.set_line_width(2.0);
        cr.rectangle(1.0, 1.0, w - 2.0, h - 2.0);
        let _ = cr.stroke();
    }
}
