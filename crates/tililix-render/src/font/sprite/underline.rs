//! Patterned underlines (double, curly, dotted, dashed), one cell wide, ported from Ghostty's
//! `font/sprite/draw/special.zig`. Each pattern starts and ends the same way at both cell
//! edges, so equal sprites side by side join into one line.
//!
//! As in Ghostty the canvas reaches a quarter cell below the cell, so a wave or a double line
//! under a low underline position is not cut off; it overlaps the next row there.

use crate::compat::Underline;

use super::canvas::{Canvas, FULL};
use crate::types::{CellMetrics, GlyphBitmap};

/// R8 bitmap of a one-cell `style` underline, top row = cell top. None for `None` and
/// `Single` (drawn as a solid quad), a zero-area cell, no ink, or a Cairo failure (logged).
pub(super) fn rasterize(style: Underline, metrics: &CellMetrics) -> Option<GlyphBitmap> {
    if matches!(style, Underline::None | Underline::Single) {
        return None;
    }
    let width = i32::try_from(metrics.width).ok()?;
    let height = i32::try_from(metrics.height).ok()?;
    if !(1..=super::MAX_SIDE as i32).contains(&width)
        || !(1..=super::MAX_SIDE as i32).contains(&height)
    {
        return None;
    }
    let geometry = Geometry {
        width,
        height,
        padding: height / 4,
        position: i32::try_from(metrics.underline_position).unwrap_or(height),
        thickness: i32::try_from(metrics.underline_thickness)
            .unwrap_or(1)
            .clamp(1, height),
    };
    let drawn = Canvas::new(width, height + geometry.padding).and_then(|canvas| {
        match style {
            Underline::Double => geometry.double(&canvas)?,
            Underline::Curly => geometry.curly(&canvas)?,
            Underline::Dotted => geometry.dotted(&canvas)?,
            Underline::Dashed => geometry.dashed(&canvas)?,
            Underline::None | Underline::Single => {}
        }
        canvas.into_bitmap(metrics.baseline)
    });
    let bitmap = drawn
        .map_err(|err| log::warn!("{style:?} underline not drawn: {err}"))
        .ok()?;
    bitmap.pixels.iter().any(|&p| p != 0).then_some(bitmap)
}

/// One cell's underline geometry in device px, y down from the cell top.
struct Geometry {
    width: i32,
    height: i32,
    /// Rows of canvas below the cell (a quarter cell, as in Ghostty).
    padding: i32,
    /// Top of the single underline.
    position: i32,
    /// At least 1.
    thickness: i32,
}

impl Geometry {
    /// Lowest canvas row a band `extent` px tall may start on.
    fn lowest(&self, extent: i32) -> i32 {
        (self.height + self.padding - extent).max(0)
    }

    /// Two lines one thickness above and below the single underline's band, leaving that
    /// band empty (`underline_double`).
    fn double(&self, canvas: &Canvas) -> Result<(), cairo::Error> {
        let t = self.thickness;
        let y = self.position.min(self.lowest(2 * t));
        for top in [(y - t).max(0), y + t] {
            canvas.fill_box(0, top, self.width, top + t, FULL)?;
        }
        Ok(())
    }

    /// Dashes one third of the cell plus a pixel wide, starting at the left edge
    /// (`underline_dashed`).
    fn dashed(&self, canvas: &Canvas) -> Result<(), cairo::Error> {
        let t = self.thickness;
        let y = self.position.min(self.lowest(t));
        let dash = self.width / 3 + 1;
        let count = self.width / dash + 1;
        for i in (0..count).step_by(2) {
            let x = i * dash;
            canvas.fill_box(x, y, (x + dash).min(self.width), y + t, FULL)?;
        }
        Ok(())
    }

    /// Round dots √2 × thickness wide, centred on the underline band, each centred in an
    /// equal share of the cell; about one diameter apart and at least one per cell
    /// (`underline_dotted`).
    fn dotted(&self, canvas: &Canvas) -> Result<(), cairo::Error> {
        let (w, t) = (f64::from(self.width), f64::from(self.thickness));
        let radius = std::f64::consts::FRAC_1_SQRT_2 * t;
        let y = (f64::from(self.position) + 0.5 * t)
            .min(f64::from(self.height + self.padding) - radius.ceil());
        let count = (w / (4.0 * radius))
            .ceil()
            .min((w / (3.0 * radius)).floor())
            .min((w / (2.0 * radius + 1.0)).floor())
            .max(1.0);
        let step = w / count;
        canvas.fill_path(|ctx| {
            let mut x = step / 2.0;
            for _ in 0..count as u32 {
                ctx.new_sub_path();
                ctx.arc(x, y, radius, 0.0, std::f64::consts::TAU);
                ctx.close_path();
                x += step;
            }
        })
    }

    /// One wave per cell, low at both edges and high in the middle, `width / π` px tall,
    /// stroked one thickness wide (`underline_curly`). Its tangent is flat at the edges, so
    /// the clip there joins neighbouring cells without a seam.
    fn curly(&self, canvas: &Canvas) -> Result<(), cairo::Error> {
        let (w, t) = (f64::from(self.width), f64::from(self.thickness));
        let amplitude = w / std::f64::consts::PI;
        let top = f64::from(self.position)
            .min(f64::from(self.height + self.padding) - amplitude - t)
            .max(0.0);
        let bottom = top + amplitude;
        // Ghostty's curvature: control points 0.4 of a half wave in from each end.
        let r = 0.4;
        let center = 0.5 * w;
        canvas.stroke(t, |ctx| {
            ctx.move_to(0.0, bottom);
            ctx.curve_to(center * r, bottom, center - center * r, top, center, top);
            ctx.curve_to(center + center * r, top, w - center * r, bottom, w, bottom);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: CellMetrics = CellMetrics {
        width: 10,
        height: 20,
        baseline: 16,
        underline_position: 17,
        underline_thickness: 1,
        strikethrough_position: 10,
        strikethrough_thickness: 1,
    };

    fn bitmap(style: Underline) -> GlyphBitmap {
        rasterize(style, &M).expect("ink")
    }

    /// Rows of `b` with any ink.
    fn inked_rows(b: &GlyphBitmap) -> Vec<u32> {
        (0..b.height)
            .filter(|&y| (0..b.width).any(|x| b.pixels[(y * b.width + x) as usize] != 0))
            .collect()
    }

    fn column(b: &GlyphBitmap, x: u32) -> Vec<u8> {
        (0..b.height)
            .map(|y| b.pixels[(y * b.width + x) as usize])
            .collect()
    }

    #[test]
    fn none_and_single_are_not_sprites() {
        assert!(rasterize(Underline::None, &M).is_none());
        assert!(rasterize(Underline::Single, &M).is_none());
    }

    #[test]
    fn sprites_are_one_cell_wide_and_a_quarter_cell_taller() {
        for style in [
            Underline::Double,
            Underline::Curly,
            Underline::Dotted,
            Underline::Dashed,
        ] {
            let b = bitmap(style);
            assert_eq!(
                (b.width, b.height, b.left, b.top),
                (10, 25, 0, -16),
                "{style:?}"
            );
        }
    }

    #[test]
    fn double_leaves_the_single_band_empty_between_two_lines() {
        assert_eq!(inked_rows(&bitmap(Underline::Double)), vec![16, 18]);
    }

    #[test]
    fn dashed_draws_a_dash_a_gap_and_a_dash() {
        let b = bitmap(Underline::Dashed);
        let row: Vec<bool> = (0..10)
            .map(|x| b.pixels[(17 * 10 + x) as usize] != 0)
            .collect();
        // dash = 10 / 3 + 1 = 4: [0, 4) on, [4, 8) off, [8, 10) on.
        let expected: Vec<bool> = (0..10).map(|x| !(4..8).contains(&x)).collect();
        assert_eq!(row, expected);
    }

    #[test]
    fn dots_are_separated_by_gaps() {
        let b = bitmap(Underline::Dotted);
        let lit: Vec<bool> = (0..10)
            .map(|x| column(&b, x).iter().any(|&p| p > 0))
            .collect();
        // r ≈ 0.71: min(ceil(3.5), floor(4.7), floor(4.1)) = 4 dots, centred 1.25 + 2.5 k.
        assert!(lit[1] && lit[3] && lit[6] && lit[8], "{lit:?}");
        assert!(lit.iter().any(|&on| !on), "gaps between dots: {lit:?}");
    }

    #[test]
    fn curly_rises_in_the_middle_and_meets_itself_at_the_edges() {
        let b = bitmap(Underline::Curly);
        let ink_top = |x| column(&b, x).iter().position(|&p| p > 64);
        let (edge, middle) = (ink_top(0).expect("edge ink"), ink_top(5).expect("mid ink"));
        assert!(middle + 2 <= edge, "middle {middle} above edge {edge}");
        assert_eq!(
            ink_top(0),
            ink_top(9),
            "left and right edges meet at one height"
        );
    }
}
