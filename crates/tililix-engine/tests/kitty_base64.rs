//! Strict streaming base64 for graphics payloads.

use proptest::prelude::*;
use tililix_engine::graphics::base64::{B64Error, B64Stream};

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// A plain reference encoder, with or without padding.
fn encode(data: &[u8], padded: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in data.chunks(3) {
        let at = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let word = (at(0) << 16) | (at(1) << 8) | at(2);
        let sextets = [
            (word >> 18) & 63,
            (word >> 12) & 63,
            (word >> 6) & 63,
            word & 63,
        ];
        for (i, sextet) in sextets.iter().enumerate() {
            if i <= chunk.len() {
                out.push(ALPHABET[*sextet as usize]);
            } else if padded {
                out.push(b'=');
            }
        }
    }
    out
}

/// Decodes `text` fed in slices cut at `cuts` (each clamped and kept in order).
fn decode_in_slices(text: &[u8], cuts: &[usize]) -> Result<Vec<u8>, B64Error> {
    let mut stream = B64Stream::new();
    let mut out = Vec::with_capacity(B64Stream::max_decoded(text.len()));
    let mut at = 0;
    for &cut in cuts {
        let end = at.max(cut.min(text.len()));
        stream.feed(&text[at..end], &mut out)?;
        at = end;
    }
    stream.feed(&text[at..], &mut out)?;
    stream.finish(&mut out)?;
    Ok(out)
}

fn decode(text: &[u8]) -> Result<Vec<u8>, B64Error> {
    decode_in_slices(text, &[])
}

proptest! {
    #[test]
    fn base64_round_trip_and_strictness_hold_for_any_split(
        data in proptest::collection::vec(any::<u8>(), 0..300),
        cuts in proptest::collection::vec(0_usize..400, 0..8),
        padded in any::<bool>(),
    ) {
        let text = encode(&data, padded);
        prop_assert_eq!(decode_in_slices(&text, &cuts), Ok(data));
    }
}

#[test]
fn every_input_of_up_to_two_bytes_round_trips() {
    for padded in [true, false] {
        assert_eq!(decode(&encode(&[], padded)), Ok(vec![]));
        for a in 0..=255_u8 {
            assert_eq!(decode(&encode(&[a], padded)), Ok(vec![a]));
            for b in 0..=255_u8 {
                assert_eq!(decode(&encode(&[a, b], padded)), Ok(vec![a, b]));
            }
        }
    }
}

#[test]
fn only_the_alphabet_is_accepted_at_every_position() {
    for position in 0..4 {
        for byte in 0..=255_u8 {
            if byte == b'=' {
                continue;
            }
            let mut text = *b"QUJD";
            text[position] = byte;
            let want = if ALPHABET.contains(&byte) {
                Ok(())
            } else {
                Err(B64Error::InvalidByte)
            };
            assert_eq!(
                decode(&text).map(|_| ()),
                want,
                "byte {byte:#04x} at {position}"
            );
        }
    }
}

#[test]
fn ascii_whitespace_is_skipped_as_libghostty_does() {
    for text in [
        &b"QU JD"[..],
        b"QUJD\n",
        b"\nQUJD",
        b"QU\r\nJD",
        b"QUJD ",
        b"Q\tU\x0cJD",
        b"QQ== ",
        b"QQ =\n=",
    ] {
        let want = decode(
            &text
                .iter()
                .copied()
                .filter(|b| !b" \t\n\r\x0c".contains(b))
                .collect::<Vec<_>>(),
        );
        assert!(want.is_ok(), "{text:?}");
        let mut s = B64Stream::skipping_whitespace();
        let mut out = Vec::new();
        let got = s
            .feed(text, &mut out)
            .and_then(|()| s.finish(&mut out))
            .map(|()| out);
        assert_eq!(got, want, "{text:?}");
    }
}

#[test]
fn strict_decoding_still_refuses_whitespace() {
    for text in [&b"QU JD"[..], b"QUJD\n", b"\nQUJD"] {
        assert_eq!(decode(text), Err(B64Error::InvalidByte), "{text:?}");
    }
}

#[test]
fn url_safe_and_control_characters_are_errors() {
    for text in [&b"QU-D"[..], b"QU_D", b"QU\0D", b"QU\x0bD"] {
        assert_eq!(decode(text), Err(B64Error::InvalidByte), "{text:?}");
    }
}

#[test]
fn padding_rules_are_strict() {
    let ok: &[(&[u8], &[u8])] = &[
        (b"QQ==", b"A"),
        (b"QUI=", b"AB"),
        (b"QUJD", b"ABC"),
        (b"QQ", b"A"),
        (b"QUI", b"AB"),
        (b"QUJDQQ==", b"ABCA"),
        (b"", b""),
    ];
    for (text, want) in ok {
        assert_eq!(decode(text).as_deref(), Ok(*want), "{text:?}");
    }
    let bad: &[(&[u8], B64Error)] = &[
        (b"Q", B64Error::TruncatedGroup),
        (b"QUJDQ", B64Error::TruncatedGroup),
        (b"QQ=", B64Error::MisplacedPadding),
        (b"QUI==", B64Error::DataAfterPadding),
        (b"QQ===", B64Error::DataAfterPadding),
        (b"=", B64Error::MisplacedPadding),
        (b"Q=", B64Error::MisplacedPadding),
        (b"QQ==QQ==", B64Error::DataAfterPadding),
        (b"QQ=Q", B64Error::DataAfterPadding),
        (b"QUJD=", B64Error::MisplacedPadding),
    ];
    for (text, want) in bad {
        assert_eq!(decode(text), Err(*want), "{text:?}");
    }
}

#[test]
fn padding_at_the_end_of_one_slice_does_not_allow_more_data() {
    let mut stream = B64Stream::new();
    let mut out = Vec::new();
    stream.feed(b"QQ==", &mut out).expect("padded group");
    assert_eq!(
        stream.feed(b"QUJD", &mut out),
        Err(B64Error::DataAfterPadding)
    );
}

#[test]
fn a_group_may_be_split_anywhere_and_the_carry_survives() {
    let text = encode(b"Kitty graphics payload", true);
    for cut in 0..=text.len() {
        assert_eq!(
            decode_in_slices(&text, &[cut]).as_deref(),
            Ok(&b"Kitty graphics payload"[..])
        );
    }
}

#[test]
fn max_decoded_bounds_the_real_output() {
    for len in 0..300_usize {
        let data = vec![0xA5_u8; len];
        let text = encode(&data, len % 2 == 0);
        assert!(B64Stream::max_decoded(text.len()) >= data.len(), "{len}");
    }
    assert_eq!(B64Stream::max_decoded(0), 0);
    assert_eq!(B64Stream::max_decoded(4), 3);
}

/// A payload wrapped in spaces, or made only of them, decodes to the right bytes. The cost of
/// such input is bounded by an instruction-count report in `kitty_perf`.
#[test]
fn whitespace_wrapped_payloads_decode_correctly() {
    let spaced: Vec<u8> = b"QUJD ".repeat(1 << 16);
    let blank = vec![b' '; 1 << 18];
    for (name, input, want) in [("spaced", &spaced, (1 << 16) * 3), ("blank", &blank, 0)] {
        let mut stream = B64Stream::skipping_whitespace();
        let mut out = Vec::with_capacity(input.len());
        stream.feed(input, &mut out).expect("valid");
        stream.finish(&mut out).expect("complete");
        assert_eq!(out.len(), want, "{name}");
    }
}
