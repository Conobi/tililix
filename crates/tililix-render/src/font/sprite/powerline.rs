//! Powerline separators U+E0B0–U+E0BF, drawn to the full cell height: triangles (E0B0–E0B3),
//! rounded caps (E0B4–E0B7), corner triangles (E0B8, E0BA, E0BC, E0BE) and the slants between
//! them (E0B9, E0BB, E0BD, E0BF). Every solid shape has a flat side on a cell edge, so it
//! continues the neighbouring cell's background.

use std::f64::consts::{FRAC_PI_2, PI};

use super::box_drawing;
use super::canvas::Canvas;
use super::SpriteCell;

/// Draws separator `c` over the whole span; outlines use the light line thickness.
pub(super) fn draw(c: char, cell: &SpriteCell, canvas: &Canvas) -> Result<(), cairo::Error> {
    match c {
        '\u{E0B0}'..='\u{E0B3}' => triangle(c, cell, canvas),
        '\u{E0B4}'..='\u{E0B7}' => rounded(c, cell, canvas),
        '\u{E0B8}'..='\u{E0BF}' => slant(c, cell, canvas),
        _ => Ok(()),
    }
}

/// E0B0–E0B3: a solid or outline triangle pointing away from its flat side.
fn triangle(c: char, cell: &SpriteCell, canvas: &Canvas) -> Result<(), cairo::Error> {
    let (w, h) = (f64::from(cell.width), f64::from(cell.height));
    // Right-pointing glyphs have their flat side on the left edge.
    let (flat, tip) = match c {
        '\u{E0B0}' | '\u{E0B1}' => (0.0, w),
        _ => (w, 0.0),
    };
    match c {
        '\u{E0B0}' | '\u{E0B2}' => canvas.fill_polygon(&[(flat, 0.0), (tip, h / 2.0), (flat, h)]),
        '\u{E0B1}' | '\u{E0B3}' => canvas.stroke(f64::from(cell.light), |ctx| {
            ctx.move_to(flat, 0.0);
            ctx.line_to(tip, h / 2.0);
            ctx.line_to(flat, h);
        }),
        _ => Ok(()),
    }
}

/// E0B4–E0B7: a solid (E0B4, E0B6) or outline (E0B5, E0B7) rounded cap; E0B4 and E0B5 have
/// their flat side on the left.
fn rounded(c: char, cell: &SpriteCell, canvas: &Canvas) -> Result<(), cairo::Error> {
    let (w, h) = (f64::from(cell.width), f64::from(cell.height));
    let light = f64::from(cell.light);
    let mirror = matches!(c, '\u{E0B6}' | '\u{E0B7}');
    match c {
        '\u{E0B4}' | '\u{E0B6}' => canvas.fill_path(|ctx| cap_path(ctx, w, h, 0.0, mirror)),
        _ => canvas.stroke(light, |ctx| cap_path(ctx, w, h, light / 2.0, mirror)),
    }
}

/// The cap Ghostty draws: from the top of the flat edge a quarter circle of radius
/// r = min(w, h / 2) to the far side, straight down, and a quarter circle back to the bottom
/// of the flat edge. `inset` pulls the curve that far inside (half an outline's width, so the
/// stroke stays in the cell); `mirror` puts the flat edge on the right.
fn cap_path(ctx: &cairo::Context, w: f64, h: f64, inset: f64, mirror: bool) {
    let r = w.min(h / 2.0);
    let ri = (r - inset).max(0.0);
    if mirror {
        ctx.arc_negative(w, r, ri, -FRAC_PI_2, -PI);
        ctx.line_to(w - ri, h - r);
        ctx.arc_negative(w, h - r, ri, PI, FRAC_PI_2);
    } else {
        ctx.arc(0.0, r, ri, -FRAC_PI_2, 0.0);
        ctx.line_to(ri, h - r);
        ctx.arc(0.0, h - r, ri, 0.0, FRAC_PI_2);
    }
}

/// E0B8–E0BF: solid triangles filling the cell on one side of a corner-to-corner diagonal, and
/// the light diagonals between them, which are the box-drawing ╲ and ╱ so they join those.
fn slant(c: char, cell: &SpriteCell, canvas: &Canvas) -> Result<(), cairo::Error> {
    let (w, h) = (f64::from(cell.width), f64::from(cell.height));
    match c {
        '\u{E0B8}' => canvas.fill_polygon(&[(0.0, 0.0), (w, h), (0.0, h)]),
        '\u{E0BA}' => canvas.fill_polygon(&[(w, 0.0), (w, h), (0.0, h)]),
        '\u{E0BC}' => canvas.fill_polygon(&[(0.0, 0.0), (w, 0.0), (0.0, h)]),
        '\u{E0BE}' => canvas.fill_polygon(&[(0.0, 0.0), (w, 0.0), (w, h)]),
        '\u{E0B9}' | '\u{E0BF}' => box_drawing::draw('╲', cell, canvas),
        '\u{E0BB}' | '\u{E0BD}' => box_drawing::draw('╱', cell, canvas),
        _ => Ok(()),
    }
}
