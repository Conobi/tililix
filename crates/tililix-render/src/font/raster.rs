//! Glyph rasteriser: one Pango glyph drawn by Cairo into an R8 coverage or premultiplied RGBA
//! bitmap at a whole-pixel origin. No FFI; the colour decision comes from the key's flags.

use pango::prelude::*;

use crate::types::{AtlasFormat, CellMetrics, GlyphBitmap, GlyphFlags, GlyphKey};

/// Transparent border around the ink, device px.
pub(crate) const PAD: f64 = 1.0;
/// Share of a cell left empty on each side of a colour glyph (Ghostty's emoji padding).
const COVER_SIDE_PAD: f64 = 0.025;

/// Ink rectangle in device px; `x`, `y` = top-left relative to the pen, y down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Ink {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) w: f64,
    pub(crate) h: f64,
}

/// Bitmap size, its position relative to the pen, and how the glyph is drawn into it: after a
/// translation by the pad, the glyph origin goes to `origin`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frame {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) origin: (f64, f64),
}

/// Text glyphs: the ink box snapped outwards to whole pixels, plus the pad. None over `cap`.
pub(crate) fn natural_frame(ink: Ink, cap: u32) -> Option<Frame> {
    let (x0, y0) = (ink.x.floor(), ink.y.floor());
    let (x1, y1) = ((ink.x + ink.w).ceil(), (ink.y + ink.h).ceil());
    let (width, height) = bitmap_size(x1 - x0, y1 - y0, cap)?;
    Some(Frame {
        width,
        height,
        left: (x0 - PAD) as i32,
        top: (y0 - PAD) as i32,
        origin: (-x0, -y0),
    })
}

/// Colour glyphs: the scale that fits the ink, aspect kept, inside `span` cells minus the side
/// pads and inside the cell height.
pub(crate) fn cover_scale(ink: Ink, metrics: &CellMetrics, span: u32) -> f64 {
    let (target_w, target_h) = cover_target(metrics, span);
    (target_w / ink.w).min(target_h / ink.h)
}

/// (width, height) px a colour glyph's ink fills: `span` cells minus the side pads, by the
/// cell height.
fn cover_target(metrics: &CellMetrics, span: u32) -> (f64, f64) {
    let (cw, ch) = (f64::from(metrics.width), f64::from(metrics.height));
    (f64::from(span) * cw - 2.0 * COVER_SIDE_PAD * cw, ch)
}

/// (left, top) of a padded bitmap whose drawn ink is `w × h` px, centred in `span` cells and
/// in the cell height, relative to the pen on the baseline.
pub(crate) fn cover_origin(w: u32, h: u32, metrics: &CellMetrics, span: u32) -> (i32, i32) {
    let box_w = f64::from(span) * f64::from(metrics.width);
    let ox = ((box_w - f64::from(w)) / 2.0).round();
    let oy = ((f64::from(metrics.height) - f64::from(h)) / 2.0).round();
    (
        (ox - PAD) as i32,
        (oy - f64::from(metrics.baseline) - PAD) as i32,
    )
}

/// Where a fitted glyph's ink goes, device px from its cell's top-left corner (y down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Target {
    pub(crate) x: f64,
    pub(crate) top: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

/// The padded frame holding `target` on whole pixels, `left`/`top` in cell px, and the
/// per-axis scale mapping the ink box onto it. The origin puts the scaled ink's top-left at
/// the target's sub-pixel offset. None when non-finite or over `cap`.
fn fitted_frame(ink: Ink, target: Target, cap: u32) -> Option<(Frame, (f64, f64))> {
    let (x0, y0) = (target.x.floor(), target.top.floor());
    let (x1, y1) = (
        (target.x + target.width).ceil(),
        (target.top + target.height).ceil(),
    );
    let (width, height) = bitmap_size(x1 - x0, y1 - y0, cap)?;
    let scale = (target.width / ink.w, target.height / ink.h);
    let origin = (
        -ink.x + (target.x - x0) / scale.0,
        -ink.y + (target.top - y0) / scale.1,
    );
    Some((
        Frame {
            width,
            height,
            left: (x0 - PAD) as i32,
            top: (y0 - PAD) as i32,
            origin,
        },
        scale,
    ))
}

/// Margin around a scaled drawing, px. Cairo hints the glyph at the scaled size, so its ink
/// can leave the box predicted from the unscaled extents; the margin keeps it on the surface.
fn scratch_margin(w: f64, h: f64) -> f64 {
    (w.max(h) / 8.0).ceil() + 2.0
}

/// (x0, y0, x1, y1), end-exclusive, of the pixels with non-zero alpha in a `width`-px-wide
/// RGBA buffer; None when nothing was drawn.
pub(crate) fn ink_bounds(
    rgba: &[u8],
    width: usize,
    height: usize,
) -> Option<(usize, usize, usize, usize)> {
    let mut bounds: Option<(usize, usize, usize, usize)> = None;
    for (i, p) in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .take(width * height)
    {
        if p[3] == 0 {
            continue;
        }
        let (x, y) = (i % width, i / width);
        bounds = Some(match bounds {
            None => (x, y, x + 1, y + 1),
            Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)),
        });
    }
    bounds
}

/// The `bounds` region of a `width`-px-wide RGBA buffer inside a transparent 1 px border:
/// (pixels, padded width, padded height).
pub(crate) fn pad_crop(
    rgba: &[u8],
    width: usize,
    (x0, y0, x1, y1): (usize, usize, usize, usize),
) -> (Vec<u8>, usize, usize) {
    let pad = PAD as usize;
    let (w, h) = (x1 - x0 + 2 * pad, y1 - y0 + 2 * pad);
    let mut out = vec![0; w * h * 4];
    for y in y0..y1 {
        let src = (y * width + x0) * 4..(y * width + x1) * 4;
        let dst = ((y - y0 + pad) * w + pad) * 4;
        if let Some(row) = rgba.get(src) {
            out[dst..dst + row.len()].copy_from_slice(row);
        }
    }
    (out, w, h)
}

/// Padded bitmap size of a `w × h` px drawing; None when non-finite, empty or over `cap`.
fn bitmap_size(w: f64, h: f64, cap: u32) -> Option<(u32, u32)> {
    let (w, h) = (w.ceil() + 2.0 * PAD, h.ceil() + 2.0 * PAD);
    let fits = |v: f64| v.is_finite() && v >= 1.0 && v <= f64::from(cap);
    (fits(w) && fits(h)).then_some((w as u32, h as u32))
}

/// Ink extents + 1 px pad at a whole-pixel origin. COLOR keys go through an ARGB32 surface and
/// are cover-fitted to 1 cell, or 2 with WIDE, with Ghostty's 2.5 % side pad, then cropped to
/// the ink drawn at that size; a colour raster whose pixels are all gray-white comes back as R8.
/// FIT keys are drawn here at their natural size; `FontSystem::glyph` sends them to
/// `fit::rasterize`, which needs the regular face. None: no ink, or larger than `cap` px.
pub fn rasterize(
    font: &pango::Font,
    key: GlyphKey,
    metrics: &CellMetrics,
    cap: u32,
) -> Option<GlyphBitmap> {
    let (ink, _) = font.glyph_extents(key.glyph);
    let scale = f64::from(pango::SCALE);
    let ink = Ink {
        x: f64::from(ink.x()) / scale,
        y: f64::from(ink.y()) / scale,
        w: f64::from(ink.width()) / scale,
        h: f64::from(ink.height()) / scale,
    };
    if !(ink.w > 0.0 && ink.h > 0.0) {
        return None;
    }
    if key.flags.contains(GlyphFlags::COLOR) {
        let span = if key.flags.contains(GlyphFlags::WIDE) {
            2
        } else {
            1
        };
        return rasterize_cover(font, key.glyph, ink, metrics, span, cap);
    }
    let frame = natural_frame(ink, cap)?;
    let surface = cairo::ImageSurface::create(
        cairo::Format::A8,
        i32::try_from(frame.width).ok()?,
        i32::try_from(frame.height).ok()?,
    )
    .ok()?;
    draw_logged(&surface, font, key.glyph, PAD, (1.0, 1.0), frame.origin)?;
    let (w, h) = (frame.width as usize, frame.height as usize);
    let stride = usize::try_from(surface.stride()).ok()?;
    let mut pixels = Vec::new();
    surface
        .with_data(|data| pixels = a8_rows(data, stride, w, h))
        .ok()?;
    Some(GlyphBitmap {
        format: AtlasFormat::R8,
        width: frame.width,
        height: frame.height,
        left: frame.left,
        top: frame.top,
        pixels,
    })
}

/// Colour path: draws the scaled glyph and crops it to the ink actually drawn (hinting at the
/// scaled size may move or shrink it, and colour images carry their own transparent border),
/// rescales once so that drawn ink fills the cover box, then pads it and centres it in `span`
/// cells. All-gray-white results come back as R8.
fn rasterize_cover(
    font: &pango::Font,
    glyph: u32,
    ink: Ink,
    metrics: &CellMetrics,
    span: u32,
    cap: u32,
) -> Option<GlyphBitmap> {
    let first = cover_scale(ink, metrics, span);
    let (_, drawn_w, drawn_h) = draw_cropped(font, glyph, ink, (first, first), cap)?;
    let (target_w, target_h) = cover_target(metrics, span);
    let refit = (target_w / (drawn_w - 2) as f64).min(target_h / (drawn_h - 2) as f64);
    let scale = first * refit;
    let (rgba, w, h) = draw_cropped(font, glyph, ink, (scale, scale), cap)?;
    let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    if w > cap || h > cap {
        return None;
    }
    let (left, top) = cover_origin(w - 2, h - 2, metrics, span);
    let (format, pixels) = match white_coverage(&rgba) {
        Some(coverage) => (AtlasFormat::R8, coverage),
        None => (AtlasFormat::Rgba8, rgba),
    };
    Some(GlyphBitmap {
        format,
        width: w,
        height: h,
        left,
        top,
        pixels,
    })
}

/// `font` loaded again with hinting and metric hinting off, as Ghostty loads a glyph whose
/// constraint moves or resizes it: hinting at one size and drawing at another only shifts its
/// edges. None when it cannot be loaded or resolves to another face; callers keep `font`.
pub(crate) fn unhinted(font: &pango::Font) -> Option<pango::Font> {
    let map = font.font_map()?;
    let ctx = map.create_context();
    let mut options = cairo::FontOptions::new().ok()?;
    options.set_antialias(cairo::Antialias::Gray);
    options.set_hint_style(cairo::HintStyle::None);
    options.set_hint_metrics(cairo::HintMetrics::Off);
    pangocairo::functions::context_set_font_options(&ctx, Some(&options));
    let desc = font.describe_with_absolute_size();
    let loaded = ctx.load_font(&desc)?;
    (loaded.describe_with_absolute_size() == desc).then_some(loaded)
}

/// R8 coverage of `glyph` drawn by Pango with its ink box mapped onto `target` under a Cairo
/// transform, positioned relative to the pen at the cell's left edge and on the baseline
/// (`baseline` px below the cell top). Clipped to the target box on whole pixels, not to the
/// cell: like Ghostty, a constraint with overlap padding may reach past the cell. None: no ink
/// drawn, or over `cap`.
pub(crate) fn draw_fitted(
    font: &pango::Font,
    glyph: u32,
    ink: Ink,
    target: Target,
    baseline: u32,
    cap: u32,
) -> Option<GlyphBitmap> {
    let (frame, scale) = fitted_frame(ink, target, cap)?;
    let surface = cairo::ImageSurface::create(
        cairo::Format::A8,
        i32::try_from(frame.width).ok()?,
        i32::try_from(frame.height).ok()?,
    )
    .ok()?;
    draw_logged(&surface, font, glyph, PAD, scale, frame.origin)?;
    let (w, h) = (frame.width as usize, frame.height as usize);
    let stride = usize::try_from(surface.stride()).ok()?;
    let mut pixels = Vec::new();
    surface
        .with_data(|data| pixels = a8_rows(data, stride, w, h))
        .ok()?;
    clear_pad_ring(&mut pixels, w, h);
    if pixels.iter().all(|&p| p == 0) {
        return None;
    }
    Some(GlyphBitmap {
        format: AtlasFormat::R8,
        width: frame.width,
        height: frame.height,
        left: frame.left,
        top: frame.top - i32::try_from(baseline).ok()?,
        pixels,
    })
}

/// Draws `glyph` scaled by `scale` (x, y) on an ARGB32 scratch surface and returns the drawn ink,
/// cropped and padded: (premultiplied RGBA, padded width, padded height). None: nothing drawn,
/// or the scaled extents exceed `cap`. The scratch surface is temporary and bounded: at most
/// (cap + 2 × margin)² × 4 bytes with margin ≤ cap / 8 + 2, a few KiB for a two-cell emoji
/// at 11 pt; it is freed before returning.
fn draw_cropped(
    font: &pango::Font,
    glyph: u32,
    ink: Ink,
    scale: (f64, f64),
    cap: u32,
) -> Option<(Vec<u8>, usize, usize)> {
    let (sw, sh) = (ink.w * scale.0, ink.h * scale.1);
    bitmap_size(sw, sh, cap)?;
    let margin = scratch_margin(sw, sh);
    let (width, height) = (sw.ceil() + 2.0 * margin, sh.ceil() + 2.0 * margin);
    let surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32).ok()?;
    draw_logged(&surface, font, glyph, margin, scale, (-ink.x, -ink.y))?;
    let (w, h) = (width as usize, height as usize);
    let stride = usize::try_from(surface.stride()).ok()?;
    let mut scratch = Vec::new();
    surface
        .with_data(|data| scratch = argb_rows_to_rgba(data, stride, w, h))
        .ok()?;
    Some(pad_crop(&scratch, w, ink_bounds(&scratch, w, h)?))
}

/// `draw`, logging and mapping a Cairo failure to None.
fn draw_logged(
    surface: &cairo::ImageSurface,
    font: &pango::Font,
    glyph: u32,
    inset: f64,
    scale: (f64, f64),
    origin: (f64, f64),
) -> Option<()> {
    draw(surface, font, glyph, inset, scale, origin)
        .map_err(|err| log::warn!("cannot rasterise glyph {glyph}: {err}"))
        .ok()
}

/// Draws `glyph` in opaque white into `surface`: translated by `inset` px, scaled by `scale`
/// (x, y) under the Cairo transform, so Pango draws the outlines at that size and no bitmap is
/// resampled; pen at `origin` in scaled units (Pango's renderer keeps tofu boxes and colour
/// fonts working).
fn draw(
    surface: &cairo::ImageSurface,
    font: &pango::Font,
    glyph: u32,
    inset: f64,
    scale: (f64, f64),
    origin: (f64, f64),
) -> Result<(), cairo::Error> {
    let cr = cairo::Context::new(surface)?;
    cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
    cr.translate(inset, inset);
    cr.scale(scale.0, scale.1);
    cr.move_to(origin.0, origin.1);
    let mut glyphs = pango::GlyphString::new();
    glyphs.set_size(1);
    if let Some(info) = glyphs.glyph_info_mut().first_mut() {
        info.set_glyph(glyph);
        let geometry = info.geometry_mut();
        geometry.set_width(0);
        geometry.set_x_offset(0);
        geometry.set_y_offset(0);
    }
    pangocairo::functions::show_glyph_string(&cr, font, &mut glyphs);
    cr.status()
}

/// Zeroes the 1 px pad ring of a `width × height` R8 bitmap. A fitted glyph's frame is its
/// target box on whole pixels plus that ring; Pango's ink extents can miss the drawn outline by
/// a fraction of a pixel, which leaves faint coverage there (up to ~10 % seen). Ghostty's
/// bitmap is the box itself, so the ring is dropped. Not a Cairo clip: with a clip set, Cairo
/// draws the glyphs another way and their edges inside the box change too.
fn clear_pad_ring(pixels: &mut [u8], width: usize, height: usize) {
    for (y, row) in pixels.chunks_mut(width.max(1)).take(height).enumerate() {
        if y == 0 || y + 1 == height {
            row.fill(0);
            continue;
        }
        if let Some(first) = row.first_mut() {
            *first = 0;
        }
        if let Some(last) = row.last_mut() {
            *last = 0;
        }
    }
}

/// Rows of an A8 surface without Cairo's stride padding.
pub(crate) fn a8_rows(data: &[u8], stride: usize, width: usize, height: usize) -> Vec<u8> {
    data.chunks(stride.max(1))
        .take(height)
        .flat_map(|row| row.iter().take(width).copied())
        .collect()
}

/// Cairo ARGB32 rows (native-endian premultiplied words) to premultiplied RGBA bytes.
pub(crate) fn argb_rows_to_rgba(
    data: &[u8],
    stride: usize,
    width: usize,
    height: usize,
) -> Vec<u8> {
    data.chunks(stride.max(1))
        .take(height)
        .flat_map(|row| {
            row.as_chunks::<4>().0.iter().take(width).flat_map(|&p| {
                let [a, r, g, b] = u32::from_ne_bytes(p).to_be_bytes();
                [r, g, b, a]
            })
        })
        .collect()
}

/// Coverage of a premultiplied RGBA bitmap whose every pixel is white scaled by its alpha
/// (r = g = b = a); None as soon as one pixel carries colour.
pub(crate) fn white_coverage(rgba: &[u8]) -> Option<Vec<u8>> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|&[r, g, b, a]| (r == a && g == a && b == a).then_some(a))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics() -> CellMetrics {
        CellMetrics {
            width: 10,
            height: 20,
            baseline: 16,
            underline_position: 18,
            underline_thickness: 1,
            strikethrough_position: 10,
            strikethrough_thickness: 1,
        }
    }

    #[test]
    fn natural_frame_snaps_the_ink_outwards_and_pads_it() {
        let f = natural_frame(
            Ink {
                x: -0.5,
                y: -10.2,
                w: 7.0,
                h: 10.0,
            },
            4096,
        )
        .expect("fits");
        assert_eq!((f.width, f.height, f.left, f.top), (10, 13, -2, -12));
        assert_eq!(f.origin, (1.0, 11.0));
    }

    #[test]
    fn cover_scale_fills_the_box_minus_the_side_pads() {
        let square = Ink {
            x: 0.0,
            y: -100.0,
            w: 100.0,
            h: 100.0,
        };
        let tall = Ink {
            h: 200.0,
            y: -200.0,
            ..square
        };
        assert!((cover_scale(square, &metrics(), 1) - 0.095).abs() < 1e-12);
        assert!((cover_scale(square, &metrics(), 2) - 0.195).abs() < 1e-12);
        assert!(
            (cover_scale(tall, &metrics(), 2) - 0.1).abs() < 1e-12,
            "limited by the cell height"
        );
    }

    #[test]
    fn drawn_ink_is_centred_in_its_cells() {
        assert_eq!(cover_origin(10, 10, &metrics(), 1), (-1, -12));
        assert_eq!(cover_origin(20, 20, &metrics(), 2), (-1, -17));
        assert_eq!(cover_origin(10, 20, &metrics(), 2), (4, -17));
    }

    #[test]
    fn ink_is_cropped_to_its_drawn_pixels_plus_the_pad() {
        // 4 x 3 RGBA scratch, ink at (1, 1) and (2, 1).
        let mut rgba = vec![0_u8; 4 * 3 * 4];
        rgba[(4 + 1) * 4..(4 + 3) * 4].copy_from_slice(&[9, 9, 9, 9, 7, 7, 7, 7]);
        let bounds = ink_bounds(&rgba, 4, 3).expect("inked");
        assert_eq!(bounds, (1, 1, 3, 2));
        let (pixels, w, h) = pad_crop(&rgba, 4, bounds);
        assert_eq!((w, h), (4, 3));
        assert_eq!(pixels.len(), 4 * 3 * 4);
        assert_eq!(&pixels[(4 + 1) * 4..(4 + 3) * 4], &[9, 9, 9, 9, 7, 7, 7, 7]);
        assert_eq!(pixels.iter().filter(|&&v| v != 0).count(), 8);
        assert_eq!(ink_bounds(&[0; 16], 2, 2), None);
    }

    #[test]
    fn frames_beyond_the_cap_are_refused() {
        let wide = |w: f64| Ink {
            x: 0.0,
            y: -10.0,
            w,
            h: 10.0,
        };
        assert_eq!(natural_frame(wide(5000.0), 4096), None);
        assert_eq!(natural_frame(wide(f64::INFINITY), 4096), None);
        assert_eq!(
            natural_frame(wide(4094.0), 4096).map(|f| f.width),
            Some(4096)
        );
    }

    #[test]
    fn a8_rows_drop_the_stride_padding() {
        let data = [1, 2, 3, 0, 4, 5, 6, 0];
        assert_eq!(a8_rows(&data, 4, 3, 2), vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn argb_words_become_rgba_bytes() {
        let mut data = 0x8040_2010_u32.to_ne_bytes().to_vec();
        data.extend_from_slice(&[9; 4]);
        assert_eq!(
            argb_rows_to_rgba(&data, 8, 1, 1),
            vec![0x40, 0x20, 0x10, 0x80]
        );
    }

    #[test]
    fn only_gray_white_pixels_collapse_to_coverage() {
        assert_eq!(
            white_coverage(&[10, 10, 10, 10, 0, 0, 0, 0]),
            Some(vec![10, 0])
        );
        assert_eq!(white_coverage(&[10, 9, 10, 10]), None);
        assert_eq!(white_coverage(&[5, 5, 5, 10]), None, "gray but not white");
    }

    #[test]
    fn a_fitted_frame_covers_its_target_on_whole_pixels() {
        let ink = Ink {
            x: 1.0,
            y: -10.0,
            w: 5.0,
            h: 10.0,
        };
        let target = Target {
            x: 0.5,
            top: 2.25,
            width: 10.0,
            height: 15.0,
        };
        let (frame, scale) = fitted_frame(ink, target, 4096).expect("fits");
        assert_eq!(scale, (2.0, 1.5));
        assert_eq!(
            (frame.width, frame.height),
            (13, 18),
            "11 x 16 px plus the pad"
        );
        assert_eq!(
            (frame.left, frame.top),
            (-1, 1),
            "cell px of the bitmap's corner"
        );
        assert!((frame.origin.0 - -0.75).abs() < 1e-12);
        assert!((frame.origin.1 - (10.0 + 0.25 / 1.5)).abs() < 1e-12);
        assert_eq!(
            fitted_frame(
                ink,
                Target {
                    width: 5000.0,
                    ..target
                },
                4096
            ),
            None
        );
    }

    /// A glyph whose outline overflows its ink box (here a box shrunk by 2 px a side) inks
    /// the target box only: the pad ring stays empty.
    #[test]
    fn a_fitted_glyph_leaves_its_pad_ring_empty() {
        use pango::prelude::*;
        crate::font::fonts::font_common::init();
        let ctx = crate::font::fonts::font_common::context(1.0);
        let font = ctx
            .load_font(&pango::FontDescription::from_string("Fira Mono 20"))
            .expect("bundled face");
        let text = "M";
        let attrs = pango::AttrList::new();
        let items = pango::itemize(&ctx, text, 0, 1, &attrs, None);
        let mut glyphs = pango::GlyphString::new();
        pango::shape(text, items[0].analysis(), &mut glyphs);
        let glyph = glyphs.glyph_info()[0].glyph();
        let (extents, _) = font.glyph_extents(glyph);
        let unit = f64::from(pango::SCALE);
        let ink = Ink {
            x: f64::from(extents.x()) / unit + 2.0,
            y: f64::from(extents.y()) / unit + 2.0,
            w: f64::from(extents.width()) / unit - 4.0,
            h: f64::from(extents.height()) / unit - 4.0,
        };
        let target = Target {
            x: 1.0,
            top: 2.0,
            width: ink.w,
            height: ink.h,
        };
        let bitmap = draw_fitted(&font, glyph, ink, target, 16, 4096).expect("ink");
        let (w, h) = (bitmap.width as usize, bitmap.height as usize);
        let ring = |x: usize, y: usize| x == 0 || y == 0 || x + 1 == w || y + 1 == h;
        let mut inner = 0u32;
        for (i, &coverage) in bitmap.pixels.iter().enumerate() {
            let (x, y) = (i % w, i / w);
            if ring(x, y) {
                assert_eq!(coverage, 0, "pad ring at ({x}, {y}) of {w}x{h}");
            } else {
                inner += u32::from(coverage);
            }
        }
        assert!(inner > 0, "the glyph is drawn inside the box");
    }

    #[test]
    fn clearing_the_pad_ring_keeps_only_the_inner_box() {
        let mut pixels = vec![9; 4 * 3];
        clear_pad_ring(&mut pixels, 4, 3);
        assert_eq!(pixels, [0, 0, 0, 0, 0, 9, 9, 0, 0, 0, 0, 0]);
    }
}
