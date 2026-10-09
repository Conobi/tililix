//! Braille patterns U+2800–U+28FF: Ghostty's 2 × 4 square dots, with size, spacing and margins
//! taken from the cell in whole px.

use super::canvas::{Canvas, FULL};
use super::SpriteCell;

/// (column, row) of each pattern bit, in Unicode dot order.
const DOTS: [(usize, usize); 8] = [
    (0, 0),
    (0, 1),
    (0, 2),
    (1, 0),
    (1, 1),
    (1, 2),
    (0, 3),
    (1, 3),
];

/// Draws braille pattern `c`. Spare px go, in Ghostty's order, to a non-zero dot, non-zero
/// margins, wider spacing, wider margins, then a bigger dot.
pub(super) fn draw(c: char, cell: &SpriteCell, canvas: &Canvas) -> Result<(), cairo::Error> {
    let (width, height) = (cell.width, cell.height);
    let mut w = (width / 4).min(height / 8);
    let mut x_spacing = width / 4;
    let mut y_spacing = height / 8;
    let mut x_margin = x_spacing / 2;
    let mut y_margin = y_spacing / 2;
    let mut x_left = width - 2 * x_margin - x_spacing - 2 * w;
    let mut y_left = height - 2 * y_margin - 3 * y_spacing - 4 * w;
    if x_left >= 2 && y_left >= 4 && w == 0 {
        w += 1;
        x_left -= 2;
        y_left -= 4;
    }
    if x_left >= 2 && x_margin == 0 {
        x_margin = 1;
        x_left -= 2;
    }
    if y_left >= 2 && y_margin == 0 {
        y_margin = 1;
        y_left -= 2;
    }
    if x_left >= 1 {
        x_spacing += 1;
        x_left -= 1;
    }
    if y_left >= 3 {
        y_spacing += 1;
        y_left -= 3;
    }
    if x_left >= 2 {
        x_margin += 1;
        x_left -= 2;
    }
    if y_left >= 2 {
        y_margin += 1;
        y_left -= 2;
    }
    if x_left >= 2 && y_left >= 4 {
        w += 1;
    }
    let xs = [x_margin, x_margin + w + x_spacing];
    let step = w + y_spacing;
    let ys = [
        y_margin,
        y_margin + step,
        y_margin + 2 * step,
        y_margin + 3 * step,
    ];
    let bits = u32::from(c).saturating_sub(0x2800);
    for (bit, &(col, row)) in DOTS.iter().enumerate() {
        if bits & (1 << bit) != 0 {
            canvas.fill_box(xs[col], ys[row], xs[col] + w, ys[row] + w, FULL)?;
        }
    }
    Ok(())
}
