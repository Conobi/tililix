//! The one-pass CSI body loop against the byte-wise machine and the reference, and the clean-ground invariant.

use super::{events32, run_chunks, Rec};
use crate::parser::machine::StringCur;
use crate::parser::reference::{self, normalise};
use crate::parser::table::State;
use crate::parser::{ParserN, ValidatedLimits};
use proptest::prelude::*;

const ALPHABET: [u8; 8] = *b"09;:? mH";

fn for_each_body(max_len: usize, f: &mut dyn FnMut(&[u8])) {
    fn go(body: &mut Vec<u8>, left: usize, f: &mut dyn FnMut(&[u8])) {
        f(body);
        if left == 0 {
            return;
        }
        for &b in &ALPHABET {
            body.push(b);
            go(body, left - 1, f);
            body.pop();
        }
    }
    go(&mut Vec::new(), max_len, f);
}

/// Whole feed against the reference (events, chunk-invariant stats) and against a byte-by-byte feed.
fn check<const P: usize>(input: &[u8], lim: &ValidatedLimits) {
    let (events, whole) = run_chunks::<P>(&[input], lim);
    let (ref_events, reference) = reference::run::<P>(input, lim.get());
    assert_eq!(
        normalise(events.clone()),
        normalise(ref_events),
        "{input:02x?}"
    );
    assert_eq!(
        whole.stats().chunk_invariant(),
        reference.stats.chunk_invariant(),
        "{input:02x?}"
    );
    assert!(whole.consistent(), "{input:02x?}");
    let singles: Vec<&[u8]> = input.chunks(1).collect();
    let (events_1, bytewise) = run_chunks::<P>(&singles, lim);
    assert_eq!(normalise(events_1), normalise(events), "{input:02x?}");
    assert!(bytewise.consistent(), "{input:02x?}");
    assert!(whole == bytewise, "{input:02x?}");
}

#[test]
fn every_body_over_the_reduced_alphabet_matches_the_machine_and_the_reference() {
    // Key mutations: the parameter count off by one; a colon that does not bail.
    let tiny = ValidatedLimits::tiny();
    let full = ValidatedLimits::DEFAULT;
    for_each_body(6, &mut |body| {
        let mut input = b"\x1b[".to_vec();
        input.extend_from_slice(body);
        input.push(b'm');
        check::<3>(&input, &tiny);
        check::<32>(&input, &full);
    });
}

/// A digit run of `len` digits cycling through `fill`, so no two neighbours agree and a lane mix-up shows.
fn digits(len: usize, fill: &[u8]) -> Vec<u8> {
    (0..len).map(|i| fill[i % fill.len()]).collect()
}

#[test]
fn digit_runs_of_every_length_match_the_reference_at_every_split() {
    // Key mutations: a run read one digit short or long; a lane of a long run mis-weighted; a saturation
    // missed at the 65535 edge; the input ending inside the window the run is read from.
    let full = ValidatedLimits::DEFAULT;
    let fills: [&[u8]; 4] = [b"0", b"9", b"1234567", b"0987"];
    for a in 0..=11 {
        for b in 0..=10 {
            for fill in fills {
                for tail in [&b""[..], b"x", b"abcdefghij"] {
                    let mut input = b"\x1b[".to_vec();
                    input.extend(digits(a, fill));
                    input.push(b';');
                    input.extend(digits(b, fill));
                    input.push(b'H');
                    input.extend_from_slice(tail);
                    check::<32>(&input, &full);
                    for cut in 0..=input.len() {
                        let (head, rest) = input.split_at(cut);
                        let (events, parser) = run_chunks::<32>(&[head, rest], &full);
                        assert!(parser.consistent(), "{input:02x?} at {cut}");
                        assert_eq!(normalise(events), events32(&input), "{input:02x?} at {cut}");
                    }
                }
            }
        }
    }
}

#[test]
fn values_at_the_saturation_edge_are_exact() {
    for (text, want) in [
        (&b"65534"[..], 65534u16),
        (b"65535", 65535),
        (b"65536", 65535),
        (b"99999", 65535),
        (b"099999", 65535),
        (b"00065535", 65535),
        (b"0000000065535", 65535),
        (b"4294967296", 65535),
        (b"18446744073709551616", 65535),
        (b"007", 7),
        (b"00000000", 0),
    ] {
        let mut input = b"\x1b[".to_vec();
        input.extend_from_slice(text);
        input.extend_from_slice(b";1Habcdefgh");
        assert_eq!(csi_params(&input[..input.len() - 8]), [want, 1], "{text:?}");
        check::<32>(&input, &ValidatedLimits::DEFAULT);
    }
}

fn csi_params(bytes: &[u8]) -> Vec<u16> {
    match events32(bytes).as_slice() {
        [crate::parser::reference::Ev::Csi { params, .. }] => params.clone(),
        other => panic!("{bytes:02x?}: {other:?}"),
    }
}

#[test]
fn parameters_are_counted_and_saturated_exactly() {
    // Key mutation: the parameter count off by one at the final byte.
    assert_eq!(csi_params(b"\x1b[m"), Vec::<u16>::new());
    assert_eq!(csi_params(b"\x1b[?H"), Vec::<u16>::new());
    assert_eq!(csi_params(b"\x1b[5m"), [5]);
    assert_eq!(csi_params(b"\x1b[5;m"), [5, 0]);
    assert_eq!(csi_params(b"\x1b[;m"), [0, 0]);
    assert_eq!(csi_params(b"\x1b[;;5m"), [0, 0, 5]);
    assert_eq!(
        csi_params(b"\x1b[65535;65536;1000000000m"),
        [65535, 65535, 65535]
    );
    assert_eq!(csi_params(b"\x1b[?25h"), [25]);
    let many = |n: usize| {
        let mut v = b"\x1b[".to_vec();
        v.extend(vec![b"1".to_vec(); n].join(&b';'));
        v.push(b'm');
        v
    };
    assert_eq!(csi_params(&many(32)).len(), 32);
    assert!(
        events32(&many(33)).is_empty(),
        "the 33rd parameter refuses the sequence"
    );
    assert!(events32(&many(34)).is_empty());
    check::<32>(&many(32), &ValidatedLimits::DEFAULT);
    check::<32>(&many(33), &ValidatedLimits::DEFAULT);
}

#[test]
fn colons_leaders_and_intermediates_bail_to_the_machine_with_its_own_answer() {
    for bytes in [
        &b"\x1b[38:2::1:2:3m"[..],
        b"\x1b[1;2;3;4;5;6;7;8;9;10;11;12;13;14;15;16;17;18;19;20;21;22;23;24;25;26;27;28;29;30:31;32m",
        b"\x1b[1:2H",
        b"\x1b[1?h",
        b"\x1b[ ?1h",
        b"\x1b[ ! \"m",
        b"\x1b[1 2m",
        b"\x1b[1\x1b[2m",
        b"\x1b[1\x18m",
        b"\x1b[1\x1am",
        b"\x1b[1;2",
    ] {
        check::<32>(bytes, &ValidatedLimits::DEFAULT);
    }
}

/// Feeds `bytes`, stopping the sink after event `k`; the parser must be clean at every event boundary, and the
/// rest of the input must give the whole run's events.
fn clean_after_every_event(bytes: &[u8]) {
    let lim = ValidatedLimits::DEFAULT;
    let whole = events32(bytes);
    for k in 0..whole.len() {
        let mut parser = ParserN::<32>::new();
        let mut rec = Rec::stopping_at(k);
        let used = parser.feed(bytes, &lim, &mut rec);
        assert!(parser.consistent(), "after event {k} of {bytes:02x?}");
        let mut rest = Rec::default();
        parser.feed(&bytes[used..], &lim, &mut rest);
        rec.events.extend(rest.events);
        assert_eq!(normalise(rec.events), whole, "{bytes:02x?} stopped at {k}");
    }
}

#[test]
fn the_collector_is_idle_in_ground_after_every_event() {
    for bytes in [
        &b"ab\x1b[1;2Hcd\x1b[?25h\x1b[38;5;1mx"[..],
        b"\x1b[1;2\x1b[3mz",
        b"\x1b[1 q\x1b7\x1b[2J",
        b"\x1b[1;2\x18a\x1b[3\x1ab",
        b"\x1b[1\n2H\x1b[m",
    ] {
        clean_after_every_event(bytes);
    }
}

#[test]
fn an_escape_inside_a_csi_leaves_a_clean_collector() {
    // Key mutation: the reset of `begin_escape` removed where the ESC comes from a non-ground state.
    for prefix in [
        &b"\x1b[1;2\x1b"[..],
        b"\x1b[1 \x1b",
        b"\x1b[?1;\x1b",
        b"\x1b \x1b",
    ] {
        let (_, parser) = run_chunks::<32>(&[prefix], &ValidatedLimits::DEFAULT);
        assert!(parser.consistent(), "{prefix:02x?}");
    }
}

proptest! {
    #[test]
    #[allow(clippy::disallowed_types, reason = "proptest's prop_oneof! uses std::sync::Arc")]
    fn random_csi_ish_streams_stay_consistent_and_split_independent(
        bytes in proptest::collection::vec(prop_oneof![
            6 => 0x20u8..0x40, 3 => 0x40u8..0x7F, 1 => Just(0x1Bu8), 1 => Just(0x5Bu8), 1 => 0u8..0x20, 1 => 0x7Fu8..=0xFF,
        ], 0..64),
        cut in 0usize..64,
    ) {
        let cut = cut.min(bytes.len());
        let (a, b) = bytes.split_at(cut);
        let lim = ValidatedLimits::DEFAULT;
        let (events, parser) = run_chunks::<32>(&[a, b], &lim);
        prop_assert!(parser.consistent());
        prop_assert_eq!(normalise(events), events32(&bytes));
    }
}

/// Whether the collector, the string cursor and the buffer are all at their idle values.
fn is_clean<const P: usize>(parser: &ParserN<P>) -> bool {
    parser.csi.is_idle() && parser.cur == StringCur::IDLE && parser.buf.is_empty()
}

proptest! {
    #[test]
    #[allow(clippy::disallowed_types, reason = "proptest's prop_oneof! uses std::sync::Arc")]
    fn every_entry_into_ground_and_escape_leaves_the_parser_clean(
        pieces in proptest::collection::vec(prop_oneof![
            4 => Just(&b"\x1b["[..]),
            2 => Just(&b"\x1b"[..]),
            2 => Just(&b"\x1b]0;t\x07"[..]),
            1 => Just(&b"\x1bP1$r"[..]),
            1 => Just(&b"\x1b_a"[..]),
            1 => Just(&b"\x1b\\"[..]),
            3 => Just(&b"1;22"[..]),
            2 => Just(&b";"[..]),
            1 => Just(&b":"[..]),
            2 => Just(&b"?"[..]),
            2 => Just(&b" "[..]),
            4 => Just(&b"m"[..]),
            2 => Just(&b"H"[..]),
            3 => Just(&b"abc"[..]),
            1 => Just(&b"\x18"[..]),
            1 => Just(&b"\x1a"[..]),
            1 => Just(&b"\n"[..]),
            1 => Just(&b"\xc3\xa9"[..]),
        ], 0..24),
    ) {
        let bytes: Vec<u8> = pieces.concat();
        let lim = ValidatedLimits::DEFAULT;
        let mut parser = ParserN::<32>::new();
        let mut rec = Rec::default();
        for (i, b) in bytes.iter().enumerate() {
            parser.feed(std::slice::from_ref(b), &lim, &mut rec);
            let idle_state = parser.is_ground() || parser.state == State::Escape;
            prop_assert!(!idle_state || is_clean(&parser), "byte {i} of {bytes:02x?}");
            prop_assert!(parser.consistent(), "byte {i} of {bytes:02x?}");
        }
        // The same stream in one piece stops clean after every event too.
        clean_after_every_event(&bytes);
    }
}
