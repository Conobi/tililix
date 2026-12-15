//! Kani proofs for the block format primitives. Run in a batch by `scripts/kani-check.sh`;
//! compiled only under `cfg(kani)`, through `storage::block::varint`. Each harness states its bounds and why
//! they suffice.
#![allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

use super::*;
use crate::storage::block::decode::parse_run;

/// `encode_varint` then `read_varint` returns the value and the exact byte count for every `u32`.
///
/// Property: varint-canonical-form. Bounds: at most 5 bytes: LEB128 of a `u32` needs no more, so
/// the unwinding bound is the format's own size, not a cut.
#[kani::proof]
#[kani::unwind(7)]
fn block_varint_roundtrip() {
    let v: u32 = kani::any();
    let mut out = Vec::new();
    encode_varint(v, &mut out);
    assert!(out.len() <= 5);
    let (back, used) = read_varint(&out).expect("canonical");
    assert_eq!(back, v);
    assert_eq!(used, out.len());
    kani::cover!(v == 0, "zero");
    kani::cover!(out.len() == 1 && v > 0, "a one-byte value");
    kani::cover!(out.len() == 5, "five bytes");
    kani::cover!();
}

/// `read_varint` on any buffer of 0 to 5 bytes returns `None` or a value whose canonical
/// encoding is exactly the consumed prefix: no overlong or over-32-bit form is accepted, and
/// never more bytes than the buffer holds.
///
/// Property: varint-canonical-form. Bounds: 5 bytes, the longest legal varint; a sixth byte can
/// never be read, which the harness checks by `used <= len`.
#[kani::proof]
#[kani::unwind(7)]
fn block_varint_reject() {
    let all: [u8; 5] = kani::any();
    let len: usize = kani::any_where(|n: &usize| *n <= 5);
    let buf = &all[..len];
    let got = read_varint(buf);
    if let Some((v, used)) = got {
        assert!(used <= len);
        let mut again = Vec::new();
        encode_varint(v, &mut again);
        assert_eq!(&again[..], &buf[..used]);
    }
    kani::cover!(got.is_some(), "a valid prefix exists");
    kani::cover!(len == 0, "an empty buffer is refused");
    kani::cover!(
        got.is_none() && len == 5,
        "a full-length buffer is refused (overlong or over 32 bits)"
    );
    kani::cover!(
        got.is_none() && len > 0 && len < 5,
        "a truncated buffer is refused"
    );
    kani::cover!();
}

/// Initially (no previous run): `parse_run` fails or yields `start < cells`, `idx <= palette_len`
/// and at most 10 bytes used.
///
/// Property: run-record-bounds (initial half of the pair). Bounds: 12 bytes hold two maximal
/// varints (5 bytes each) plus slack; `parse_run` reads no further, so a longer buffer is the
/// same read.
#[kani::proof]
#[kani::unwind(7)]
fn block_parse_run_first() {
    let buf: [u8; 12] = kani::any();
    let cells: u32 = kani::any();
    let palette_len: u32 = kani::any();
    let got = parse_run(&buf, None, cells, palette_len);
    if let Some((run, used)) = got {
        assert!(run.start < cells);
        assert!(run.idx <= palette_len);
        assert!(used <= 10);
    }
    kani::cover!(got.is_some(), "a first run parses");
    kani::cover!(
        got.is_none() && read_varint(&buf).is_some_and(|(s, _)| s >= cells),
        "a start outside the line is refused"
    );
    kani::cover!(
        got.is_none() && read_varint(&buf).is_some_and(|(s, _)| s < cells),
        "an index above the palette is refused"
    );
    kani::cover!();
}

/// One step: from any previous start `p < cells` (the invariant of a parsed line), `parse_run`
/// fails or yields `p < start < cells` and `idx <= palette_len`.
///
/// Property: run-record-bounds (step half of the pair). Bounds: as `block_parse_run_first`.
#[kani::proof]
#[kani::unwind(7)]
fn block_parse_run_next() {
    let buf: [u8; 12] = kani::any();
    let cells: u32 = kani::any();
    let palette_len: u32 = kani::any();
    let prev: u32 = kani::any_where(|p: &u32| *p < cells);
    kani::cover!(
        prev.checked_add(1).is_some_and(|n| n < cells),
        "the assumed invariant leaves room for a next run"
    );
    let got = parse_run(&buf, Some(prev), cells, palette_len);
    if let Some((run, used)) = got {
        assert!(run.start > prev);
        assert!(run.start < cells);
        assert!(run.idx <= palette_len);
        assert!(used <= 10);
    }
    kani::cover!(got.is_some(), "a continued run parses");
    kani::cover!(got.is_none() && buf[0] == 0, "a zero delta is refused");
    kani::cover!();
}
