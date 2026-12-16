//! The source and destination rectangles of one run of placeholder cells (libghostty's
//! `renderPlacement`), in `f64` like the original and rounded half away from zero.

use crate::graphics::display::geometry::Src;

/// A run of placeholder cells: image cell `(col, row)` and its size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // the field names say it
pub struct VirtRun {
    pub row: u32,
    pub col: u32,
    pub width: u32,
    pub height: u32,
}

/// Where the run's pixels come from and go, in image and cell pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // the offsets are from the run's top-left cell corner
pub struct VirtRect {
    pub offset_x: u32,
    pub offset_y: u32,
    pub src: Src,
    pub dest_w: u32,
    pub dest_h: u32,
}

fn px(v: f64) -> u32 {
    v.round() as u32
}

/// The rectangles of `run` for a virtual placement of `target` `(columns, rows)` cells (0 = the
/// image size in cells) over an `img` image on `cell` pixel cells. `None` when nothing of the
/// image is shown, the cell size is unknown, or the grid does not fit 16 bits.
pub fn render_placement(
    run: &VirtRun,
    target: (u32, u32),
    img: (u32, u32),
    cell: (u32, u32),
) -> Option<VirtRect> {
    let (cw, ch) = cell;
    if cw == 0 || ch == 0 || img.0 == 0 || img.1 == 0 {
        return None;
    }
    let cols = if target.0 == 0 {
        img.0.div_ceil(cw)
    } else {
        target.0
    };
    let rows = if target.1 == 0 {
        img.1.div_ceil(ch)
    } else {
        target.1
    };
    let (cols, rows) = (u16::try_from(cols).ok()?, u16::try_from(rows).ok()?);
    if cols == 0 || rows == 0 {
        return None;
    }
    let (iw, ih) = (f64::from(img.0), f64::from(img.1));
    let (cwf, chf) = (f64::from(cw), f64::from(ch));
    let (rows_px, cols_px) = (f64::from(rows) * chf, f64::from(cols) * cwf);
    let (x_scale, y_scale, x_off, y_off) = if iw * rows_px > ih * cols_px {
        let s = cols_px / iw.max(1.0);
        (s, s, 0.0, (rows_px - ih * s) / 2.0)
    } else {
        let s = rows_px / ih.max(1.0);
        (s, s, (cols_px - iw * s) / 2.0, 0.0)
    };
    let (sx_off, sy_off) = (x_off / x_scale, y_off / y_scale);
    let (sw, sh) = (iw + sx_off * 2.0, ih + sy_off * 2.0);
    let (vw, vh) = (f64::from(run.width), f64::from(run.height));
    let (vc, vr) = (f64::from(run.col), f64::from(run.row));
    let (gc, gr) = (f64::from(cols), f64::from(rows));
    let (mut sx, mut sy) = (sw * (vc / gc), sh * (vr / gr));
    let (mut src_w, mut src_h) = (sw * (vw / gc), sh * (vh / gr));
    let (mut dest_w, mut dest_h) = (vw * cwf, vh * chf);
    let (mut ox, mut oy) = (0.0, 0.0);

    if sy < sy_off {
        let offset = sy_off - sy;
        src_h -= offset;
        oy = offset;
        dest_h -= offset * y_scale;
        sy = 0.0;
        if src_h > ih {
            src_h = ih;
            dest_h = ih * y_scale;
        }
    } else if sy + src_h > sh - sy_off {
        sy -= sy_off;
        src_h = sh - sy_off - sy;
        src_h -= sy_off;
        dest_h = src_h * y_scale;
    } else {
        sy -= sy_off;
    }
    if sx < sx_off {
        let offset = sx_off - sx;
        src_w -= offset;
        ox = offset;
        dest_w -= offset * x_scale;
        sx = 0.0;
        if src_w > iw {
            src_w = iw;
            dest_w = iw * x_scale;
        }
    } else if sx + src_w > sw - sx_off {
        sx -= sx_off;
        src_w = sw - sx_off - sx;
        src_w -= sx_off;
        dest_w = src_w * x_scale;
    } else {
        sx -= sx_off;
    }
    // A sliver under half a pixel rounds to an empty source: nothing to draw.
    let (w, h) = (px(src_w), px(src_h));
    if src_w <= 0.0 || src_h <= 0.0 || w == 0 || h == 0 {
        return None;
    }
    Some(VirtRect {
        offset_x: px(ox * x_scale),
        offset_y: px(oy * y_scale),
        src: Src {
            x: px(sx),
            y: px(sy),
            w,
            h,
        },
        dest_w: px(dest_w),
        dest_h: px(dest_h),
    })
}
