//! Placement geometry as libghostty computes it. Every function is total: sizes saturate.

use crate::graphics::placement::Geometry;

/// A source rectangle in image pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // the field names say it
pub struct Src {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// The draw layer of a z value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[allow(missing_docs)] // the variant names are the layers
pub enum Layer {
    BelowBackground,
    BelowText,
    AboveText,
}

/// The layer of `z`: below `i32::MIN / 2` under the cell backgrounds, below 0 under the text.
#[inline]
pub const fn layer_of(z: i32) -> Layer {
    if z < i32::MIN / 2 {
        Layer::BelowBackground
    } else if z < 0 {
        Layer::BelowText
    } else {
        Layer::AboveText
    }
}

fn sat(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// `value * num / den` rounded half up; 0 when `den` is 0, saturating at `u32::MAX`.
#[inline]
pub fn scale_dimension(value: u32, num: u32, den: u32) -> u32 {
    let den = u64::from(den);
    let product = u64::from(value).saturating_mul(u64::from(num));
    sat(product
        .saturating_add(den / 2)
        .checked_div(den)
        .unwrap_or(0))
}

/// The source rectangle cut to the image (a zero width or height means "to the edge").
pub fn source_rect(g: &Geometry, image_w: u32, image_h: u32) -> Src {
    let x = g.x.min(image_w);
    let y = g.y.min(image_h);
    let want = |asked: u32, full: u32| if asked > 0 { asked } else { full };
    Src {
        x,
        y,
        w: want(g.width, image_w).min(image_w.saturating_sub(x)),
        h: want(g.height, image_h).min(image_h.saturating_sub(y)),
    }
}

/// The sub-cell offsets clamped inside the first cell; `(0, 0)` while the cell size is unknown.
pub fn cell_offset(g: &Geometry, cell: (u32, u32)) -> (u32, u32) {
    if cell.0 == 0 || cell.1 == 0 {
        return (0, 0);
    }
    (
        g.x_offset.min(cell.0.saturating_sub(1)),
        g.y_offset.min(cell.1.saturating_sub(1)),
    )
}

/// The size in pixels of the placement: native, scaled by `c`/`r`, or by `c` or `r` alone with
/// the other side following the source aspect ratio.
pub fn pixel_size(g: &Geometry, src: Src, cell: (u32, u32)) -> (u32, u32) {
    if g.columns == 0 && g.rows == 0 {
        return (src.w, src.h);
    }
    let (xo, yo) = cell_offset(g, cell);
    let w = cell.0.saturating_mul(g.columns).saturating_sub(xo);
    let h = cell.1.saturating_mul(g.rows).saturating_sub(yo);
    match (g.columns > 0, g.rows > 0) {
        (true, true) => (w, h),
        (true, false) => (w, scale_dimension(w, src.h, src.w)),
        _ => (scale_dimension(h, src.w, src.h), h),
    }
}

fn ceil_div(n: u32, d: u32) -> u32 {
    sat(u64::from(n).div_ceil(u64::from(d.max(1)))).saturating_mul(u32::from(d != 0))
}

/// Cells covered `(columns, rows)`; a side is 0 while the cell size is unknown or the source is
/// empty. Both `c` and `r` set are returned as they are.
pub fn grid_size(g: &Geometry, image_w: u32, image_h: u32, cell: (u32, u32)) -> (u32, u32) {
    if g.columns > 0 && g.rows > 0 {
        return (g.columns, g.rows);
    }
    let src = source_rect(g, image_w, image_h);
    let (pw, ph) = pixel_size(g, src, cell);
    let (xo, yo) = cell_offset(g, cell);
    (
        ceil_div(pw.saturating_add(xo), cell.0),
        ceil_div(ph.saturating_add(yo), cell.1),
    )
}

/// `g` after `count` of its `span` grid rows were cut off the top, with the source rectangle
/// made explicit; `None` when no source pixel would remain.
pub fn clip_top(
    g: &Geometry,
    image_w: u32,
    image_h: u32,
    cell: (u32, u32),
    count: u32,
    span: u32,
) -> Option<Geometry> {
    let src = source_rect(g, image_w, image_h);
    let crop = if g.rows > 0 {
        sat(u64::from(src.h)
            .saturating_mul(u64::from(count))
            .checked_div(u64::from(span))?)
    } else {
        cell.1.saturating_mul(count)
    };
    if crop >= src.h {
        return None;
    }
    Some(Geometry {
        x: src.x,
        y: src.y.saturating_add(crop),
        width: src.w,
        height: src.h.saturating_sub(crop),
        rows: if g.rows > 0 {
            g.rows.saturating_sub(count)
        } else {
            0
        },
        ..*g
    })
}

/// `clip_top` for `count` rows off the bottom.
pub fn clip_bottom(
    g: &Geometry,
    image_w: u32,
    image_h: u32,
    cell: (u32, u32),
    count: u32,
    span: u32,
) -> Option<Geometry> {
    let src = source_rect(g, image_w, image_h);
    if src.h == 0 {
        return None;
    }
    let (height, rows) = if g.rows > 0 {
        let crop = sat(u64::from(src.h)
            .saturating_mul(u64::from(count))
            .checked_div(u64::from(span))?);
        if crop >= src.h {
            return None;
        }
        (src.h.saturating_sub(crop), g.rows.saturating_sub(count))
    } else {
        let visible = cell.1.saturating_mul(span.saturating_sub(count));
        let offset = cell_offset(g, cell).1;
        if visible <= offset {
            return None;
        }
        (src.h.min(visible.saturating_sub(offset)), 0)
    };
    Some(Geometry {
        x: src.x,
        y: src.y,
        width: src.w,
        height,
        rows,
        ..*g
    })
}
