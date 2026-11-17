//! Shared test doubles of the search modules: a codec and a seeded generator.

use super::store::{Codec, CodecError};

/// Stores text as it is.
#[derive(Debug, Default, Clone, Copy)]
pub struct IdentityCodec;

impl Codec for IdentityCodec {
    fn compress(&mut self, plain: &[u8], out: &mut Vec<u8>) -> Result<(), CodecError> {
        out.extend_from_slice(plain);
        Ok(())
    }

    fn decompress(&mut self, frame: &[u8], _: usize, out: &mut Vec<u8>) -> Result<(), CodecError> {
        out.extend_from_slice(frame);
        Ok(())
    }
}

/// Reversible XOR codec, so packed frames differ from plain text; the
/// counters switch on the failure paths.
#[derive(Debug, Default)]
pub struct TestCodec {
    /// Compressions that fail with an allocation error before it works again.
    pub fail_compress: u32,
    /// Every decompression reports a corrupt frame.
    pub corrupt: bool,
}

impl Codec for TestCodec {
    fn compress(&mut self, plain: &[u8], out: &mut Vec<u8>) -> Result<(), CodecError> {
        if self.fail_compress > 0 {
            self.fail_compress -= 1;
            return Err(CodecError::Alloc);
        }
        out.extend(plain.iter().map(|b| b ^ 0x55));
        Ok(())
    }

    fn decompress(&mut self, frame: &[u8], _: usize, out: &mut Vec<u8>) -> Result<(), CodecError> {
        if self.corrupt {
            return Err(CodecError::Corrupt);
        }
        out.extend(frame.iter().map(|b| b ^ 0x55));
        Ok(())
    }
}

/// Small deterministic xorshift generator.
pub struct Rng(u64);

impl Rng {
    /// The same `seed` always gives the same sequence.
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    /// The next 64 bits.
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A value in `0..n`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}
