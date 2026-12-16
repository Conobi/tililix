//! Pixel kernels of animation frames: the blend, fills and rectangle copies, and the
//! planning of `a=c` rectangles. Pure functions over byte slices; nothing here knows the store.

use std::ops::Range;

use crate::graphics::command::Compose;
use crate::graphics::response::{InvalWhat, KittyMessage};

/// How source pixels meet destination pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Source over destination, non-premultiplied.
    Blend,
    /// Source replaces destination.
    Overwrite,
}

/// Source over destination, bit-exact with wuffs' `composite_nonpremul_nonpremul_u32_axxx`
/// (the code libghostty ships): 16-bit channels, truncating divisions.
///
/// Opaque sources short-circuit (the formula yields the source exactly), and the three
/// divisions by the result alpha share one reciprocal: `floor(n / d)` equals the high half of
/// `n * (floor((2^64 - 1) / d) + 1)` for every `n < 2^32` and `1 <= d < 2^32`.
#[inline]
#[allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
// Lint island: every product is at most 0xFFFF * 0xFFFF < u32::MAX, `da` is at least 0x101
// (the destination alpha is non-zero), and the indices are the constants 0..=3 of a `[u8; 4]`.
pub fn blend_pixel(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    if dst[3] == 0 || src[3] == 0xFF {
        return src;
    }
    let up = |v: u8| u32::from(v) * 0x101;
    let (sa, da0) = (up(src[3]), up(dst[3]));
    let ia = 0xFFFF - sa;
    let da = sa + da0 * ia / 0xFFFF;
    let recip = u64::MAX / u64::from(da) + 1;
    let mut out = [0u8; 4];
    for c in 0..3 {
        let d = up(dst[c]) * da0 / 0xFFFF;
        let v = (up(src[c]) * sa + d * ia) / 0xFFFF;
        let v = ((u128::from(recip) * u128::from(u64::from(v) * 0xFFFF)) >> 64) as u32;
        out[c] = (v >> 8) as u8;
    }
    out[3] = (da >> 8) as u8;
    out
}

/// Blends or copies one row of RGBA pixels; the shorter slice decides how much.
#[inline]
fn row(dst: &mut [u8], src: &[u8], mode: Mode) {
    match mode {
        Mode::Overwrite => {
            let n = dst.len().min(src.len());
            if let (Some(d), Some(s)) = (dst.get_mut(..n), src.get(..n)) {
                d.copy_from_slice(s);
            }
        }
        Mode::Blend => {
            let (dst, _) = dst.as_chunks_mut::<4>();
            let (src, _) = src.as_chunks::<4>();
            for (d, s) in dst.iter_mut().zip(src) {
                *d = blend_pixel(*d, *s);
            }
        }
    }
}

/// Byte range of `w` pixels starting at pixel (`x`, `y`) in a buffer `stride` pixels wide.
#[inline]
fn span(stride: u32, x: u32, y: u32, w: u32) -> Option<Range<usize>> {
    let start = (u64::from(y)
        .checked_mul(u64::from(stride))?
        .checked_add(u64::from(x))?)
    .checked_mul(4)?;
    let end = start.checked_add(u64::from(w).checked_mul(4)?)?;
    Some(usize::try_from(start).ok()?..usize::try_from(end).ok()?)
}

/// Sets every pixel of `buf` to `rgba`.
pub fn fill(buf: &mut [u8], rgba: [u8; 4]) {
    for p in buf.chunks_exact_mut(4) {
        p.copy_from_slice(&rgba);
    }
}

/// Draws the `size` block at `from` of `src` (`src_w` wide) onto `dst` (`dst_w` wide) at `at`.
/// Returns false, writing nothing, when the block does not lie inside both buffers.
#[allow(clippy::too_many_arguments)]
pub fn blit(
    dst: &mut [u8],
    dst_w: u32,
    at: (u32, u32),
    src: &[u8],
    src_w: u32,
    from: (u32, u32),
    size: (u32, u32),
    mode: Mode,
) -> bool {
    // Validate every row first so a refusal writes nothing.
    for r in 0..size.1 {
        let (Some(dy), Some(sy)) = (at.1.checked_add(r), from.1.checked_add(r)) else {
            return false;
        };
        let ok = span(dst_w, at.0, dy, size.0).is_some_and(|s| dst.get(s).is_some())
            && span(src_w, from.0, sy, size.0).is_some_and(|s| src.get(s).is_some());
        if !ok
            || at.0.checked_add(size.0).is_none_or(|e| e > dst_w)
            || from.0.checked_add(size.0).is_none_or(|e| e > src_w)
        {
            return false;
        }
    }
    for r in 0..size.1 {
        let ranges = (
            span(dst_w, at.0, at.1.saturating_add(r), size.0),
            span(src_w, from.0, from.1.saturating_add(r), size.0),
        );
        if let (Some(d), Some(s)) = ranges {
            if let (Some(dd), Some(ss)) = (dst.get_mut(d), src.get(s)) {
                row(dd, ss, mode);
            }
        }
    }
    true
}

/// `blit` inside one buffer whose source and destination rectangles do not overlap
/// (`plan_compose` guarantees it). `scratch` is reused between calls; its growth is fallible.
pub fn blit_within(
    buf: &mut [u8],
    w: u32,
    at: (u32, u32),
    from: (u32, u32),
    size: (u32, u32),
    mode: Mode,
    scratch: &mut Vec<u8>,
) -> Result<(), std::collections::TryReserveError> {
    let bytes = usize::try_from(size.0)
        .unwrap_or(usize::MAX)
        .saturating_mul(4);
    scratch.clear();
    scratch.try_reserve_exact(bytes)?;
    for r in 0..size.1 {
        let (Some(sy), Some(dy)) = (from.1.checked_add(r), at.1.checked_add(r)) else {
            return Ok(());
        };
        let (Some(s), Some(d)) = (span(w, from.0, sy, size.0), span(w, at.0, dy, size.0)) else {
            return Ok(());
        };
        scratch.clear();
        if let Some(src) = buf.get(s) {
            scratch.extend_from_slice(src);
        }
        if let Some(dst) = buf.get_mut(d) {
            row(dst, scratch, mode);
        }
    }
    Ok(())
}

/// A validated `a=c` rectangle pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComposePlan {
    /// Destination corner (`x`, `y`).
    pub dest: (u32, u32),
    /// Source corner (`X`, `Y`).
    pub source: (u32, u32),
    /// Width and height; zero keys already widened to the whole image.
    pub size: (u32, u32),
}

/// Checks an `a=c` against an image of `iw`x`ih` in this order: destination bounds, source
/// bounds, overlap (only when both frames are the same one), then `max_pixels`. All in u64, so
/// no offset can wrap.
#[allow(clippy::arithmetic_side_effects)] // u64 sums of two u32 and a u32*u32 product cannot overflow
pub fn plan_compose(
    c: &Compose,
    iw: u32,
    ih: u32,
    same_frame: bool,
    max_pixels: u64,
) -> Result<ComposePlan, KittyMessage> {
    let w = if c.width == 0 { iw } else { c.width };
    let h = if c.height == 0 { ih } else { c.height };
    let fits = |x: u32, y: u32| {
        u64::from(x) + u64::from(w) <= u64::from(iw) && u64::from(y) + u64::from(h) <= u64::from(ih)
    };
    if !fits(c.x, c.y) {
        return Err(KittyMessage::Inval(InvalWhat::DestinationRect));
    }
    if !fits(c.left, c.top) {
        return Err(KittyMessage::Inval(InvalWhat::SourceRect));
    }
    let apart = |a: u32, b: u32, n: u32| u64::from(a) + u64::from(n) <= u64::from(b);
    let overlap = same_frame
        && !(apart(c.x, c.left, w)
            || apart(c.left, c.x, w)
            || apart(c.y, c.top, h)
            || apart(c.top, c.y, h));
    if overlap {
        return Err(KittyMessage::Inval(InvalWhat::RectOverlap));
    }
    if u64::from(w) * u64::from(h) > max_pixels {
        return Err(KittyMessage::Inval(InvalWhat::RectTooLarge));
    }
    Ok(ComposePlan {
        dest: (c.x, c.y),
        source: (c.left, c.top),
        size: (w, h),
    })
}
