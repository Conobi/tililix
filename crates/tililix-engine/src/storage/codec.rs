//! The compression seam of frozen blocks and the LZ4 codec behind it.

use super::block::MAX_BLOCK_PAYLOAD_BYTES;

/// Why a payload could not be unpacked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum CodecError {
    /// The input ended before the declared output was produced.
    Truncated,
    /// The declared or produced length is wrong, or above the block cap.
    BadLength,
    /// The input is not a valid packed payload.
    Corrupt,
    /// The output buffer could not be reserved.
    NoMemory,
}

/// Packs and unpacks block payloads. Implementations must be deterministic and must never
/// panic on any input; the engine treats every payload on disk or in memory as untrusted.
pub trait BlockCodec: Send + Sync {
    /// Replaces `out` with the packed form of `raw`, or leaves it empty when it cannot pack
    /// (input above the block cap, or the output buffer could not be reserved): the caller then
    /// keeps the raw payload. A non-empty result is never longer than `raw.len() + 1`.
    fn compress(&self, raw: &[u8], out: &mut Vec<u8>);

    /// Replaces `out` with exactly `expected_len` bytes, or leaves it empty and fails.
    /// `expected_len` is checked against the block cap before any allocation.
    fn decompress(
        &self,
        input: &[u8],
        expected_len: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), CodecError>;
}

const TAG_STORED: u8 = 0;
const TAG_LZ4: u8 = 1;

/// LZ4 block compression with a one-byte tag; incompressible data is stored with that one byte
/// of growth, so there is no failure path on compress.
#[derive(Clone, Copy, Default, Debug)]
pub struct Lz4Safe;

impl BlockCodec for Lz4Safe {
    fn compress(&self, raw: &[u8], out: &mut Vec<u8>) {
        out.clear();
        if raw.len() > MAX_BLOCK_PAYLOAD_BYTES {
            return;
        }
        // One fallible reserve covers both outcomes: the LZ4 bound is at least `raw.len()`, so
        // the stored form (tag plus the raw bytes) below also fits without growing.
        let bound = lz4_flex::block::get_maximum_output_size(raw.len()).saturating_add(1);
        if out.try_reserve_exact(bound).is_err() {
            return;
        }
        out.resize(bound, 0);
        let packed = out
            .get_mut(1..)
            .and_then(|dst| lz4_flex::block::compress_into(raw, dst).ok());
        if let Some(n) = packed.filter(|&n| n < raw.len()) {
            out.truncate(n.saturating_add(1));
            if let Some(tag) = out.first_mut() {
                *tag = TAG_LZ4;
            }
            return;
        }
        out.clear();
        out.push(TAG_STORED);
        out.extend_from_slice(raw);
    }

    fn decompress(
        &self,
        input: &[u8],
        expected_len: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), CodecError> {
        out.clear();
        if expected_len > MAX_BLOCK_PAYLOAD_BYTES {
            return Err(CodecError::BadLength);
        }
        let (&tag, body) = input.split_first().ok_or(CodecError::Truncated)?;
        match tag {
            TAG_STORED => {
                if body.len() != expected_len {
                    return Err(if body.len() < expected_len {
                        CodecError::Truncated
                    } else {
                        CodecError::BadLength
                    });
                }
                out.try_reserve_exact(expected_len)
                    .map_err(|_| CodecError::NoMemory)?;
                out.extend_from_slice(body);
                Ok(())
            }
            TAG_LZ4 => {
                out.try_reserve_exact(expected_len)
                    .map_err(|_| CodecError::NoMemory)?;
                out.resize(expected_len, 0);
                let result = lz4_flex::block::decompress_into(body, out);
                match result {
                    Ok(n) if n == expected_len => Ok(()),
                    Ok(_) => {
                        out.clear();
                        Err(CodecError::BadLength)
                    }
                    Err(e) => {
                        out.clear();
                        Err(match e {
                            lz4_flex::block::DecompressError::OutputTooSmall { .. } => {
                                CodecError::BadLength
                            }
                            lz4_flex::block::DecompressError::ExpectedAnotherByte => {
                                CodecError::Truncated
                            }
                            _ => CodecError::Corrupt,
                        })
                    }
                }
            }
            _ => Err(CodecError::Corrupt),
        }
    }
}
