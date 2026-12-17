//! The one-pass text scan against its definition, the `Printable` prefix and the `Text` carrier.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::unicode::{printable_ascii_prefix, scan, Printable, Text};

/// The definition: the first control or DEL, the first byte >= 0x80 before it, and any 0xC2 between them.
fn reference(run: &[u8]) -> (usize, usize, bool) {
    let ctl = run
        .iter()
        .position(|&b| b < 0x20 || b == 0x7F)
        .unwrap_or(run.len());
    let ascii = run[..ctl].iter().position(|&b| b >= 0x80).unwrap_or(ctl);
    (ctl, ascii, run[ascii..ctl].contains(&0xC2))
}

fn got(run: &[u8]) -> (usize, usize, bool) {
    let s = scan(run);
    (s.ctl(), s.ascii_len(), s.maybe_c1())
}

const PROBES: [u8; 10] = [0x00, 0x1F, 0x20, 0x7E, 0x7F, 0x80, 0xBF, 0xC2, 0xE2, 0xFF];

#[test]
fn one_probe_byte_at_every_position_length_and_alignment() {
    // Key mutation: the ASCII prefix comes out one byte too long.
    for len in 0..=48usize {
        for offset in 0..8usize {
            for filler in [b'a', 0xA9] {
                let mut buf = vec![filler; offset + len];
                for at in 0..len {
                    for v in 0..=255u8 {
                        buf[offset + at] = v;
                        let run = &buf[offset..];
                        assert_eq!(
                            got(run),
                            reference(run),
                            "len {len} off {offset} at {at} v {v:#x} filler {filler:#x}"
                        );
                    }
                    buf[offset + at] = filler;
                }
            }
        }
    }
}

#[test]
fn two_probe_bytes_at_every_pair_of_positions() {
    for len in 0..=48usize {
        for offset in [0usize, 3] {
            for filler in [b'a', 0xA9] {
                for p in 0..len {
                    for q in p + 1..len {
                        for &a in &PROBES {
                            for &b in &PROBES {
                                let mut buf = vec![filler; offset + len];
                                buf[offset + p] = a;
                                buf[offset + q] = b;
                                let run = &buf[offset..];
                                assert_eq!(
                                    got(run),
                                    reference(run),
                                    "len {len} p {p} q {q} {a:#x} {b:#x}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn every_value_in_every_lane_against_rotating_neighbours() {
    for len in [8usize, 9, 16, 17] {
        for lane in 0..len {
            for v in 0..=255u8 {
                for k in 0..5u8 {
                    let mut buf: Vec<u8> = (0..len)
                        .map(|j| (j as u8).wrapping_mul(29).wrapping_add(k.wrapping_mul(51)))
                        .collect();
                    buf[lane] = v;
                    assert_eq!(
                        got(&buf),
                        reference(&buf),
                        "len {len} lane {lane} v {v:#x} k {k}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_four_mebibyte_run_is_scanned_to_its_control() {
    let mut buf = vec![b'x'; 4 << 20];
    assert_eq!(got(&buf), (buf.len(), buf.len(), false));
    let end = buf.len() - 3;
    buf[end] = 0x07;
    assert_eq!(got(&buf), (end, end, false));
    buf[100] = 0xC2;
    assert_eq!(got(&buf), (end, 100, true));
}

#[test]
fn printable_prefix_of_never_refuses_and_split_at_clamps() {
    for bytes in [&b""[..], b"abc", b"ab\x01cd", b"\xC3\xA9x", b"a\x7Fb"] {
        let p = Printable::prefix_of(bytes);
        assert_eq!(p.len(), printable_ascii_prefix(bytes));
        assert_eq!(p.as_bytes(), &bytes[..p.len()]);
        let (a, b) = p.split_at(usize::MAX);
        assert_eq!((a.len(), b.len()), (p.len(), 0));
        let (a, b) = p.split_at(1);
        assert_eq!(a.len().min(1) + b.len(), p.len());
    }
}

#[test]
fn text_new_splits_an_ascii_prefix_from_a_validated_remainder() {
    let t = Text::new("abc\u{e9}d");
    assert_eq!(t.printable().as_bytes(), b"abc");
    assert_eq!(t.tail(), "\u{e9}d");
    assert_eq!(t.as_str(), "abc\u{e9}d");
    assert_eq!(t.len(), 6);
    assert!(!t.is_empty());
    assert_eq!(format!("{t:?}"), "\"abc\u{e9}d\"");
    assert_eq!(Text::new("").as_str(), "");
    assert!(Text::new("").is_empty());
    assert_eq!(Text::new("ab"), Text::new("ab"));
    assert_eq!(std::mem::size_of::<Text<'static>>(), 40);
}
