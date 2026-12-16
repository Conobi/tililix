//! DECRQSS and XTGETTCAP payload decoding.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod decode_support;

use decode_support::{check, run};
use proptest::prelude::*;
use tililix_engine::parser::{
    Action, Dcs, Decoded, Decoder, DecrqssKind, Event, Query, Skip, TcapNames,
};

fn decrqss(kind: DecrqssKind) -> Decoded<'static> {
    Ok(Action::Query(Query::Decrqss(kind)))
}

#[test]
fn decrqss_asks_for_four_settings_and_answers_everything_else_as_other() {
    // Catches: the `r` and `s` kinds swapped, a dropped ` q` arm, a one-byte `Other` turned into `Malformed`.
    check(&[
        (b"\x1bP$qm\x1b\\", decrqss(DecrqssKind::Sgr)),
        (b"\x1bP$qr\x1b\\", decrqss(DecrqssKind::TopBottom)),
        (b"\x1bP$qs\x1b\\", decrqss(DecrqssKind::LeftRight)),
        (b"\x1bP$q q\x1b\\", decrqss(DecrqssKind::CursorStyle)),
        (b"\x1bP$qz\x1b\\", decrqss(DecrqssKind::Other)),
        (b"\x1bP$q\x1b\\", decrqss(DecrqssKind::Other)),
        (b"\x1bP$q\"q\x1b\\", decrqss(DecrqssKind::Other)),
        (b"\x1bP$q r\x1b\\", decrqss(DecrqssKind::Other)),
        // BEL is payload inside a DCS, so `m` + BEL is a two-byte request.
        (b"\x1bP$qm\x07\x1b\\", decrqss(DecrqssKind::Other)),
    ]);
}

#[test]
fn decrqss_longer_than_two_bytes_is_malformed_and_unanswered() {
    // Catches: a long request answered `Other`; libghostty drops it, and so does the engine.
    for bytes in [
        &b"\x1bP$qmmm\x1b\\"[..],
        b"\x1bP$q q \x1b\\",
        b"\x1bP$qAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\x1b\\",
    ] {
        let shown = run(bytes);
        assert_eq!(shown.results.len(), 1, "{bytes:?}");
        assert_eq!(shown.results[0], decode_support::is(Err(Skip::Malformed)));
        assert_eq!(shown.decoder.stats().malformed, 1);
    }
}

/// What the table in libghostty's `dcs.zig` says a payload means, written without the decoder's code.
fn expected_decrqss(payload: &[u8]) -> Decoded<'static> {
    let kind = match payload {
        b"m" => DecrqssKind::Sgr,
        b"r" => DecrqssKind::TopBottom,
        b"s" => DecrqssKind::LeftRight,
        b" q" => DecrqssKind::CursorStyle,
        short if short.len() <= 2 => DecrqssKind::Other,
        _ => return Err(Skip::Malformed),
    };
    Ok(Action::Query(Query::Decrqss(kind)))
}

fn decode_decrqss(payload: &[u8]) -> Decoded<'_> {
    let dcs = Dcs {
        params: &[],
        intermediates: b"$",
        final_byte: b'q',
        payload,
    };
    Decoder::new().decode_result(Event::Dcs(dcs))
}

#[test]
fn decrqss_every_short_payload_decodes_to_the_independent_table() {
    // Catches: any byte combination that leaks into the action (the action is an enum, so this pins the mapping).
    let mut checked = 0u32;
    assert_eq!(decode_decrqss(b""), expected_decrqss(b""));
    checked += 1;
    for a in 0..=255u8 {
        assert_eq!(decode_decrqss(&[a]), expected_decrqss(&[a]), "{a:#x}");
        checked += 1;
        for b in 0..=255u8 {
            assert_eq!(
                decode_decrqss(&[a, b]),
                expected_decrqss(&[a, b]),
                "{a:#x} {b:#x}"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 1 + 256 + 65_536);
}

proptest! {
    // Catches: a long payload that is answered or that reaches past the buffer.
    #[test]
    fn decrqss_any_long_payload_is_malformed(payload in prop::collection::vec(any::<u8>(), 3..=256)) {
        prop_assert_eq!(decode_decrqss(&payload), Err(Skip::Malformed));
    }
}

/// The decoded name of each entry of an XTGETTCAP payload, `None` for an invalid entry.
fn names(payload: &[u8]) -> Vec<Option<Vec<u8>>> {
    TcapNames::new(payload)
        .iter()
        .take(10_000)
        .map(|entry| entry.name().map(<[u8]>::to_vec))
        .collect()
}

fn some(name: &str) -> Option<Vec<u8>> {
    Some(name.as_bytes().to_vec())
}

#[test]
fn xtgettcap_decodes_to_the_raw_payload_and_refuses_an_empty_one() {
    // Catches: the empty-payload check deleted: an empty request becomes an action nobody can answer.
    check(&[
        (
            b"\x1bP+q544e\x1b\\",
            Ok(Action::Query(Query::XtGetTcap(TcapNames::new(b"544e")))),
        ),
        (
            b"\x1bP+q;\x1b\\",
            Ok(Action::Query(Query::XtGetTcap(TcapNames::new(b";")))),
        ),
        (b"\x1bP+q\x1b\\", Err(Skip::Malformed)),
    ]);
}

#[test]
fn xtgettcap_names() {
    // Catches: trailing empty entry kept, lower-case hex refused, the odd-length check deleted.
    // Ported from libghostty's `dcs.zig` tests (mixed case, several keys, invalid data), then the edges.
    assert_eq!(names(b"544E"), vec![some("TN")]);
    assert_eq!(names(b"544e"), vec![some("TN")], "lower-case hex");
    assert_eq!(names(b"536D756C78"), vec![some("Smulx")]);
    assert_eq!(names(b"who;536D756C78"), vec![None, some("Smulx")]);
    assert_eq!(
        names(b"536D756C78;536D756C78"),
        vec![some("Smulx"), some("Smulx")]
    );
    assert!(names(b"").is_empty());
    assert_eq!(names(b";"), vec![None]);
    assert_eq!(names(b";;"), vec![None, None]);
    assert_eq!(names(b"54;"), vec![some("T")]);
    assert_eq!(names(b"544E;;4E"), vec![some("TN"), None, some("N")]);
    assert_eq!(names(b"5"), vec![None], "odd length");
    assert_eq!(names(b"5G"), vec![None], "not hex");
    assert_eq!(names(b"+5"), vec![None], "a sign is not a hex digit");
    // Any byte value decodes (the names are only ever looked up, never printed or echoed).
    assert_eq!(names(b"00"), vec![Some(vec![0])]);
    assert_eq!(names(b"1B5B"), vec![Some(vec![0x1b, b'['])]);
    assert_eq!(
        names(b"544E\x07"),
        vec![None],
        "BEL is payload in a DCS, and not hex"
    );
}

#[test]
fn a_name_over_32_bytes_is_invalid_not_truncated() {
    // Catches: dropping the length check, which would decode the first 32 bytes of a longer name and look it up.
    let hex = |n: usize| "41".repeat(n).into_bytes();
    assert_eq!(names(&hex(1)), vec![some("A")]);
    assert_eq!(names(&hex(32)), vec![Some(vec![b'A'; 32])]);
    assert_eq!(names(&hex(33)), vec![None]);
    assert_eq!(names(&hex(2048)), vec![None]);
}

#[test]
fn xtgettcap_floods_are_bounded_work() {
    // 4,096 is the parser's budget for this string.
    let separators = vec![b';'; 4096];
    let got = names(&separators);
    assert_eq!(got.len(), 4096);
    assert!(got.iter().all(Option::is_none));
    let short = "54;".repeat(1365).into_bytes();
    assert_eq!(names(&short).len(), 1365);
    assert_eq!(names(&vec![b'z'; 4096]), vec![None]);
    assert_eq!(names(&vec![b'4'; 4096]), vec![None], "one 2,048-byte name");
}

/// libghostty's `XTGETTCAP.next`, ported with its index arithmetic: it walks an offset that may step past
/// the end, and the entries are decoded by an independent hex check.
fn reference_names(items: &[u8]) -> Vec<Option<Vec<u8>>> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < items.len() {
        let rest = &items[i..];
        let idx = rest.iter().position(|b| *b == b';').unwrap_or(rest.len());
        i += idx + 1;
        out.push(reference_hex(&rest[..idx]));
    }
    out
}

fn reference_hex(entry: &[u8]) -> Option<Vec<u8>> {
    if entry.is_empty() || entry.len() % 2 == 1 || entry.len() > 64 {
        return None;
    }
    entry
        .chunks(2)
        .map(|pair| {
            if !pair.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()
        })
        .collect()
}

/// Every payload over `alphabet` of length 0 to `max_len`.
fn payloads(alphabet: &[u8], max_len: u32) -> impl Iterator<Item = Vec<u8>> + '_ {
    (0..=max_len).flat_map(move |len| {
        let base = alphabet.len();
        (0..base.pow(len)).map(move |mut n| {
            (0..len)
                .map(|_| {
                    let digit = n % base;
                    n /= base;
                    alphabet[digit]
                })
                .collect::<Vec<u8>>()
        })
    })
}

/// Varies the payload length (0 to 7) over `a 5 g ;`: a hex digit, a hex digit, a non-hex byte and the
/// separator, so every separator layout and both valid and invalid entries occur. Fixes the per-entry
/// length cap (an entry over 32 bytes needs more than 7 bytes; it has its own test above).
/// Catches: keeping a trailing empty entry, dropping a leading or inner one, or splitting on anything else.
#[test]
fn xtgettcap_split_matches_the_reference_algorithm() {
    let mut checked = 0u32;
    for payload in payloads(b"a5g;", 7) {
        assert_eq!(names(&payload), reference_names(&payload), "{payload:?}");
        checked += 1;
    }
    // 1 + 4 + 16 + 64 + 256 + 1,024 + 4,096 + 16,384.
    assert_eq!(checked, 21_845, "the sweep shrank");
}
