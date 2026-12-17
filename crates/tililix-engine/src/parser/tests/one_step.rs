//! One byte from every parser state, all 256 values, against the reference machine, plus the ground state's
//! text path and the whole-sequence CSI fast path.

use super::{run_chunks, Rec};
use crate::parser::reference::{normalise, Reference};
use crate::parser::{ParserN, ValidatedLimits};

/// A prefix per machine state, and per budget edge.
const PREFIXES: &[&[u8]] = &[
    b"",
    &[0xE2, 0x82],
    b"\x1b",
    b"\x1b ",
    b"\x1b[",
    b"\x1b[1",
    b"\x1b[1;2;3",
    b"\x1b[ ",
    b"\x1b[ 1",
    b"\x1bP",
    b"\x1bP1",
    b"\x1bP$",
    b"\x1bP$q",
    b"\x1bP$qab",
    b"\x1bPz",
    b"\x1b]",
    b"\x1b]0;",
    b"\x1b]0;ab",
    b"\x1b]52;",
    b"\x1b]9999;",
    b"\x1b_",
    b"\x1b_G",
    b"\x1b_x",
    b"\x1bX",
    b"\x1b]0;a\x1b",
    b"\x1b]52;\x1b",
];

#[test]
fn every_byte_from_every_prefix_matches_the_reference_and_stays_consistent() {
    let lim = ValidatedLimits::tiny();
    for prefix in PREFIXES {
        for byte in 0..=255_u8 {
            let (_, mut parser) = run_chunks::<3>(&[prefix], &lim);
            let mut reference = Reference::<3>::new();
            reference.feed(prefix, lim.get(), &mut Vec::new());
            let mut rec = Rec::default();
            parser.feed(&[byte], &lim, &mut rec);
            let mut expected = Vec::new();
            reference.feed(&[byte], lim.get(), &mut expected);
            assert_eq!(
                normalise(rec.events),
                normalise(expected),
                "{prefix:?} then {byte:#04x}"
            );
            assert!(parser.consistent(), "{prefix:?} then {byte:#04x}");
            assert!(
                Reference::from_parser(&parser).same_state(&reference),
                "{prefix:?} then {byte:#04x}: state"
            );
        }
    }
}

/// Whether `held` is a proper prefix of one well-formed UTF-8 scalar: the only shape `hold` ever stores.
/// `consistent()` only bounds the held length, so a held `A A A` followed by a continuation byte takes the
/// length to 4: a state no input reaches, which is why this test starts from this shape.
fn is_proper_utf8_prefix(held: &[u8]) -> bool {
    let Some(&lead) = held.first() else {
        return true;
    };
    let need = match lead {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return false,
    };
    let (lo, hi) = match lead {
        0xE0 => (0xA0, 0xBF),
        0xED => (0x80, 0x9F),
        0xF0 => (0x90, 0xBF),
        0xF4 => (0x80, 0x8F),
        _ => (0x80, 0xBF),
    };
    held.len() < need
        && held.get(1).is_none_or(|b| (lo..=hi).contains(b))
        && held.get(2).is_none_or(|b| (0x80..=0xBF).contains(b))
}

/// Every well-formed partial scalar of one to three bytes (every lead, every continuation range edge), then
/// every byte: ground stays consistent and the held bytes stay a proper prefix of one scalar.
#[test]
fn ground_stays_consistent_from_every_held_scalar_and_byte() {
    const BYTES: [u8; 13] = [
        0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC2, 0xDF, 0xE0, 0xED, 0xEF, 0xF0, 0xF4,
    ];
    let lim = ValidatedLimits::tiny();
    let mut tails: Vec<Vec<u8>> = vec![Vec::new()];
    for a in BYTES {
        tails.push(vec![a]);
        for b in BYTES {
            tails.push(vec![a, b]);
            for c in BYTES {
                tails.push(vec![a, b, c]);
            }
        }
    }
    tails.retain(|t| is_proper_utf8_prefix(t));
    assert!(tails.len() > 20);
    for tail in &tails {
        for byte in 0..=255_u8 {
            let mut parser = ParserN::<3>::new();
            for (slot, b) in parser.tail.iter_mut().zip(tail) {
                *slot = *b;
            }
            parser.tail_len = u8::try_from(tail.len()).unwrap();
            assert!(parser.consistent());
            let mut rec = Rec::default();
            parser.feed(&[byte], &lim, &mut rec);
            assert!(parser.consistent(), "{tail:?} then {byte:#04x}");
            assert!(
                is_proper_utf8_prefix(parser.held()),
                "{tail:?} then {byte:#04x}"
            );
        }
    }
}

/// The unreachable shape that motivates the predicate above: `consistent()` alone does not survive a feed.
#[test]
fn consistent_alone_is_not_inductive_for_a_held_ascii_lead() {
    let lim = ValidatedLimits::tiny();
    let mut parser = ParserN::<3>::new();
    parser.tail = [0x41, 0x41, 0x41];
    parser.tail_len = 3;
    assert!(parser.consistent() && !is_proper_utf8_prefix(parser.held()));
    // `feed` itself would assert the invariant in debug builds; this shape is unreachable, so skip that check.
    parser.feed_bytes(&[0x80], &lim, &mut Rec::default());
    assert!(!parser.consistent());
}

/// `ESC [ a b` in one slice takes the whole-sequence CSI fast path whenever `a` is a parameter byte and `b` a
/// final; every pair of bytes, fed whole and byte by byte, must give the reference's events and state.
#[test]
fn the_fast_csi_path_matches_the_reference_for_every_pair_of_bytes() {
    let lim = ValidatedLimits::tiny();
    for a in 0..=255_u8 {
        for b in 0..=255_u8 {
            let input = [0x1B, b'[', a, b];
            let mut reference = Reference::<3>::new();
            let mut expected = Vec::new();
            reference.feed(&input, lim.get(), &mut expected);
            let expected = normalise(expected);
            let (events, parser) = run_chunks::<3>(&[&input], &lim);
            assert_eq!(normalise(events), expected, "{a:#04x} {b:#04x}");
            assert!(parser.consistent(), "{a:#04x} {b:#04x}");
            assert!(
                Reference::from_parser(&parser).same_state(&reference),
                "{a:#04x} {b:#04x}: state"
            );
        }
    }
}
