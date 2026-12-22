//! Procedural sprites (box drawing, block elements, braille, powerline, patterned
//! underlines) rasterised into the R8 atlas at the current cell size instead of coming from
//! a font.

mod block;
mod box_drawing;
mod braille;
mod canvas;
mod powerline;
mod underline;

use crate::compat::Underline;
use crate::types::{CellMetrics, GlyphBitmap};
use canvas::Canvas;

/// Sprite glyph id of the first underline pattern: past Unicode, so never a character.
const UNDERLINE_BASE: u32 = 0x11_0000;

/// Glyph id under `FontId::SPRITE` of a one-cell `style` underline. None for `None` and
/// `Single`: a single underline is a solid quad, not a sprite.
pub fn underline_glyph(style: Underline) -> Option<u32> {
    match style {
        Underline::None | Underline::Single => None,
        _ => Some(UNDERLINE_BASE + style as u32),
    }
}

/// Bitmap of sprite glyph `glyph`: a character `is_sprite` accepts (`span` cells) or an
/// `underline_glyph` id (always one cell). None as for `rasterize_sprite`.
pub fn rasterize_glyph(glyph: u32, metrics: &CellMetrics, span: u8) -> Option<GlyphBitmap> {
    match glyph.checked_sub(UNDERLINE_BASE) {
        Some(offset) => {
            let style = [
                Underline::Double,
                Underline::Curly,
                Underline::Dotted,
                Underline::Dashed,
            ]
            .into_iter()
            .find(|&s| s as u32 == offset)?;
            underline::rasterize(style, metrics)
        }
        None => char::from_u32(glyph).and_then(|c| rasterize_sprite(c, metrics, span)),
    }
}

/// Largest sprite side in device px: the R8 atlas cap, so no atlas could hold a larger one.
const MAX_SIDE: u32 = 4096;

/// Drawing area of one sprite in device px: `span` cells wide, each side in 1..=`MAX_SIDE`.
#[derive(Debug, Clone, Copy)]
struct SpriteCell {
    width: i32,
    height: i32,
    /// Light line thickness, at least 1 px; heavy lines are twice it.
    light: i32,
}

impl SpriteCell {
    /// None for a span other than 1–2, a cell with no area, or a side over `MAX_SIDE`.
    fn new(metrics: &CellMetrics, span: u8) -> Option<Self> {
        if !(1..=2).contains(&span) {
            return None;
        }
        let width = metrics.width.checked_mul(u32::from(span))?;
        let fits = |side: u32| (1..=MAX_SIDE).contains(&side);
        if !fits(width) || !fits(metrics.height) {
            return None;
        }
        Some(Self {
            width: i32::try_from(width).ok()?,
            height: i32::try_from(metrics.height).ok()?,
            light: i32::try_from(metrics.underline_thickness.clamp(1, MAX_SIDE)).ok()?,
        })
    }
}

/// Box drawing U+2500–257F, blocks U+2580–259F, braille U+2800–28FF, powerline U+E0B0–E0BF.
pub fn is_sprite(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259F}' | '\u{2800}'..='\u{28FF}' | '\u{E0B0}'..='\u{E0BF}')
}

/// R8 bitmap of `span` cells, line thickness from the underline thickness (whole device
/// px), overdrawn so lines join across cells. None: not a sprite, no ink, span ∉ {1, 2},
/// zero-area cell, side over 4096 px, or a Cairo failure (logged).
///
/// The bitmap is exactly `span × width` by `height` px with `left` 0 and `top` −baseline.
pub fn rasterize_sprite(c: char, metrics: &CellMetrics, span: u8) -> Option<GlyphBitmap> {
    if !is_sprite(c) {
        return None;
    }
    let cell = SpriteCell::new(metrics, span)?;
    let drawn = Canvas::new(cell.width, cell.height).and_then(|canvas| {
        draw(c, &cell, &canvas)?;
        canvas.into_bitmap(metrics.baseline)
    });
    let bitmap = drawn
        .map_err(|err| log::warn!("sprite U+{:04X} not drawn: {err}", u32::from(c)))
        .ok()?;
    bitmap.pixels.iter().any(|&p| p != 0).then_some(bitmap)
}

/// Draws sprite `c` (already checked by `is_sprite`) into `canvas`.
fn draw(c: char, cell: &SpriteCell, canvas: &Canvas) -> Result<(), cairo::Error> {
    match c {
        '\u{2500}'..='\u{257F}' => box_drawing::draw(c, cell, canvas),
        '\u{2580}'..='\u{259F}' => block::draw(c, cell, canvas),
        '\u{2800}'..='\u{28FF}' => braille::draw(c, cell, canvas),
        '\u{E0B0}'..='\u{E0BF}' => powerline::draw(c, cell, canvas),
        _ => Ok(()),
    }
}

/// Rectangle (x, y, w, h) of a block element within a `cw × ch` cell, device px.
///
/// Only the block elements that are one rectangle; None for every other character (shades,
/// ▔ and the multi-quadrant blocks included). Unsnapped: the sprite drawer rounds the edges
/// to whole pixels.
pub fn block_element_rect(c: char, cw: f64, ch: f64) -> Option<(f64, f64, f64, f64)> {
    match c {
        '█' => Some((0.0, 0.0, cw, ch)),                       // FULL BLOCK
        '▀' => Some((0.0, 0.0, cw, ch / 2.0)),                 // UPPER HALF BLOCK
        '▄' => Some((0.0, ch / 2.0, cw, ch / 2.0)),            // LOWER HALF BLOCK
        '▌' => Some((0.0, 0.0, cw / 2.0, ch)),                 // LEFT HALF BLOCK
        '▐' => Some((cw / 2.0, 0.0, cw / 2.0, ch)),            // RIGHT HALF BLOCK
        '▖' => Some((0.0, ch / 2.0, cw / 2.0, ch / 2.0)),      // LOWER LEFT QUADRANT
        '▗' => Some((cw / 2.0, ch / 2.0, cw / 2.0, ch / 2.0)), // LOWER RIGHT
        '▘' => Some((0.0, 0.0, cw / 2.0, ch / 2.0)),           // UPPER LEFT QUADRANT
        '▝' => Some((cw / 2.0, 0.0, cw / 2.0, ch / 2.0)),      // UPPER RIGHT
        // Eighth blocks (vertical)
        '▁' => Some((0.0, ch * 7.0 / 8.0, cw, ch / 8.0)),
        '▂' => Some((0.0, ch * 3.0 / 4.0, cw, ch / 4.0)),
        '▃' => Some((0.0, ch * 5.0 / 8.0, cw, ch * 3.0 / 8.0)),
        '▅' => Some((0.0, ch * 3.0 / 8.0, cw, ch * 5.0 / 8.0)),
        '▆' => Some((0.0, ch / 4.0, cw, ch * 3.0 / 4.0)),
        '▇' => Some((0.0, ch / 8.0, cw, ch * 7.0 / 8.0)),
        // Eighth blocks (horizontal)
        '▉' => Some((0.0, 0.0, cw * 7.0 / 8.0, ch)),
        '▊' => Some((0.0, 0.0, cw * 3.0 / 4.0, ch)),
        '▋' => Some((0.0, 0.0, cw * 5.0 / 8.0, ch)),
        '▍' => Some((0.0, 0.0, cw * 3.0 / 8.0, ch)),
        '▎' => Some((0.0, 0.0, cw / 4.0, ch)),
        '▏' => Some((0.0, 0.0, cw / 8.0, ch)),
        '▕' => Some((cw * 7.0 / 8.0, 0.0, cw / 8.0, ch)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::is_sprite;

    #[test]
    fn sprite_ranges_and_their_edges() {
        for c in [
            '\u{2500}', '\u{257F}', '\u{2580}', '\u{259F}', '\u{2800}', '\u{28FF}', '\u{E0B0}',
            '\u{E0B3}', '\u{E0B4}', '\u{E0B7}', '\u{E0BF}',
        ] {
            assert!(is_sprite(c), "U+{:04X}", u32::from(c));
        }
        for c in [
            '\u{24FF}', '\u{25A0}', '\u{27FF}', '\u{2900}', '\u{E0AF}', '\u{E0C0}', 'a', ' ', '中',
        ] {
            assert!(!is_sprite(c), "U+{:04X}", u32::from(c));
        }
    }
}
