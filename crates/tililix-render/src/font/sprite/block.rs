//! Block elements U+2580–U+259F: rectangles snapped to whole px (Ghostty's edge rounding),
//! the three shades, ▔ and the multi-quadrant blocks.

use super::canvas::{Canvas, FULL};
use super::{block_element_rect, SpriteCell};

/// Coverage of ░ ▒ ▓.
const SHADES: [u8; 3] = [0x40, 0x80, 0xC0];

/// Px of a leading (left or top) edge at `pos` along `size`. It is rounded from the far edge,
/// so complementary pieces (▌ ▐, ▀ ▄) get the same size and together cover the cell.
fn lead_edge(pos: f64, size: i32) -> i32 {
    let s = f64::from(size);
    (s - (s - pos).round()) as i32
}

/// Px of a trailing (right or bottom) edge at `pos`.
fn trail_edge(pos: f64) -> i32 {
    pos.round() as i32
}

/// Draws block element `c` over the whole span.
pub(super) fn draw(c: char, cell: &SpriteCell, canvas: &Canvas) -> Result<(), cairo::Error> {
    let (w, h) = (cell.width, cell.height);
    if let Some((x, y, rw, rh)) = block_element_rect(c, f64::from(w), f64::from(h)) {
        let (x0, y0) = (lead_edge(x, w), lead_edge(y, h));
        return canvas.fill_box(x0, y0, trail_edge(x + rw), trail_edge(y + rh), FULL);
    }
    match c {
        '░' => canvas.fill_box(0, 0, w, h, SHADES[0]),
        '▒' => canvas.fill_box(0, 0, w, h, SHADES[1]),
        '▓' => canvas.fill_box(0, 0, w, h, SHADES[2]),
        '▔' => canvas.fill_box(0, 0, w, trail_edge(f64::from(h) / 8.0), FULL),
        '▙' => quadrants(cell, canvas, [true, false, true, true]),
        '▚' => quadrants(cell, canvas, [true, false, false, true]),
        '▛' => quadrants(cell, canvas, [true, true, true, false]),
        '▜' => quadrants(cell, canvas, [true, true, false, true]),
        '▞' => quadrants(cell, canvas, [false, true, true, false]),
        '▟' => quadrants(cell, canvas, [false, true, true, true]),
        _ => Ok(()),
    }
}

/// Fills the quadrants set in `[top-left, top-right, bottom-left, bottom-right]`, split at the
/// middle like ▌ ▐ and ▀ ▄.
fn quadrants(
    cell: &SpriteCell,
    canvas: &Canvas,
    [tl, tr, bl, br]: [bool; 4],
) -> Result<(), cairo::Error> {
    let (w, h) = (cell.width, cell.height);
    let (left_end, right_start) = (
        trail_edge(f64::from(w) / 2.0),
        lead_edge(f64::from(w) / 2.0, w),
    );
    let (top_end, bottom_start) = (
        trail_edge(f64::from(h) / 2.0),
        lead_edge(f64::from(h) / 2.0, h),
    );
    if tl {
        canvas.fill_box(0, 0, left_end, top_end, FULL)?;
    }
    if tr {
        canvas.fill_box(right_start, 0, w, top_end, FULL)?;
    }
    if bl {
        canvas.fill_box(0, bottom_start, left_end, h, FULL)?;
    }
    if br {
        canvas.fill_box(right_start, bottom_start, w, h, FULL)?;
    }
    Ok(())
}
