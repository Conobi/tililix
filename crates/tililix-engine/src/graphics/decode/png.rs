//! The one-buffer PNG decoder.
//!
//! Order of work, so nothing output-sized exists before the checks: read the header, check the
//! dimensions and the output lease, allocate `width * height * 4` once, read the rows into the
//! front of it, widen in place. Data after the last row (surplus IDAT, a missing IEND) is ignored,
//! never inflated: it would cost CPU out of proportion to the input.

use super::{pixel_count, DecodeAnswer, DecodeError, CANCEL_POLL_ROWS, PNG_INTERNAL_LIMIT};
use crate::graphics::budget::{Lease, PixelBuf};
use crate::graphics::kernels::widen_in_place;
use crate::sync::atomic::{AtomicBool, Ordering};
use png::{BitDepth, ColorType, Decoder, DecodingError, Limits, Transformations};

/// Decodes `input` into RGBA8 using `lease` as the output charge.
pub(super) fn decode(input: &[u8], lease: Lease, cancel: &AtomicBool) -> DecodeAnswer {
    match decode_into(input, lease, cancel) {
        Ok(answer) => answer,
        Err(error) => DecodeAnswer::Failed(error),
    }
}

fn bad(error: DecodingError) -> DecodeError {
    match error {
        DecodingError::LimitsExceeded => DecodeError::TooLarge,
        _ => DecodeError::BadPng,
    }
}

fn decode_into(
    input: &[u8],
    lease: Lease,
    cancel: &AtomicBool,
) -> Result<DecodeAnswer, DecodeError> {
    let mut decoder = Decoder::new(input);
    decoder.set_limits(Limits {
        bytes: PNG_INTERNAL_LIMIT,
    });
    // `ALPHA` expands only paletted images in png 0.17.16: gray and RGB stay 1 and 3 bytes.
    decoder.set_transformations(
        Transformations::EXPAND | Transformations::ALPHA | Transformations::STRIP_16,
    );
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info().map_err(bad)?;

    let (width, height) = reader.info().size();
    let interlaced = reader.info().interlaced;
    let pixels = pixel_count(width, height).ok_or(DecodeError::TooLarge)?;
    let total = pixels.checked_mul(4).ok_or(DecodeError::TooLarge)?;
    if u64::try_from(total).map_or(true, |t| t > lease.bytes()) {
        return Err(DecodeError::TooLarge);
    }
    let (color, depth) = reader.output_color_type();
    if depth != BitDepth::Eight {
        return Err(DecodeError::Unsupported);
    }
    let bpp: usize = match color {
        ColorType::Grayscale => 1,
        ColorType::GrayscaleAlpha => 2,
        ColorType::Rgb => 3,
        ColorType::Rgba => 4,
        ColorType::Indexed => return Err(DecodeError::Unsupported),
    };
    let used = pixels.checked_mul(bpp).ok_or(DecodeError::TooLarge)?;
    let row = used.checked_div(usize::try_from(height).map_err(|_| DecodeError::TooLarge)?);
    let row = row.filter(|r| *r > 0).ok_or(DecodeError::TooLarge)?;

    // The one output-sized allocation.
    let mut buf = Vec::new();
    buf.try_reserve_exact(total)
        .map_err(|_| DecodeError::Internal)?;
    buf.resize(total, 0);
    let front = buf.get_mut(..used).ok_or(DecodeError::Internal)?;

    if interlaced {
        if reader.output_buffer_size() != used {
            return Err(DecodeError::Internal);
        }
        reader.next_frame(front).map_err(bad)?;
    } else {
        for (y, dst) in front.chunks_exact_mut(row).enumerate() {
            if y % CANCEL_POLL_ROWS == 0 && cancel.load(Ordering::Acquire) {
                return Err(DecodeError::Cancelled);
            }
            let line = reader.next_row().map_err(bad)?.ok_or(DecodeError::BadPng)?;
            if line.data().len() != row {
                return Err(DecodeError::BadPng);
            }
            dst.copy_from_slice(line.data());
        }
    }
    if !widen_in_place(&mut buf, pixels, bpp) {
        return Err(DecodeError::Internal);
    }
    let buf = PixelBuf::new(buf.into_boxed_slice(), lease).map_err(|_| DecodeError::TooLarge)?;
    Ok(DecodeAnswer::Pixels { width, height, buf })
}
