//! Unit tests of the private helpers: capped base64 decoding and the OSC 5522 metadata parser.

use super::decode::{feed_capped, reserve_capped, B64Sink, Fed};
use super::id::ClipboardId;
use super::limits::FEED_STEP;
use super::meta::{parse, IdField, MimeField, Op};
use crate::graphics::base64::B64Stream;

/// RFC 4648 encoder, so the tests need no dependency.
fn b64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0_u32, |acc, (i, &b)| acc | (u32::from(b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[test]
fn a_sink_decodes_in_any_slicing() {
    for step in 1..=9 {
        let mut sink = B64Sink::new(1_000);
        for part in b"aGVsbG8gd29ybGQ=".chunks(step) {
            assert!(matches!(sink.feed(part), Fed::Ok), "step {step}");
        }
        assert_eq!(
            sink.finish().as_deref(),
            Some(&b"hello world"[..]),
            "step {step}"
        );
    }
}

#[test]
fn a_bad_byte_is_reported_at_once() {
    let mut sink = B64Sink::new(1_000);
    assert!(matches!(sink.feed(b"aGV$"), Fed::Invalid));
    let mut sink = B64Sink::new(1_000);
    assert!(
        matches!(sink.feed(b"aG k="), Fed::Invalid),
        "whitespace is not skipped"
    );
    let mut sink = B64Sink::new(1_000);
    assert!(
        matches!(sink.feed(b"aGk=x"), Fed::Invalid),
        "data after padding"
    );
}

#[test]
fn the_cap_is_exact() {
    for (cap, fits) in [(4, false), (5, true), (6, true)] {
        let mut sink = B64Sink::new(cap);
        let fed = sink.feed(b"aGVsbG8=");
        assert_eq!(matches!(fed, Fed::Ok), fits, "cap {cap}");
        assert_eq!(matches!(fed, Fed::TooBig), !fits, "cap {cap}");
    }
}

#[test]
fn a_dangling_character_is_not_a_finished_stream() {
    let mut sink = B64Sink::new(10);
    assert!(matches!(sink.feed(b"a"), Fed::Ok));
    assert_eq!(sink.finish(), None);
    let mut sink = B64Sink::new(10);
    assert!(matches!(sink.feed(b"aGk"), Fed::Ok));
    assert_eq!(
        sink.finish().as_deref(),
        Some(&b"hi"[..]),
        "an unpadded tail of three is accepted here"
    );
}

#[test]
fn capacity_stays_within_one_step_of_the_cap() {
    let cap = 1_000_000;
    let mut v: Vec<u8> = Vec::new();
    while v.len() <= cap {
        reserve_capped(&mut v, 3 * FEED_STEP / 4, cap);
        v.extend(std::iter::repeat_n(0_u8, 3 * FEED_STEP / 4));
        assert!(
            v.capacity() <= cap + 2 * FEED_STEP,
            "len {} capacity {}",
            v.len(),
            v.capacity()
        );
    }
}

#[test]
fn feed_capped_continues_a_clone_of_a_stream() {
    let mut out = Vec::new();
    let mut stream = B64Stream::new();
    assert!(matches!(
        feed_capped(&mut stream, b"aGVs", &mut out, 100),
        Fed::Ok
    ));
    let mut copy = stream.clone();
    let mut other = out.clone();
    assert!(matches!(
        feed_capped(&mut copy, b"bG8=", &mut other, 100),
        Fed::Ok
    ));
    assert_eq!(other, b"hello");
    assert_eq!(out, b"hel", "the original is untouched");
}

fn op_of(raw: &str) -> Option<Op> {
    parse(raw.as_bytes()).map(|m| m.op)
}

#[test]
fn empty_metadata_bare_records_and_unknown_types_are_dropped() {
    for raw in [
        "",
        "type=read:bare",
        "bare:type=read",
        "loc=primary",
        "type=bobr",
        "type=",
        "type=READ",
        ":",
        "type=read:",
    ] {
        assert_eq!(op_of(raw), None, "{raw:?}");
    }
}

#[test]
fn the_four_types_parse_and_the_last_duplicate_wins() {
    assert_eq!(op_of("type=write"), Some(Op::Write));
    assert_eq!(op_of("type=wdata"), Some(Op::WData));
    assert_eq!(op_of("type=walias"), Some(Op::WAlias));
    assert_eq!(op_of("type=read"), Some(Op::Read));
    assert_eq!(op_of("type=bobr:type=read"), Some(Op::Read));
    assert_eq!(op_of("type=read:type=bobr"), None);
    assert_eq!(
        op_of("type=read:bobr=kurwa"),
        Some(Op::Read),
        "unknown keys are ignored"
    );
}

#[test]
fn only_loc_primary_selects_primary() {
    let loc = |raw: &str| parse(raw.as_bytes()).expect("valid").loc_primary;
    assert!(loc("type=read:loc=primary"));
    assert!(!loc("type=read:loc=other"));
    assert!(!loc("type=read:loc="));
    assert!(
        !loc("type=read:loc=primary:loc=x"),
        "the last duplicate wins"
    );
    assert!(loc("type=read:loc=x:loc=primary"));
}

#[test]
fn an_id_is_absent_valid_or_refused() {
    let id = |raw: &str| parse(raw.as_bytes()).expect("valid").id;
    assert_eq!(id("type=read"), IdField::Absent);
    assert_eq!(id("type=read:id="), IdField::Absent);
    assert_eq!(
        id("type=read:id=a+b.c_d-e"),
        IdField::Valid(ClipboardId::new("a+b.c_d-e").expect("valid"))
    );
    for bad in ["a b", "a/b", "é", "a\u{1}b"] {
        assert_eq!(
            id(&format!("type=read:id={bad}")),
            IdField::Refused,
            "{bad:?}"
        );
    }
    assert_eq!(
        id(&format!("type=read:id={}", "x".repeat(257))),
        IdField::Refused
    );
    assert!(matches!(
        id(&format!("type=read:id={}", "x".repeat(256))),
        IdField::Valid(_)
    ));
}

#[test]
fn a_mime_is_padded_base64_utf8_of_at_most_255_bytes() {
    let mime = |raw: &str| parse(raw.as_bytes()).expect("valid").mime;
    assert_eq!(mime("type=wdata"), MimeField::Absent);
    assert_eq!(mime("type=wdata:mime="), MimeField::Absent);
    assert_eq!(
        mime("type=wdata:mime=dGV4dC9wbGFpbg=="),
        MimeField::Value("text/plain".to_owned()),
        "the first '=' splits the key, the padding stays in the value"
    );
    for bad in [
        "dGV4dC9wbGFpbg",
        "@@@@",
        "//4=",
        "dGV4dC9w bGFpbg==",
        "====",
    ] {
        assert_eq!(
            mime(&format!("type=wdata:mime={bad}")),
            MimeField::Invalid,
            "{bad:?}"
        );
    }
    let longest = "a".repeat(255);
    assert_eq!(
        mime(&format!("type=wdata:mime={}", b64(longest.as_bytes()))),
        MimeField::Value(longest)
    );
    assert_eq!(
        mime(&format!(
            "type=wdata:mime={}",
            b64("a".repeat(256).as_bytes())
        )),
        MimeField::TooLong
    );
}
