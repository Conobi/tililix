//! `Engine::rect_checksum` against libghostty's DECRQCRA for every XTCHECKSUM flag set.

use tililix_conformance::engine::EngineSubject;
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Size, SubjectConfig};
use tililix_engine::engine::{ChecksumFlags, Rect};

const SIZE: Size = Size { rows: 5, cols: 12 };

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// A short stream of letters, spaces, wide and combining scalars, SGR, DECSCA, ECH and EL.
fn stream(state: &mut u64, with_marks: bool) -> Vec<u8> {
    let pieces: [&str; 22] = [
        "a",
        "Z",
        " ",
        " ",
        "~",
        "\u{e9}",
        "\u{ff}",
        "\u{4e2d}",
        "\u{1f600}",
        "\u{301}",
        "\u{3b1}",
        "\x1b[1m",
        "\x1b[2m",
        "\x1b[3m",
        "\x1b[4m",
        "\x1b[5m",
        "\x1b[7m",
        "\x1b[8m",
        "\x1b[9m",
        "\x1b[0m",
        "\x1b[1\"q",
        "\x1b[0\"q",
    ];
    let edits: [&str; 6] = ["\x1b[2X", "\x1b[K", "\x1b[1K", "\x1b[3G", "\r\n", "\x1b[H"];
    let mut out = String::new();
    for _ in 0..(8 + next(state) % 40) {
        let r = next(state);
        if r.is_multiple_of(7) {
            out.push_str(edits[(r >> 8) as usize % edits.len()]);
        } else {
            let p = pieces[(r >> 8) as usize % pieces.len()];
            // A wide scalar goes where it fits: at the last column libghostty leaves a spacer head
            // that keeps the pen's style when it is cleared, which the engine does not, and only
            // DECRQCRA can see that.
            if p.chars().next().is_some_and(|c| c as u32 > 0x2000) {
                let at = format!("\x1b[{};{}H", 1 + (r >> 20) % 5, 1 + 2 * ((r >> 32) % 6));
                out.push_str(&at);
            }
            if p == "\u{301}" && !with_marks {
                out.push('e');
            }
            out.push_str(p);
        }
    }
    out.into_bytes()
}

fn oracle_sum(o: &mut OracleSubject, flags: u8, r: (u16, u16, u16, u16)) -> u16 {
    let req = format!(
        "\x1b[{flags}#y\x1b[9;1;{};{};{};{}*y",
        r.0 + 1,
        r.1 + 1,
        r.2 + 1,
        r.3 + 1
    );
    o.feed(req.as_bytes());
    let text = String::from_utf8(o.replies().concat()).expect("ASCII reply");
    let hex = text
        .strip_prefix("\x1bP9!~")
        .and_then(|t| t.strip_suffix("\x1b\\"))
        .unwrap_or_else(|| panic!("not a DECRQCRA reply: {text:?}"));
    u16::from_str_radix(hex, 16).expect("hex")
}

fn rects() -> [(u16, u16, u16, u16); 4] {
    [(0, 0, 4, 11), (1, 3, 1, 3), (2, 0, 2, 11), (1, 6, 4, 11)]
}

fn check(seed: u64, count: usize, with_marks: bool) {
    let cfg = SubjectConfig {
        xt_checksum_extension: Some(0),
        ..SubjectConfig::default()
    };
    let mut state = seed;
    for n in 0..count {
        let bytes = stream(&mut state, with_marks);
        let mut o = OracleSubject::new(SIZE, &cfg);
        let mut e = EngineSubject::new(SIZE, &cfg);
        o.feed(&bytes);
        e.feed(&bytes);
        for flags in 0..32u8 {
            for r in rects() {
                let want = oracle_sum(&mut o, flags, r);
                let rect = Rect {
                    top: r.0,
                    left: r.1,
                    bottom: r.2,
                    right: r.3,
                };
                let got = e
                    .engine()
                    .rect_checksum(rect, ChecksumFlags::from_bits(flags));
                assert_eq!(
                    got,
                    want,
                    "checksum differs: flags={flags} rect={r:?} stream #{n}={:?}",
                    String::from_utf8_lossy(&bytes)
                );
            }
        }
    }
}

#[test]
fn checksum_matches_the_oracle_for_every_flag_set() {
    for seed in [0x6A7E_u64, 0x5EED, 0xC0FFEE] {
        check(seed, 200, false);
    }
}

#[test]
fn checksum_matches_for_wide_and_combining_cells() {
    check(0xBEEF, 150, true);
}

#[test]
fn an_empty_rectangle_is_zero_on_both() {
    let cfg = SubjectConfig {
        xt_checksum_extension: Some(0),
        ..SubjectConfig::default()
    };
    let mut o = OracleSubject::new(SIZE, &cfg);
    let mut e = EngineSubject::new(SIZE, &cfg);
    o.feed(b"abc");
    e.feed(b"abc");
    assert_eq!(oracle_sum(&mut o, 0, (3, 4, 1, 2)), 0);
    let r = Rect {
        top: 3,
        left: 4,
        bottom: 1,
        right: 2,
    };
    assert_eq!(e.engine().rect_checksum(r, ChecksumFlags::from_bits(0)), 0);
}
