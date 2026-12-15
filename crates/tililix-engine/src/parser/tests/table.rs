//! The (state, data class) sweep against the reference: totality, consistency, the 8-bit C1 rule and the
//! string-terminator rule, on `ParserN<3>` with two-byte budgets so every limit is one byte away.

use std::collections::HashSet;

use super::{run_chunks, Rec};
use crate::parser::reference::{self, normalise, Ev, Reference};
use crate::parser::table::State;
use crate::parser::{AbortReason, ParserN, ValidatedLimits};

pub(crate) const PROBES: [&[u8]; 6] = [b"x", b"\x07", b";1m", b"\xC3\xA9", b"\x1b\\", b"\x1b[1;1H"];

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// Prefixes that leave the parser in every (state, data class) configuration of the spec.
pub(crate) fn rows() -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = Vec::new();
    for tail in [
        &b""[..],
        b"\xC3",
        b"\xE2",
        b"\xE2\x82",
        b"\xF0",
        b"\xF0\x9F",
        b"\xF0\x9F\x98",
        b"\xE0",
        b"\xED",
        b"\xF4",
        b"\xF4\x8F",
        b"\xF4\x8F\xBF",
    ] {
        v.push(tail.to_vec());
    }
    for esc in [&b"\x1b"[..], b"\x1b ", b"\x1b  ", b"\x1b   "] {
        v.push(esc.to_vec());
    }
    for leader in [&b""[..], b"?"] {
        for body in [
            &b""[..],
            b"1",
            b"1;",
            b"1;2",
            b"1;2;3",
            b"1;2;3;",
            b"1:2",
            b"1:",
            b"1;2:3",
            b";",
            b"99999",
        ] {
            v.push(cat(&[b"\x1b[", leader, body]));
        }
    }
    for body in [
        &b" "[..],
        b"  ",
        b"1 ",
        b"?1 ",
        b"1:2 ",
        b"   ",
        b"1;2;3;4",
        b"1?",
    ] {
        v.push(cat(&[b"\x1b[", body]));
    }
    for body in [
        &b""[..],
        b"1",
        b"1;2",
        b"1;2;3",
        b"1;2;3;4",
        b"$",
        b"$$",
        b"1$",
        b"$$$",
        b"1:",
        b"?",
    ] {
        v.push(cat(&[b"\x1bP", body]));
    }
    for body in [
        &b"$q"[..],
        b"$qa",
        b"$qab",
        b"+q",
        b"+qa",
        b"q",
        b"qa",
        b"1000p",
    ] {
        v.push(cat(&[b"\x1bP", body]));
    }
    for body in [
        &b""[..],
        b"0",
        b"12",
        b"123",
        b"1234",
        b"12345",
        b"00",
        b"x",
        b"0;",
        b"0;a",
        b"0;ab",
        b"52;",
        b"52;a",
        b"52;ab",
        b"9999;",
        b"9999;ab",
        b"52",
        b"104",
    ] {
        v.push(cat(&[b"\x1b]", body]));
    }
    for body in [
        &b"_"[..],
        b"_G",
        b"_Ga",
        b"_Gab",
        b"_x",
        b"_xa",
        b"X",
        b"Xa",
        b"^",
        b"^a",
    ] {
        v.push(cat(&[b"\x1b", body]));
    }
    let lim = ValidatedLimits::tiny();
    let strings: Vec<Vec<u8>> = v
        .iter()
        .filter(|row| run_chunks::<3>(&[row], &lim).1.state.is_string())
        .map(|row| cat(&[row, b"\x1b"]))
        .collect();
    v.extend(strings);
    v
}

fn state_of(row: &[u8]) -> State {
    run_chunks::<3>(&[row], &ValidatedLimits::tiny()).1.state
}

/// Fast parser and reference agree on events, chunk-invariant counters and groundedness.
fn compare(input: &[u8], lim: &ValidatedLimits) {
    let (events, parser) = run_chunks::<3>(&[input], lim);
    let (ref_events, reference) = reference::run::<3>(input, lim.get());
    assert_eq!(normalise(events), normalise(ref_events), "{input:02x?}");
    assert_eq!(
        parser.stats().chunk_invariant(),
        reference.stats.chunk_invariant(),
        "{input:02x?}"
    );
    assert_eq!(parser.is_ground(), reference.is_ground(), "{input:02x?}");
    assert!(parser.consistent(), "{input:02x?}");
}

#[test]
fn transition_table_total_and_matches_reference() {
    let lim = ValidatedLimits::tiny();
    let rows = rows();
    assert!(rows.len() >= 90, "only {} rows", rows.len());
    let covered: HashSet<String> = rows.iter().map(|r| format!("{:?}", state_of(r))).collect();
    assert_eq!(
        covered.len(),
        State::ALL.len(),
        "states not reached: {covered:?}"
    );
    for row in &rows {
        for byte in 0..=255u8 {
            compare(&cat(&[row, &[byte]]), &lim);
            for probe in PROBES {
                compare(&cat(&[row, &[byte], probe]), &lim);
            }
        }
    }
}

#[test]
fn reference_state_mapping_roundtrip() {
    let lim = ValidatedLimits::tiny();
    for row in rows() {
        for byte in std::iter::once(None).chain((0..=255u8).map(Some)) {
            let mut input = row.clone();
            input.extend(byte);
            let (_, parser) = run_chunks::<3>(&[&input], &lim);
            let (_, reference) = reference::run::<3>(&input, lim.get());
            assert!(
                Reference::<3>::from_parser(&parser).same_state(&reference),
                "{input:02x?}"
            );
        }
    }
}

#[test]
fn no_eight_bit_c1_in_any_state() {
    let lim = ValidatedLimits::tiny();
    for row in rows() {
        let (row_events, row_parser) = run_chunks::<3>(&[&row], &lim);
        for byte in 0x80..=0x9Fu8 {
            let input = cat(&[&row, &[byte], b"[1;1H"]);
            let (events, parser) = run_chunks::<3>(&[&input], &lim);
            let fresh = &events[row_events.len()..];
            assert!(
                !fresh.iter().any(|e| matches!(
                    e,
                    Ev::Csi { .. } | Ev::Dcs { .. } | Ev::Osc { .. } | Ev::Begin(_) | Ev::Esc(..)
                )),
                "{row:02x?} {byte:#x}: {fresh:?}"
            );
            let before = row_parser.stats();
            let after = parser.stats();
            if row_parser.state == State::StringEsc {
                assert_eq!(
                    after.strings_cancelled_by_esc,
                    before.strings_cancelled_by_esc + 1
                );
                assert_eq!(
                    after.cancelled_by_high_byte,
                    before.cancelled_by_high_byte + 1
                );
            } else if row_parser.state.is_string() {
                assert_eq!(
                    after.cancelled_by_high_byte, before.cancelled_by_high_byte,
                    "{row:02x?} {byte:#x}"
                );
            }
        }
    }
}

#[test]
fn strings_end_only_with_st_or_bel() {
    let lim = ValidatedLimits::tiny();
    let strings: Vec<Vec<u8>> = rows()
        .into_iter()
        .filter(|r| state_of(r).is_string())
        .collect();
    assert!(strings.len() >= 36);
    for row in strings {
        let (row_events, row_parser) = run_chunks::<3>(&[&row], &lim);
        let stream_active = matches!(row_parser.state, State::OscStream | State::ApcStream);
        for byte in 0..=255u8 {
            let input = cat(&[&row, b"\x1b", &[byte]]);
            let (events, parser) = run_chunks::<3>(&[&input], &lim);
            let fresh = &events[row_events.len()..];
            if byte == b'\\' {
                assert!(parser.is_ground(), "{row:02x?}");
                assert_eq!(
                    parser.stats().strings_cancelled_by_esc,
                    row_parser.stats().strings_cancelled_by_esc
                );
                continue;
            }
            assert!(
                !fresh
                    .iter()
                    .any(|e| matches!(e, Ev::Osc { .. } | Ev::Dcs { .. } | Ev::End(_))),
                "{row:02x?} ESC {byte:#x} dispatched {fresh:?}"
            );
            assert_eq!(
                parser.stats().strings_cancelled_by_esc,
                row_parser.stats().strings_cancelled_by_esc + 1,
                "{row:02x?} ESC {byte:#x}"
            );
            if stream_active {
                assert_eq!(
                    fresh.first(),
                    Some(&Ev::Abort(AbortReason::Cancelled)),
                    "{row:02x?} ESC {byte:#x}"
                );
            }
        }
    }
}

#[test]
fn a_rec_sink_sees_nothing_extra_for_bare_rows() {
    let lim = ValidatedLimits::tiny();
    let mut parser = ParserN::<3>::new();
    let mut rec = Rec::default();
    parser.feed(b"", &lim, &mut rec);
    assert!(rec.events.is_empty() && parser.is_ground());
    let _ = Ev::Control(0);
}
