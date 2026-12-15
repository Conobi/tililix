//! Strict streaming base64 for graphics payloads.
//!
//! Standard alphabet only. A chunk may end anywhere, even inside a group of four: the carry
//! (0 to 3 characters) lives in the stream. `=` is accepted only as the last one or two
//! characters of the whole stream; an unpadded tail of two or three characters is accepted
//! by [`B64Stream::finish`]. Non-zero trailing bits are accepted, as by common decoders.

use crate::graphics::kernels::b64_max_decoded;

const INVALID: u8 = 0xFF;
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
static DECODE: [u8; 256] = decode_table();

// i < 64 = ALPHABET.len(), so both indexes are in range; the table has 256 entries.
#[allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
const fn decode_table() -> [u8; 256] {
    let mut table = [INVALID; 256];
    let mut i = 0;
    while i < 64 {
        table[ALPHABET[i] as usize] = i as u8;
        i += 1;
    }
    table
}

/// Why a payload is not valid base64.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum B64Error {
    /// A byte outside the standard alphabet (whitespace and URL-safe characters included).
    InvalidByte,
    /// `=` after fewer than two data characters, or padding left incomplete.
    MisplacedPadding,
    /// Data or more padding after a complete padded group.
    DataAfterPadding,
    /// The stream ended with one character of a group.
    TruncatedGroup,
}

/// A base64 decoder fed in slices of any size.
#[derive(Debug, Clone, Default)]
pub struct B64Stream {
    carry: [u8; 4],
    carry_len: u8,
    pads: u8,
    finished: bool,
}

impl B64Stream {
    /// A decoder at the start of a stream.
    pub fn new() -> B64Stream {
        B64Stream::default()
    }

    /// Upper bound of the bytes `n` more input bytes can add; used to charge before decoding.
    pub const fn max_decoded(n: usize) -> usize {
        b64_max_decoded(n)
    }

    /// Decodes `input`, appending to `out`. Bytes decoded before the first error stay in
    /// `out`: the caller must discard `out` and the stream after an error.
    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<(), B64Error> {
        for &byte in input {
            self.push(byte, out)?;
        }
        Ok(())
    }

    /// Ends the stream: the carry must be empty, or hold two or three characters (an
    /// unpadded tail), never one; padding, if started, must be complete.
    pub fn finish(mut self, out: &mut Vec<u8>) -> Result<(), B64Error> {
        if self.finished {
            return Ok(());
        }
        if self.pads > 0 {
            return Err(B64Error::MisplacedPadding);
        }
        match self.carry_len {
            0 => Ok(()),
            1 => Err(B64Error::TruncatedGroup),
            held => {
                self.emit(out, usize::from(held).saturating_sub(1));
                Ok(())
            }
        }
    }

    fn push(&mut self, byte: u8, out: &mut Vec<u8>) -> Result<(), B64Error> {
        if self.finished {
            return Err(B64Error::DataAfterPadding);
        }
        if byte == b'=' {
            return self.pad(out);
        }
        if self.pads > 0 {
            return Err(B64Error::DataAfterPadding);
        }
        let value = DECODE.get(usize::from(byte)).copied().unwrap_or(INVALID);
        if value == INVALID {
            return Err(B64Error::InvalidByte);
        }
        if let Some(slot) = self.carry.get_mut(usize::from(self.carry_len)) {
            *slot = value;
        }
        self.carry_len = self.carry_len.saturating_add(1);
        if self.carry_len == 4 {
            self.emit(out, 3);
        }
        Ok(())
    }

    fn pad(&mut self, out: &mut Vec<u8>) -> Result<(), B64Error> {
        let needed = match self.carry_len {
            2 => 2,
            3 => 1,
            _ => return Err(B64Error::MisplacedPadding),
        };
        self.pads = self.pads.saturating_add(1);
        if self.pads == needed {
            self.emit(out, usize::from(self.carry_len).saturating_sub(1));
            self.finished = true;
        }
        Ok(())
    }

    // Shifts by constants on 6-bit values widened to u32: no overflow is possible.
    #[allow(clippy::arithmetic_side_effects)]
    fn emit(&mut self, out: &mut Vec<u8>, bytes: usize) {
        let [c0, c1, c2, c3] = self.carry;
        let word =
            (u32::from(c0) << 18) | (u32::from(c1) << 12) | (u32::from(c2) << 6) | u32::from(c3);
        let [_, b0, b1, b2] = word.to_be_bytes();
        let all = [b0, b1, b2];
        out.extend_from_slice(all.get(..bytes).unwrap_or(&[]));
        self.carry = [0; 4];
        self.carry_len = 0;
    }
}
