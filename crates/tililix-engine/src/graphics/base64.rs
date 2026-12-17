//! Strict streaming base64 for graphics payloads.
//!
//! Standard alphabet only; a decoder built with `skipping_whitespace` also skips ASCII whitespace. A chunk may end anywhere, even inside a group of four: the carry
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
    /// A byte outside the standard alphabet (whitespace included, unless the decoder skips it, and URL-safe characters).
    InvalidByte,
    /// `=` after fewer than two data characters, or padding left incomplete.
    MisplacedPadding,
    /// Data or more padding after a complete padded group.
    DataAfterPadding,
    /// The stream ended with one character of a group.
    TruncatedGroup,
}

/// The bytes a payload may carry between characters: space, tab, line feed, form feed, carriage return.
pub(crate) fn is_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0c | b'\r')
}

/// A base64 decoder fed in slices of any size.
#[derive(Debug, Clone, Default)]
pub struct B64Stream {
    carry: [u8; 4],
    carry_len: u8,
    pads: u8,
    finished: bool,
    skip_whitespace: bool,
}

impl B64Stream {
    /// A strict decoder at the start of a stream: any byte outside the alphabet is an error.
    pub fn new() -> B64Stream {
        B64Stream::default()
    }

    /// A decoder that skips ASCII whitespace between characters, as libghostty's graphics decoder does.
    pub fn skipping_whitespace() -> B64Stream {
        B64Stream {
            skip_whitespace: true,
            ..B64Stream::default()
        }
    }

    /// Upper bound of the bytes `n` more input bytes can add; used to charge before decoding.
    pub const fn max_decoded(n: usize) -> usize {
        b64_max_decoded(n)
    }

    /// Decodes `input`, appending to `out`. Bytes decoded before the first error stay in
    /// `out`: the caller must discard `out` and the stream after an error.
    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<(), B64Error> {
        let mut rest = input;
        while let Some((&byte, tail)) = rest.split_first() {
            if self.at_group_start() {
                let done = Self::decode_quads(rest, out);
                if done > 0 {
                    rest = rest.get(done..).unwrap_or(&[]);
                    continue;
                }
            }
            if self.skip_whitespace && is_whitespace(byte) {
                // A whole run at once, before the bulk path is tried again.
                let run = rest.iter().take_while(|b| is_whitespace(**b)).count();
                rest = rest.get(run..).unwrap_or(&[]);
                continue;
            }
            // Group boundary, padding, a short tail or a bad byte: one byte at a time.
            self.push(byte, out)?;
            rest = tail;
        }
        Ok(())
    }

    /// No group in progress and no padding seen: whole quads can be decoded in bulk.
    fn at_group_start(&self) -> bool {
        self.carry_len == 0 && self.pads == 0 && !self.finished
    }

    /// Decodes the leading run of valid four-character groups of `input` into `out`, returning
    /// the bytes of input used. Stops before the first group holding a non-alphabet byte
    /// (`=` included), so the byte-wise path sees it and reports it.
    // Shifts by constants on 6-bit values widened to u32: no overflow is possible.
    #[allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
    fn decode_quads(input: &[u8], out: &mut Vec<u8>) -> usize {
        let (quads, _) = input.as_chunks::<4>();
        // The bulk path only fills room the caller reserved: a group that turns out to be padding
        // or invalid cannot make the buffer grow, and what does not fit goes byte by byte.
        let room = out.capacity().saturating_sub(out.len()) / 3;
        let quads = quads.get(..room.min(quads.len())).unwrap_or(&[]);
        let mut done = 0usize;
        // The first groups append one by one: whitespace-wrapped input ends a run after a group or
        // two, and a stack block costs more to set up than such a run can save.
        let lead = quads.len().min(4);
        {
            for quad in quads.iter().take(lead) {
                let v = quad.map(|b| DECODE[usize::from(b)]);
                if (v[0] | v[1] | v[2] | v[3]) & 0x80 != 0 {
                    break;
                }
                let word = (u32::from(v[0]) << 18)
                    | (u32::from(v[1]) << 12)
                    | (u32::from(v[2]) << 6)
                    | u32::from(v[3]);
                let [_, b0, b1, b2] = word.to_be_bytes();
                out.extend_from_slice(&[b0, b1, b2]);
                done += 1;
            }
            if done < lead || lead == quads.len() {
                return done.saturating_mul(4);
            }
        }
        let quads = quads.get(lead..).unwrap_or(&[]);
        // Groups are decoded into a stack block and appended once per block, so the work follows
        // what is decoded, never the length of the input left, however often whitespace stops the
        // bulk path.
        for block in quads.chunks(64) {
            let mut buf = [0u8; 192];
            let mut n = 0usize;
            for quad in block {
                // A u8 indexes the 256-entry table, so there is no bounds check.
                let v = quad.map(|b| DECODE[usize::from(b)]);
                if (v[0] | v[1] | v[2] | v[3]) & 0x80 != 0 {
                    break;
                }
                let word = (u32::from(v[0]) << 18)
                    | (u32::from(v[1]) << 12)
                    | (u32::from(v[2]) << 6)
                    | u32::from(v[3]);
                let [_, b0, b1, b2] = word.to_be_bytes();
                buf[n * 3] = b0;
                buf[n * 3 + 1] = b1;
                buf[n * 3 + 2] = b2;
                n += 1;
            }
            out.extend_from_slice(&buf[..n * 3]);
            done += n;
            if n < block.len() {
                break;
            }
        }
        done.saturating_mul(4)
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
        // A graphics payload may be wrapped by whitespace.
        if self.skip_whitespace && is_whitespace(byte) {
            return Ok(());
        }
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

#[cfg(test)]
mod tests {
    use super::{B64Error, B64Stream, ALPHABET, DECODE, INVALID};
    use proptest::prelude::*;

    /// The byte-at-a-time decoder the quad fast path replaced, kept as the reference.
    #[derive(Default)]
    struct ByteWise {
        carry: [u8; 4],
        carry_len: u8,
        pads: u8,
        finished: bool,
    }

    impl ByteWise {
        fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<(), B64Error> {
            for &byte in input {
                self.push(byte, out)?;
            }
            Ok(())
        }

        fn finish(mut self, out: &mut Vec<u8>) -> Result<(), B64Error> {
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
                    self.emit(out, usize::from(held) - 1);
                    Ok(())
                }
            }
        }

        fn push(&mut self, byte: u8, out: &mut Vec<u8>) -> Result<(), B64Error> {
            if self.finished {
                return Err(B64Error::DataAfterPadding);
            }
            if byte == b'=' {
                let needed = match self.carry_len {
                    2 => 2,
                    3 => 1,
                    _ => return Err(B64Error::MisplacedPadding),
                };
                self.pads += 1;
                if self.pads == needed {
                    self.emit(out, usize::from(self.carry_len) - 1);
                    self.finished = true;
                }
                return Ok(());
            }
            if self.pads > 0 {
                return Err(B64Error::DataAfterPadding);
            }
            let value = DECODE[usize::from(byte)];
            if value == INVALID {
                return Err(B64Error::InvalidByte);
            }
            self.carry[usize::from(self.carry_len)] = value;
            self.carry_len += 1;
            if self.carry_len == 4 {
                self.emit(out, 3);
            }
            Ok(())
        }

        fn emit(&mut self, out: &mut Vec<u8>, bytes: usize) {
            let [c0, c1, c2, c3] = self.carry;
            let word = (u32::from(c0) << 18)
                | (u32::from(c1) << 12)
                | (u32::from(c2) << 6)
                | u32::from(c3);
            let [_, b0, b1, b2] = word.to_be_bytes();
            out.extend_from_slice(&[b0, b1, b2][..bytes]);
            self.carry = [0; 4];
            self.carry_len = 0;
        }
    }

    /// Input that is mostly alphabet characters; when `noisy`, padding and stray bytes are mixed in,
    /// otherwise zero to two `=` end it.
    fn payload() -> impl Strategy<Value = Vec<u8>> {
        (
            prop::collection::vec((0u8..24, any::<u8>()), 0..300),
            0usize..3,
            any::<bool>(),
        )
            .prop_map(|(raw, pads, noisy)| {
                let mut out: Vec<u8> = raw
                    .into_iter()
                    .map(|(sel, b)| match sel {
                        20 if noisy => b'=',
                        21..=23 if noisy => b,
                        _ => ALPHABET[usize::from(b % 64)],
                    })
                    .collect();
                if !noisy {
                    out.extend(std::iter::repeat_n(b'=', pads));
                }
                out
            })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]

        #[test]
        fn the_quad_path_matches_the_byte_wise_decoder(
            data in payload(),
            cuts in prop::collection::vec(0usize..320, 0..8),
            reserve in 0usize..400,
        ) {
            let mut cuts: Vec<usize> = cuts.into_iter().map(|c| c.min(data.len())).collect();
            cuts.sort_unstable();
            let (mut fast, mut slow) = (B64Stream::new(), ByteWise::default());
            // The bulk path fills reserved room only: with room for every input byte it must never
            // regrow the buffer, whatever the input holds.
            let (mut fast_out, mut slow_out) = (Vec::with_capacity(reserve), Vec::new());
            let capacity = fast_out.capacity();
            let mut from = 0;
            let mut verdict = Ok(());
            for end in cuts.into_iter().chain([data.len()]) {
                let piece = &data[from..end];
                from = end;
                let (a, b) = (fast.feed(piece, &mut fast_out), slow.feed(piece, &mut slow_out));
                prop_assert_eq!(a, b);
                prop_assert_eq!(&fast_out, &slow_out);
                if reserve >= data.len() {
                    prop_assert_eq!(fast_out.capacity(), capacity);
                }
                if a.is_err() {
                    verdict = a;
                    break;
                }
            }
            if verdict.is_ok() {
                prop_assert_eq!(fast.finish(&mut fast_out), slow.finish(&mut slow_out));
                prop_assert_eq!(&fast_out, &slow_out);
            }
        }
    }
}
