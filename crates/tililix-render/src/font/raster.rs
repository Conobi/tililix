//! Glyph rasteriser: one Pango glyph drawn by Cairo into an R8 coverage or premultiplied RGBA
//! bitmap at a whole-pixel origin. No FFI; the colour decision comes from the key's flags.

use pango::prelude::*;

use crate::types::{AtlasFormat, CellMetrics, GlyphBitmap, GlyphFlags, GlyphKey};

/// Transparent border around the ink, device px.
const PAD: f64 = 1.0;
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
/// translation by the pad and a scale by `scale`, the glyph origin goes to `origin`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frame {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) scale: f64,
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
        scale: 1.0,
        origin: (-x0, -y0),
    })
}

/// Colour glyphs: scaled, aspect kept, to the largest size inside `span` cells minus the side
/// pads and the cell height, centred in that box. None over `cap`.
pub(crate) fn cover_frame(ink: Ink, metrics: &CellMetrics, span: u32, cap: u32) -> Option<Frame> {
    let (cw, ch) = (f64::from(metrics.width), f64::from(metrics.height));
    let box_w = f64::from(span) * cw;
    let scale = ((box_w - 2.0 * COVER_SIDE_PAD * cw) / ink.w).min(ch / ink.h);
    let (sw, sh) = (ink.w * scale, ink.h * scale);
    let (width, height) = bitmap_size(sw, sh, cap)?;
    let (ox, oy) = (((box_w - sw) / 2.0).round(), ((ch - sh) / 2.0).round());
    Some(Frame {
        width,
        height,
        left: (ox - PAD) as i32,
        top: (oy - f64::from(metrics.baseline) - PAD) as i32,
        scale,
        origin: (-ink.x, -ink.y),
    })
}

/// Padded bitmap size of a `w × h` px drawing; None when non-finite, empty or over `cap`.
fn bitmap_size(w: f64, h: f64, cap: u32) -> Option<(u32, u32)> {
    let (w, h) = (w.ceil() + 2.0 * PAD, h.ceil() + 2.0 * PAD);
    let fits = |v: f64| v.is_finite() && v >= 1.0 && v <= f64::from(cap);
    (fits(w) && fits(h)).then_some((w as u32, h as u32))
}

/// Ink extents + 1 px pad at a whole-pixel origin. COLOR keys go through an ARGB32 surface and
/// are cover-fitted to 1 cell, or 2 with WIDE, with Ghostty's 2.5 % side pad; a colour raster
/// whose pixels are all gray-white comes back as R8. None: no ink, or larger than `cap` px.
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
    let color = key.flags.contains(GlyphFlags::COLOR);
    let frame = if color {
        let span = if key.flags.contains(GlyphFlags::WIDE) {
            2
        } else {
            1
        };
        cover_frame(ink, metrics, span, cap)?
    } else {
        natural_frame(ink, cap)?
    };
    let format = if color {
        cairo::Format::ARgb32
    } else {
        cairo::Format::A8
    };
    let surface = cairo::ImageSurface::create(
        format,
        i32::try_from(frame.width).ok()?,
        i32::try_from(frame.height).ok()?,
    )
    .ok()?;
    if let Err(err) = draw(&surface, font, key.glyph, &frame) {
        log::warn!("cannot rasterise glyph {}: {err}", key.glyph);
        return None;
    }
    let (w, h) = (frame.width as usize, frame.height as usize);
    let stride = usize::try_from(surface.stride()).ok()?;
    let mut pixels = Vec::new();
    surface
        .with_data(|data| {
            pixels = if color {
                argb_rows_to_rgba(data, stride, w, h)
            } else {
                a8_rows(data, stride, w, h)
            };
        })
        .ok()?;
    let (format, pixels) = match (color, color.then(|| white_coverage(&pixels)).flatten()) {
        (true, Some(coverage)) => (AtlasFormat::R8, coverage),
        (true, None) => (AtlasFormat::Rgba8, pixels),
        (false, _) => (AtlasFormat::R8, pixels),
    };
    Some(GlyphBitmap {
        format,
        width: frame.width,
        height: frame.height,
        left: frame.left,
        top: frame.top,
        pixels,
    })
}

/// Draws `glyph` in opaque white into `surface` as `frame` says (Pango's renderer keeps tofu
/// boxes and colour fonts working).
fn draw(
    surface: &cairo::ImageSurface,
    font: &pango::Font,
    glyph: u32,
    frame: &Frame,
) -> Result<(), cairo::Error> {
    let cr = cairo::Context::new(surface)?;
    cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
    cr.translate(PAD, PAD);
    cr.scale(frame.scale, frame.scale);
    cr.move_to(frame.origin.0, frame.origin.1);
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
            row.chunks_exact(4).take(width).flat_map(|p| {
                let [a, r, g, b] = u32::from_ne_bytes([p[0], p[1], p[2], p[3]]).to_be_bytes();
                [r, g, b, a]
            })
        })
        .collect()
}

/// Coverage of a premultiplied RGBA bitmap whose every pixel is white scaled by its alpha
/// (r = g = b = a); None as soon as one pixel carries colour.
pub(crate) fn white_coverage(rgba: &[u8]) -> Option<Vec<u8>> {
    rgba.chunks_exact(4)
        .map(|p| (p[0] == p[3] && p[1] == p[3] && p[2] == p[3]).then_some(p[3]))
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
        let f = natural_frame(Ink { x: -0.5, y: -10.2, w: 7.0, h: 10.0 }, 4096).expect("fits");
        assert_eq!((f.width, f.height, f.left, f.top), (10, 13, -2, -12));
        assert_eq!((f.scale, f.origin), (1.0, (1.0, 11.0)));
    }

    #[test]
    fn cover_frame_fills_one_cell_minus_the_side_pad() {
        let ink = Ink { x: 0.0, y: -100.0, w: 100.0, h: 100.0 };
        let f = cover_frame(ink, &metrics(), 1, 4096).expect("fits");
        assert_eq!((f.width, f.height, f.left, f.top), (12, 12, -1, -12));
        assert!((f.scale - 0.095).abs() < 1e-12, "{}", f.scale);
        assert_eq!(f.origin, (0.0, 100.0));
    }

    #[test]
    fn cover_frame_spans_two_cells_when_wide() {
        let ink = Ink { x: 0.0, y: -100.0, w: 100.0, h: 100.0 };
        let f = cover_frame(ink, &metrics(), 2, 4096).expect("fits");
        assert_eq!((f.width, f.height, f.left, f.top), (22, 22, -1, -17));
    }

    #[test]
    fn cover_frame_is_limited_by_the_cell_height() {
        let ink = Ink { x: 0.0, y: -200.0, w: 100.0, h: 200.0 };
        let f = cover_frame(ink, &metrics(), 2, 4096).expect("fits");
        assert_eq!((f.width, f.height, f.left, f.top), (12, 22, 4, -17));
    }

    #[test]
    fn frames_beyond_the_cap_are_refused() {
        let wide = |w: f64| Ink { x: 0.0, y: -10.0, w, h: 10.0 };
        assert_eq!(natural_frame(wide(5000.0), 4096), None);
        assert_eq!(natural_frame(wide(f64::INFINITY), 4096), None);
        assert_eq!(natural_frame(wide(4094.0), 4096).map(|f| f.width), Some(4096));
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
        assert_eq!(argb_rows_to_rgba(&data, 8, 1, 1), vec![0x40, 0x20, 0x10, 0x80]);
    }

    #[test]
    fn only_gray_white_pixels_collapse_to_coverage() {
        assert_eq!(white_coverage(&[10, 10, 10, 10, 0, 0, 0, 0]), Some(vec![10, 0]));
        assert_eq!(white_coverage(&[10, 9, 10, 10]), None);
        assert_eq!(white_coverage(&[5, 5, 5, 10]), None, "gray but not white");
    }
}
