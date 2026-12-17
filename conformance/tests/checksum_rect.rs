//! Rectangle resolution for DECRQCRA, against libghostty's own answers.

use tililix_conformance::checksum_rect::{resolve_rect, EngineChecksum, MAX_REQUESTS};
use tililix_conformance::engine::EngineSubject;
use tililix_conformance::intercept::{ChecksumSource, RawRect};
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Size, SubjectConfig};

fn raw(top: u16, left: u16, bottom: u16, right: u16) -> RawRect {
    RawRect {
        top,
        left,
        bottom,
        right,
    }
}

const SIZE: Size = Size { rows: 5, cols: 10 };

#[test]
fn omitted_numbers_default_to_the_whole_screen() {
    let r = resolve_rect(raw(0, 0, 0, 0), None, SIZE).expect("whole screen");
    assert_eq!((r.top, r.left, r.bottom, r.right), (0, 0, 4, 9));
}

#[test]
fn decom_offsets_by_the_margins() {
    let r = resolve_rect(raw(1, 1, 2, 2), Some((2, 3)), SIZE).expect("rect");
    assert_eq!((r.top, r.left, r.bottom, r.right), (2, 3, 3, 4));
}

#[test]
fn clamps_past_the_edge() {
    let r = resolve_rect(raw(2, 3, 99, 99), None, SIZE).expect("rect");
    assert_eq!((r.top, r.left, r.bottom, r.right), (1, 2, 4, 9));
}

#[test]
fn inverted_is_none() {
    assert!(resolve_rect(raw(4, 1, 2, 5), None, SIZE).is_none());
    assert!(resolve_rect(raw(1, 6, 3, 2), None, SIZE).is_none());
}

#[test]
fn zero_height_screen_is_none() {
    assert!(resolve_rect(raw(0, 0, 0, 0), None, Size { rows: 0, cols: 10 }).is_none());
}

/// A deterministic xorshift, so a failing input is reproducible.
fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn oracle_sum(o: &mut OracleSubject, r: RawRect) -> u16 {
    let req = format!("\x1b[9;1;{};{};{};{}*y", r.top, r.left, r.bottom, r.right);
    o.feed(req.as_bytes());
    let reply = o.replies().concat();
    let text = String::from_utf8(reply).expect("ASCII reply");
    let hex = text
        .strip_prefix("\x1bP9!~")
        .and_then(|t| t.strip_suffix("\x1b\\"))
        .unwrap_or_else(|| panic!("not a DECRQCRA reply: {text:?}"));
    u16::from_str_radix(hex, 16).expect("hex")
}

#[test]
fn resolve_rect_matches_the_oracle_reply() {
    let cfg = SubjectConfig {
        xt_checksum_extension: Some(1),
        ..SubjectConfig::default()
    };
    let mut state = 0x6A7E_u64;
    for _ in 0..200 {
        let decom = next(&mut state).is_multiple_of(2);
        let (t, b) = (next(&mut state) % 4, 3 + next(&mut state) % 2);
        let setup = format!(
            "\x1b[2J\x1b[Habcdefghij\r\nklmnopqrst\r\nuvwxyz\r\n0123456789\r\nABCDEF\x1b[{};{}r{}",
            t + 1,
            b + 1,
            if decom { "\x1b[?6h" } else { "\x1b[?6l" }
        );
        let mut o = OracleSubject::new(SIZE, &cfg);
        let mut e = EngineSubject::new(SIZE, &cfg);
        o.feed(setup.as_bytes());
        e.feed(setup.as_bytes());
        let r = raw(
            (next(&mut state) % 8) as u16,
            (next(&mut state) % 13) as u16,
            (next(&mut state) % 8) as u16,
            (next(&mut state) % 13) as u16,
        );
        let want = oracle_sum(&mut o, r);
        let got = EngineChecksum::new().checksum(&mut e, r, 1);
        assert_eq!(got, want, "decom={decom} margins={t}..{b} rect={r:?}");
    }
}

#[test]
fn a_checksum_flood_is_stopped_at_the_request_cap() {
    let mut e = EngineSubject::new(SIZE, &SubjectConfig::default());
    e.feed(b"abc");
    let mut src = EngineChecksum::new();
    let first = src.checksum(&mut e, raw(0, 0, 0, 0), 1);
    assert_ne!(first, 0);
    for _ in 0..MAX_REQUESTS {
        src.checksum(&mut e, raw(0, 0, 0, 0), 1);
    }
    assert!(src.flooded());
    assert_eq!(src.checksum(&mut e, raw(0, 0, 0, 0), 1), 0);
}
