//! Pure integer kernels behind the Kitty budgets and size checks.
//!
//! Production code calls these functions and keeps no second copy of the arithmetic, so the
//! Kani harnesses in `kani/kitty_foundations.rs` prove the code that runs. Nothing here
//! allocates or touches an atomic.

/// Smallest charge of any stored object: a 1x1 image or a placement still pays this much.
pub const CHARGE_FLOOR: u64 = 256;

/// Longest parent chain, in links, that relative placements may form.
pub const MAX_CHAIN: u8 = 8;

/// Counter value after charging `n` against `limit`; `None` when it would not fit or would wrap.
pub const fn charge_step(used: u64, limit: u64, n: u64) -> Option<u64> {
    match used.checked_add(n) {
        Some(next) => {
            if next <= limit {
                Some(next)
            } else {
                None
            }
        }
        None => None,
    }
}

/// `(next, exact)`: the counter after releasing `n`, clamped at 0; `exact` is false when
/// `n > used`, which a correct caller never does.
pub const fn release_step(used: u64, n: u64) -> (u64, bool) {
    match used.checked_sub(n) {
        Some(next) => (next, true),
        None => (0, false),
    }
}

/// A non-atomic usage counter with a limit: the logic the shared atomics wrap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counter {
    used: u64,
    limit: u64,
    errors: u64,
}

impl Counter {
    /// A counter at zero.
    pub const fn new(limit: u64) -> Counter {
        Counter {
            used: 0,
            limit,
            errors: 0,
        }
    }

    /// Bytes charged now.
    pub const fn used(&self) -> u64 {
        self.used
    }

    /// The limit `used` never exceeds.
    pub const fn limit(&self) -> u64 {
        self.limit
    }

    /// Releases of more than was charged so far (clamped at 0): a tripwire that stays 0.
    pub const fn errors(&self) -> u64 {
        self.errors
    }

    /// Charges `n` if it fits; a refused charge changes nothing.
    pub fn charge(&mut self, n: u64) -> bool {
        match charge_step(self.used, self.limit, n) {
            Some(next) => {
                self.used = next;
                true
            }
            None => false,
        }
    }

    /// Releases `n`, clamping at 0; returns false and counts an error when `n` exceeded `used`.
    pub fn release(&mut self, n: u64) -> bool {
        let (next, exact) = release_step(self.used, n);
        self.used = next;
        if !exact {
            self.errors = self.errors.saturating_add(1);
        }
        exact
    }
}

/// Charge of a `width` x `height` RGBA8 pixel buffer: `max(width * height * 4, CHARGE_FLOOR)`,
/// saturating, so a hostile size is charged as the largest possible.
pub const fn pixel_charge(width: u32, height: u32) -> u64 {
    let bytes = (width as u64)
        .saturating_mul(height as u64)
        .saturating_mul(4);
    if bytes < CHARGE_FLOOR {
        CHARGE_FLOOR
    } else {
        bytes
    }
}

/// Bytes of an image of `width` x `height` pixels at `bpp` bytes per pixel (1 to 4), or `None`
/// when a side is 0 or over `max_side`, the pixel count is over `max_pixels`, or `bpp` is not
/// 1 to 4. Every bound is checked before any multiplication that could be large.
pub const fn expected_len(
    width: u32,
    height: u32,
    bpp: u8,
    max_side: u32,
    max_pixels: u64,
) -> Option<u64> {
    if width == 0 || height == 0 || width > max_side || height > max_side || bpp == 0 || bpp > 4 {
        return None;
    }
    let pixels = (width as u64).saturating_mul(height as u64);
    if pixels > max_pixels {
        return None;
    }
    Some(pixels.saturating_mul(bpp as u64))
}

/// Upper bound of the bytes `n` base64 characters decode to: `ceil(n * 3 / 4)`, without
/// overflowing for any `n`. Used to charge a payload before decoding it.
pub const fn b64_max_decoded(n: usize) -> usize {
    (n / 4)
        .saturating_mul(3)
        .saturating_add((n % 4).saturating_mul(3).saturating_add(3) / 4)
}

/// Exact bytes `chars` data characters (padding excluded) decode to, or `None` when one
/// character would be left over (`chars % 4 == 1`).
pub const fn b64_decoded_len(chars: usize) -> Option<usize> {
    let whole = (chars / 4).saturating_mul(3);
    match chars % 4 {
        0 => Some(whole),
        2 => Some(whole.saturating_add(1)),
        3 => Some(whole.saturating_add(2)),
        _ => None,
    }
}

/// Whether the rectangle at `(x, y)` of size `w` x `h` lies inside an `image_w` x `image_h`
/// image. The sums are taken in `u64`, so two `u32` values can never wrap. An empty rectangle
/// is inside when its corner is.
pub const fn rect_in_bounds(x: u32, y: u32, w: u32, h: u32, image_w: u32, image_h: u32) -> bool {
    edge_fits(x, w, image_w) && edge_fits(y, h, image_h)
}

const fn edge_fits(start: u32, len: u32, limit: u32) -> bool {
    (start as u64).saturating_add(len as u64) <= limit as u64
}

/// The end of a parent chain walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chain<K> {
    /// The node with no parent.
    pub root: K,
    /// Links walked, at most [`MAX_CHAIN`].
    pub links: u8,
}

/// Why a parent chain is not valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainError {
    /// A node repeats.
    Cycle,
    /// More than [`MAX_CHAIN`] links.
    TooDeep,
}

/// Follows `parent_of` from `start` to a node with no parent, in at most `MAX_CHAIN + 1`
/// steps. Terminates for every parent function: a repeated node is `Cycle`, a ninth link is
/// `TooDeep`.
pub fn walk_chain<K: Copy + PartialEq>(
    start: K,
    mut parent_of: impl FnMut(K) -> Option<K>,
) -> Result<Chain<K>, ChainError> {
    let mut seen = [start; 9];
    let mut at = start;
    let mut links: u8 = 0;
    while let Some(next) = parent_of(at) {
        let visited = usize::from(links).saturating_add(1);
        if seen.iter().take(visited).any(|node| *node == next) {
            return Err(ChainError::Cycle);
        }
        links = links.saturating_add(1);
        if links > MAX_CHAIN {
            return Err(ChainError::TooDeep);
        }
        if let Some(slot) = seen.get_mut(usize::from(links)) {
            *slot = next;
        }
        at = next;
    }
    Ok(Chain { root: at, links })
}

/// Widens `pixels` pixels of `bpp` bytes each (1 gray, 2 gray + alpha, 3 RGB, 4 RGBA) stored at
/// the start of `buf` to RGBA8 in place, last pixel first. False, touching nothing, when `bpp`
/// is not 1 to 4 or `buf` is shorter than `pixels * 4`.
///
/// Correct in place because pixel `i` is read before its destination `[4i, 4i + 4)` is written,
/// and every pixel `j > i` (the only writers that can overlap `i`'s source, since
/// `bpp <= 4` puts the source end `(i + 1) * bpp` at or below `4 * (i + 1)`) was consumed earlier.
// Every index is below `pixels * 4 <= buf.len()` (checked first) and `i * bpp + bpp <= i * 4 + 4`.
#[allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
pub fn widen_in_place(buf: &mut [u8], pixels: usize, bpp: usize) -> bool {
    let Some(need) = pixels.checked_mul(4) else {
        return false;
    };
    if !(1..=4).contains(&bpp) || buf.len() < need {
        return false;
    }
    if bpp == 4 {
        return true;
    }
    let mut i = pixels;
    while i > 0 {
        i -= 1;
        let s = i * bpp;
        let px = match bpp {
            1 => [buf[s], buf[s], buf[s], 255],
            2 => [buf[s], buf[s], buf[s], buf[s + 1]],
            _ => [buf[s], buf[s + 1], buf[s + 2], 255],
        };
        buf[i * 4..i * 4 + 4].copy_from_slice(&px);
    }
    true
}

/// The next staging lease size when `held < needed` bytes are charged: the next multiple of
/// `step` above `held`, never past `max(loading_max, needed)` (so rounding cannot push a transfer
/// over the per-transfer cap, and a transfer that needs more than the cap is refused for what it
/// needs). Depends only on its arguments, so the same byte total is charged in the same
/// sequence however the bytes were sliced. A zero `step` jumps to the ceiling.
pub const fn staging_next(held: u64, needed: u64, step: u64, loading_max: u64) -> u64 {
    let ceiling = if loading_max > needed {
        loading_max
    } else {
        needed
    };
    let up = match held.checked_div(step) {
        Some(whole) => whole.saturating_add(1).saturating_mul(step),
        None => ceiling,
    };
    if up < ceiling {
        up
    } else {
        ceiling
    }
}
