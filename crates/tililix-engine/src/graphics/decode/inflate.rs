//! Bounded zlib inflate: one reserved output, a 64 KiB wrapping dictionary, a cancel poll per step.

use super::{DecodeAnswer, DecodeError, INFLATE_STEP};
use crate::graphics::budget::Lease;
use crate::sync::atomic::{AtomicBool, Ordering};
use miniz_oxide::inflate::core::{decompress, inflate_flags, DecompressorOxide};
use miniz_oxide::inflate::TINFLStatus;

/// Inflates `input` into at most `limit` bytes; `lease` (which must cover `limit`) comes back with
/// the bytes. A stream that wants to produce one byte more than `limit` is `Inflate`: that is the
/// bomb stopping at the size the command declared.
pub(super) fn inflate(input: &[u8], limit: u64, lease: Lease, cancel: &AtomicBool) -> DecodeAnswer {
    match inflate_into(input, limit, &lease, cancel) {
        Ok(buf) => DecodeAnswer::Bytes { buf, lease },
        Err(error) => DecodeAnswer::Failed(error),
    }
}

fn inflate_into(
    input: &[u8],
    limit: u64,
    lease: &Lease,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, DecodeError> {
    if lease.bytes() < limit {
        return Err(DecodeError::TooLarge);
    }
    let limit = usize::try_from(limit).map_err(|_| DecodeError::TooLarge)?;
    let mut out = Vec::new();
    out.try_reserve_exact(limit)
        .map_err(|_| DecodeError::Internal)?;
    let mut dict = vec![0_u8; INFLATE_STEP];
    let mut state = Box::new(DecompressorOxide::new());
    let (mut read, mut pos) = (0_usize, 0_usize);
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(DecodeError::Cancelled);
        }
        let rest = input.get(read..).unwrap_or(&[]);
        let (status, used, wrote) = decompress(
            &mut state,
            rest,
            &mut dict,
            pos,
            inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER,
        );
        read = read.saturating_add(used);
        let end = pos.saturating_add(wrote);
        let piece = dict.get(pos..end).ok_or(DecodeError::Internal)?;
        if out.len().saturating_add(piece.len()) > limit {
            return Err(DecodeError::Inflate);
        }
        out.extend_from_slice(piece);
        // The dictionary length is a power of two: wrapping is a mask.
        pos = end & (INFLATE_STEP - 1);
        match status {
            TINFLStatus::Done => {
                // Trim here, on the worker: the engine turns this into a boxed slice under its lock.
                out.shrink_to_fit();
                return Ok(out);
            }
            TINFLStatus::HasMoreOutput if used > 0 || wrote > 0 => {}
            _ => return Err(DecodeError::Inflate),
        }
    }
}
