//! Pure decoding, run by a host worker with no terminal lock held: PNG, zlib and RGB widening.
//!
//! A [`DecodeJob`] owns everything the worker touches, leases included. Dropping it, wherever
//! and whenever, releases them.

use std::cell::Cell;

use crate::graphics::budget::{Lease, PixelBuf};
use crate::sync::atomic::{AtomicBool, Ordering};
use crate::sync::Arc;

mod inflate;
mod png;

/// Largest image side, as `GraphicsLimits::image_side` (a test pins the two together).
pub const MAX_SIDE: u32 = 10_000;
/// Largest pixel count, as `GraphicsLimits::image_pixels`.
pub const MAX_PIXELS: u64 = 64_000_000;
/// Heap the PNG crate may use for its own buffers, on top of the output buffer.
pub const PNG_INTERNAL_LIMIT: usize = 24 * 1024 * 1024;
/// Rows between two cancel polls of a non-interlaced PNG.
pub const CANCEL_POLL_ROWS: usize = 64;
/// Bytes of inflate output per step, and the size of the wrapping dictionary.
pub const INFLATE_STEP: usize = 65_536;
/// Pixels widened between two cancel polls.
pub const WIDEN_BLOCK: usize = 65_536;

/// What a decode job does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeKind {
    /// PNG to RGBA8.
    Png,
    /// zlib inflate producing at most `limit` bytes.
    Zlib {
        /// Largest output in bytes; the job's `output_lease` pays for it.
        limit: u64,
    },
    /// 3-byte RGB to RGBA8.
    WidenRgb {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
    },
}

/// A decode run on a host worker. `input` is moved, never copied.
#[derive(Debug)]
pub struct DecodeJob {
    /// The work.
    pub kind: DecodeKind,
    /// Input bytes.
    pub input: Vec<u8>,
    /// Pays for `input`; released when the worker drops the input.
    pub input_lease: Lease,
    /// Pays for the output; becomes the lease of the answer's buffer.
    pub output_lease: Lease,
    /// Set by a cancel; [`run`] polls it and returns [`DecodeError::Cancelled`].
    pub cancel: Arc<AtomicBool>,
}

/// Why a decode failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Invalid, truncated or over-long PNG.
    BadPng,
    /// A side, the pixel count or the output lease was exceeded; nothing was allocated.
    TooLarge,
    /// A PNG output this decoder does not widen.
    Unsupported,
    /// Invalid zlib stream, or output past the limit.
    Inflate,
    /// The cancel flag was set.
    Cancelled,
    /// A bug or a panic caught by the worker.
    Internal,
}

/// The host's answer to a decode job.
#[derive(Debug)]
pub enum DecodeAnswer {
    /// RGBA8 pixels; the buffer holds the job's `output_lease`.
    Pixels {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
        /// The pixels.
        buf: PixelBuf,
    },
    /// Inflated bytes and the job's `output_lease`.
    Bytes {
        /// The bytes.
        buf: Vec<u8>,
        /// Pays for the output reservation.
        lease: Lease,
    },
    /// Failure; the leases were released by the worker's drop.
    Failed(DecodeError),
}

/// `width * height` when both are in `1..=MAX_SIDE` and the product is at most `MAX_PIXELS`.
pub(crate) fn pixel_count(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if pixels > MAX_PIXELS {
        return None;
    }
    usize::try_from(pixels).ok()
}

thread_local! {
    static RUNS: Cell<u64> = const { Cell::new(0) };
}

/// How many times [`run`] was called on this thread. The tests of "no decode under the lock"
/// assert that the thread holding the terminal lock never calls it.
#[doc(hidden)]
pub fn runs_on_this_thread() -> u64 {
    RUNS.with(Cell::get)
}

/// Runs one job: pure and total, bytes in, bytes out, no allocation above the output lease.
/// Polls `job.cancel` (inflate every 64 KiB, widening every 64 Ki pixels) and returns
/// [`DecodeError::Cancelled`]. The input and its lease are dropped before this returns, so the
/// peak is the compressed input plus the output, never more.
pub fn run(job: DecodeJob) -> DecodeAnswer {
    RUNS.with(|runs| runs.set(runs.get().saturating_add(1)));
    let DecodeJob {
        kind,
        input,
        input_lease,
        output_lease,
        cancel,
    } = job;
    let answer = if cancel.load(Ordering::Acquire) {
        DecodeAnswer::Failed(DecodeError::Cancelled)
    } else {
        match kind {
            DecodeKind::Png => png::decode(&input, output_lease, &cancel),
            DecodeKind::Zlib { limit } => inflate::inflate(&input, limit, output_lease, &cancel),
            DecodeKind::WidenRgb { width, height } => {
                widen(&input, width, height, output_lease, &cancel)
            }
        }
    };
    drop(input);
    drop(input_lease);
    answer
}

/// 3-byte RGB to RGBA8 into a fresh buffer, from the input, never in place.
fn widen(input: &[u8], width: u32, height: u32, lease: Lease, cancel: &AtomicBool) -> DecodeAnswer {
    let Some(pixels) = pixel_count(width, height) else {
        return DecodeAnswer::Failed(DecodeError::TooLarge);
    };
    let (Some(source), Some(total)) = (pixels.checked_mul(3), pixels.checked_mul(4)) else {
        return DecodeAnswer::Failed(DecodeError::TooLarge);
    };
    if u64::try_from(total).map_or(true, |t| t > lease.bytes()) {
        return DecodeAnswer::Failed(DecodeError::TooLarge);
    }
    if input.len() != source {
        return DecodeAnswer::Failed(DecodeError::Internal);
    }
    let mut out = Vec::new();
    if out.try_reserve_exact(total).is_err() {
        return DecodeAnswer::Failed(DecodeError::Internal);
    }
    out.resize(total, 0);
    for (src, dst) in input
        .chunks(WIDEN_BLOCK * 3)
        .zip(out.chunks_mut(WIDEN_BLOCK * 4))
    {
        if cancel.load(Ordering::Acquire) {
            return DecodeAnswer::Failed(DecodeError::Cancelled);
        }
        for (s, d) in src.chunks_exact(3).zip(dst.chunks_exact_mut(4)) {
            if let ([r, g, b], [dr, dg, db, da]) = (s, d) {
                (*dr, *dg, *db, *da) = (*r, *g, *b, 255);
            }
        }
    }
    match PixelBuf::new(out.into_boxed_slice(), lease) {
        Ok(buf) => DecodeAnswer::Pixels { width, height, buf },
        Err(_) => DecodeAnswer::Failed(DecodeError::TooLarge),
    }
}
