//! Powerline separators U+E0B0–U+E0B3: solid and outline triangles whose flat side lies on a
//! cell edge, so they continue the neighbouring cell's background.

use super::canvas::Canvas;
use super::SpriteCell;

/// Draws separator `c` over the whole span; outlines use the light line thickness.
pub(super) fn draw(c: char, cell: &SpriteCell, canvas: &Canvas) -> Result<(), cairo::Error> {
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
