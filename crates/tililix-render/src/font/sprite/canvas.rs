//! Cairo A8 surface of one sprite, clipped to the sprite's cells.

use crate::types::{AtlasFormat, GlyphBitmap};

/// Full coverage.
pub(super) const FULL: u8 = 0xFF;

/// One sprite's coverage surface: exactly its cells, in device px. Anything drawn past an
/// edge is clipped there, so a stroke that overshoots reaches the edge at full width.
pub(super) struct Canvas {
    surface: cairo::ImageSurface,
    ctx: cairo::Context,
}

impl Canvas {
    /// Blank (zero-coverage) surface; `width` and `height` are > 0.
    pub(super) fn new(width: i32, height: i32) -> Result<Self, cairo::Error> {
        let surface = cairo::ImageSurface::create(cairo::Format::A8, width, height)?;
        let ctx = cairo::Context::new(&surface)?;
        ctx.set_antialias(cairo::Antialias::Gray);
        Ok(Self { surface, ctx })
    }

    /// Sets [x0, x1) × [y0, y1) to coverage `alpha`, replacing what is there. Whole-px edges,
    /// so the result is exact; an empty or inverted box draws nothing.
    pub(super) fn fill_box(
        &self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        alpha: u8,
    ) -> Result<(), cairo::Error> {
        if x1 <= x0 || y1 <= y0 {
            return Ok(());
        }
        self.ctx.set_operator(cairo::Operator::Source);
        self.ctx
            .set_source_rgba(0.0, 0.0, 0.0, f64::from(alpha) / 255.0);
        self.ctx.new_path();
        self.ctx.rectangle(
            f64::from(x0),
            f64::from(y0),
            f64::from(x1 - x0),
            f64::from(y1 - y0),
        );
        self.ctx.fill()
    }

    /// Coverage without Cairo's row padding (stride = width), `left` 0 and `top` −baseline,
    /// so the bitmap's top row is the cell's top row.
    pub(super) fn into_bitmap(self, baseline: u32) -> Result<GlyphBitmap, cairo::Error> {
        let Self { surface, ctx } = self;
        drop(ctx);
        let width = usize::try_from(surface.width()).map_err(|_| cairo::Error::InvalidSize)?;
        let height = usize::try_from(surface.height()).map_err(|_| cairo::Error::InvalidSize)?;
        let stride = usize::try_from(surface.stride()).map_err(|_| cairo::Error::InvalidStride)?;
        let mut pixels = Vec::with_capacity(width * height);
        surface
            .with_data(|data| {
                for row in data.chunks(stride).take(height) {
                    pixels.extend_from_slice(&row[..width]);
                }
            })
            .map_err(|err| match err {
                cairo::BorrowError::Cairo(err) => err,
                cairo::BorrowError::NonExclusive => cairo::Error::SurfaceFinished,
            })?;
        Ok(GlyphBitmap {
            format: AtlasFormat::R8,
            width: u32::try_from(width).map_err(|_| cairo::Error::InvalidSize)?,
            height: u32::try_from(height).map_err(|_| cairo::Error::InvalidSize)?,
            left: 0,
            top: -i32::try_from(baseline).map_err(|_| cairo::Error::InvalidSize)?,
            pixels,
        })
    }

    /// Strokes the path `build` makes, `width` px wide with butt caps and miter joins, at full
    /// coverage over what is there; antialiased.
    pub(super) fn stroke(
        &self,
        width: f64,
        build: impl FnOnce(&cairo::Context),
    ) -> Result<(), cairo::Error> {
        self.ctx.set_operator(cairo::Operator::Over);
        self.ctx.set_source_rgba(0.0, 0.0, 0.0, 1.0);
        self.ctx.new_path();
        build(&self.ctx);
        self.ctx.set_line_width(width);
        self.ctx.set_line_cap(cairo::LineCap::Butt);
        self.ctx.set_line_join(cairo::LineJoin::Miter);
        self.ctx.stroke()
    }

    /// Fills the path `build` makes (non-zero winding) at full coverage over what is there;
    /// antialiased.
    pub(super) fn fill_path(
        &self,
        build: impl FnOnce(&cairo::Context),
    ) -> Result<(), cairo::Error> {
        self.ctx.set_operator(cairo::Operator::Over);
        self.ctx.set_source_rgba(0.0, 0.0, 0.0, 1.0);
        self.ctx.new_path();
        build(&self.ctx);
        self.ctx.fill()
    }

    /// Fills the closed polygon through `points` (device px) at full coverage over what is
    /// there; antialiased.
    pub(super) fn fill_polygon(&self, points: &[(f64, f64)]) -> Result<(), cairo::Error> {
        self.ctx.set_operator(cairo::Operator::Over);
        self.ctx.set_source_rgba(0.0, 0.0, 0.0, 1.0);
        self.ctx.new_path();
        for &(x, y) in points {
            self.ctx.line_to(x, y);
        }
        self.ctx.close_path();
        self.ctx.fill()
    }
}
