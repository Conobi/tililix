//! zstd behind the search store's [`Codec`] trait.
//!
//! Compression contexts are large and costly to create, so they come from
//! two process-wide slots of each kind: a pane that finds both taken waits
//! for one instead of allocating a third. Level 1, no dictionary: the
//! copy favours speed, and chunks are alike enough that the ratio holds.

use parking_lot::Mutex;
use std::io;
use tililix_core::search::store::{Codec, CodecError};
use zstd::bulk::{Compressor, Decompressor};

const LEVEL: i32 = 1;
const SLOTS: usize = 2;

/// [`SLOTS`] lazily created contexts, each behind its own lock: a caller
/// takes a free one, or waits for the first when all are busy.
struct Slots<T>([Mutex<Option<T>>; SLOTS]);

impl<T> Slots<T> {
    const fn new() -> Self {
        Slots([const { Mutex::new(None) }; SLOTS])
    }

    /// Runs `f` on a context, making it with `make` the first time its slot
    /// is used. A failed creation is [`CodecError::Alloc`] and leaves the
    /// slot empty.
    fn with<R>(
        &self,
        make: fn() -> io::Result<T>,
        f: impl FnOnce(&mut T) -> R,
    ) -> Result<R, CodecError> {
        let mut slot =
            (self.0.iter().find_map(|s| s.try_lock())).unwrap_or_else(|| self.0[0].lock());
        if slot.is_none() {
            *slot = Some(make().map_err(|_| CodecError::Alloc)?);
        }
        Ok(f(slot.as_mut().expect("filled above")))
    }
}

static COMPRESSORS: Slots<Compressor<'static>> = Slots::new();
static DECOMPRESSORS: Slots<Decompressor<'static>> = Slots::new();

/// The zstd codec; a zero-size handle on the shared context slots.
#[derive(Debug, Default, Clone, Copy)]
pub struct ZstdCodec;

impl Codec for ZstdCodec {
    fn compress(&mut self, plain: &[u8], out: &mut Vec<u8>) -> Result<(), CodecError> {
        // `compress_to_buffer` writes from the start of its buffer, so only
        // an empty `out` can take the frame directly.
        let mut staged = Vec::new();
        let dst = if out.is_empty() {
            &mut *out
        } else {
            &mut staged
        };
        dst.try_reserve(zstd::zstd_safe::compress_bound(plain.len()))
            .map_err(|_| CodecError::Alloc)?;
        // The bound leaves room for any input, so a failure here is the
        // context running out of memory.
        COMPRESSORS
            .with(
                || Compressor::new(LEVEL),
                |ctx| ctx.compress_to_buffer(plain, dst),
            )?
            .map_err(|_| CodecError::Alloc)?;
        out.extend_from_slice(&staged);
        Ok(())
    }

    fn decompress(
        &mut self,
        frame: &[u8],
        plain_len: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), CodecError> {
        // Like compression, decoding writes from the buffer's start.
        let mut staged = Vec::new();
        let dst = if out.is_empty() {
            &mut *out
        } else {
            &mut staged
        };
        dst.try_reserve(plain_len).map_err(|_| CodecError::Alloc)?;
        // Capacity caps the output: a frame claiming more than `plain_len`
        // fails instead of growing the buffer.
        let done = DECOMPRESSORS.with(Decompressor::new, |ctx| {
            ctx.decompress_to_buffer(frame, dst)
        })?;
        if done.map_or(true, |n| n != plain_len) {
            dst.clear();
            return Err(CodecError::Corrupt);
        }
        out.extend_from_slice(&staged);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tililix_core::search::store::{DecodeError, Store};

    fn sample(n: u64) -> Vec<u8> {
        (0..n).fold(Vec::new(), |mut v, i| {
            v.extend_from_slice(format!("{i:08} log line payload payload\n").as_bytes());
            v
        })
    }

    #[test]
    fn zstd_roundtrip_and_shared_contexts() {
        let plain = sample(5000);
        let mut codec = ZstdCodec;
        let mut frame = vec![7u8; 3];
        codec.compress(&plain, &mut frame).expect("compress");
        assert_eq!(&frame[..3], &[7, 7, 7], "appends, never overwrites");
        assert!(frame.len() - 3 < plain.len() / 4, "text compresses well");
        let mut out = b"keep".to_vec();
        codec
            .decompress(&frame[3..], plain.len(), &mut out)
            .expect("decompress");
        assert_eq!(&out[..4], b"keep");
        assert_eq!(&out[4..], &plain[..]);

        // Empty input round-trips too.
        let mut empty = Vec::new();
        codec.compress(&[], &mut empty).expect("compress empty");
        let mut out = Vec::new();
        codec.decompress(&empty, 0, &mut out).expect("decompress");
        assert!(out.is_empty());

        // More threads than contexts: all finish.
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let plain = sample(200 + t);
                std::thread::spawn(move || {
                    let mut codec = ZstdCodec;
                    for _ in 0..20 {
                        let mut frame = Vec::new();
                        codec.compress(&plain, &mut frame).expect("compress");
                        let mut out = Vec::new();
                        codec
                            .decompress(&frame, plain.len(), &mut out)
                            .expect("decompress");
                        assert_eq!(out, plain);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("worker");
        }
    }

    #[test]
    fn zstd_bad_frames_are_corrupt_not_a_panic() {
        let plain = sample(100);
        let mut codec = ZstdCodec;
        let mut frame = Vec::new();
        codec.compress(&plain, &mut frame).expect("compress");
        let mut out = Vec::new();
        for bad in [&b""[..], &b"not a frame"[..], &frame[..frame.len() / 2]] {
            assert_eq!(
                codec.decompress(bad, plain.len(), &mut out),
                Err(CodecError::Corrupt)
            );
        }
        // A frame that decodes to more or less than the recorded length.
        for len in [plain.len() - 1, plain.len() + 1] {
            assert_eq!(
                codec.decompress(&frame, len, &mut out),
                Err(CodecError::Corrupt)
            );
        }
        assert!(out.is_empty(), "failures leave nothing behind");
        // The context survives: a good frame still decodes.
        codec
            .decompress(&frame, plain.len(), &mut out)
            .expect("still works");
    }

    #[test]
    fn zstd_decode_error_rereads_once_then_gives_up() {
        let mut codec = ZstdCodec;
        let mut store = Store::new(usize::MAX);
        let text = |ids: std::ops::Range<u64>| {
            ids.fold(Vec::new(), |mut v, i| {
                v.extend_from_slice(format!("{i:08} {}\n", "x".repeat(90)).as_bytes());
                v
            })
        };
        store
            .append_lines(0, &text(0..2000), &mut codec)
            .expect("append");
        let lines = store.chunk(0).first_line()
            ..store.chunk(0).first_line() + store.chunk(0).lines() as u64;
        let mut out = Vec::new();
        store.decode_chunk(0, &mut codec, &mut out).expect("intact");

        assert!(store.corrupt_frame(0), "the chunk is packed");
        out.clear();
        assert_eq!(
            store.decode_chunk(0, &mut codec, &mut out),
            Err(DecodeError::Reread)
        );
        assert!(out.is_empty());
        assert_eq!(store.pending_reread(), Some(lines.clone()));

        store
            .splice(lines.clone(), &text(lines.clone()), &mut codec)
            .expect("re-read");
        store.decode_chunk(0, &mut codec, &mut out).expect("healed");

        assert!(store.corrupt_frame(0));
        out.clear();
        assert_eq!(
            store.decode_chunk(0, &mut codec, &mut out),
            Err(DecodeError::GivenUp)
        );
        assert_eq!(store.pending_reread(), None);
    }
}
