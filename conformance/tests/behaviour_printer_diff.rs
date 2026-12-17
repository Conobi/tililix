//! The printer, erase, edit and scroll handlers against libghostty: a hand-written corpus plus seeded random
//! programs. Needs the oracle (Zig 0.17.x and the Ghostty submodule: `export ZIG_PATH=$HOME/Logiciels/zig-x86_64-linux-0.17.1/zig`,
//! `git submodule update --init --recursive`); a missing toolchain fails the build, this file never skips.
//!
//! Mode 2027 is on by default in the oracle and off in the engine: every run starts with `CSI ? 2027 l` on both,
//! and the cluster cases turn it on in their own bytes.
//!
//! Two dump limits of the oracle, handled in `differences`. The oracle reports the background of a cell only when
//! the cell holds text (a blank erased with a pen background is a colour-tagged cell its dump reads as default), so
//! backgrounds are compared on cells with text; blanks with a pen background are pinned by the engine's own tests
//! and its reference model. It also flags a cell `Wide` when a variation selector narrowed it in place (the layout
//! is narrow: no spacer tail, the next scalar sits in the next column), so a `Wide` cell without a spacer tail
//! after it counts as narrow.
//!
//! The seeded programs skip the divergence listed in `hits_a_known_divergence`.
//!
//! Axes. Varied: sizes (3 to 9 rows, 4 to 12 columns), margins, DECAWM, IRM, wide scalars, clusters, SGR
//! backgrounds, protection, every erase, edit and scroll family, REP. Fixed, with reasons: no OSC 133 and no
//! alternate screen (the test dispatcher does not run them), history on in both (scrolled rows do not change the
//! screen dump).

use tililix_conformance::dump::{StateDump, Width};
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::shapes::Rng;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Level, Size, SubjectConfig};
use tililix_engine::engine::rig::Rig;
use tililix_engine::storage::Color;

/// Accepted differences: (case-name prefix, what libghostty does and why the engine keeps its behaviour).
/// Add an entry only with the oracle's behaviour written out.
const ALLOWED: &[(&str, &str)] = &[(
    "vs16-decawm-off",
    "a cluster turning wide at the last usable column with autowrap off: libghostty drops the scalar and moves the \
     cursor back one cell; the engine keeps the mark attached and narrow so no character is lost",
)];

/// Puts both engines in the same width mode before the case runs.
const START: &[u8] = b"\x1b[?2027l";

/// The same with mode 2027 on from the start, the oracle's own default.
const START_CLUSTERS: &[u8] = b"\x1b[?2027h";

fn oracle(rows: u16, cols: u16, start: &[u8], bytes: &[u8]) -> StateDump {
    let mut o = OracleSubject::new(Size::new(rows, cols), &SubjectConfig::default());
    o.feed(start);
    o.feed(bytes);
    o.dump(Level::L1)
}

fn width_of(w: Width) -> u8 {
    match w {
        Width::Narrow => 1,
        Width::Wide => 2,
        Width::SpacerTail | Width::SpacerHead => 0,
    }
}

fn differences(rows: u16, cols: u16, start: &[u8], bytes: &[u8]) -> Vec<String> {
    let want = oracle(rows, cols, start, bytes);
    let mut rig = Rig::new(rows, cols);
    rig.feed(start);
    rig.feed(bytes);
    let mut out = Vec::new();
    let got_rows = rig.rows_text();
    for r in 0..rows {
        let Some(wrow) = want.screen.get(usize::from(r)) else {
            continue;
        };
        if got_rows[usize::from(r)] != wrow.text {
            out.push(format!(
                "row {r} text: engine {:?}, oracle {:?}",
                got_rows[usize::from(r)],
                wrow.text
            ));
        }
        if rig.row_wrapped(r) != wrow.wrapped {
            out.push(format!(
                "row {r} wrapped: engine {}, oracle {}",
                rig.row_wrapped(r),
                wrow.wrapped
            ));
        }
        for c in 0..cols {
            let Some(cell) = wrow.cells.get(usize::from(c)) else {
                continue;
            };
            let tail_follows = wrow
                .cells
                .get(usize::from(c) + 1)
                .is_some_and(|next| next.width == Width::SpacerTail);
            let oracle_width = match cell.width {
                Width::Wide if !tail_follows => 1,
                w => width_of(w),
            };
            if rig.cell_width(r, c) != oracle_width {
                out.push(format!(
                    "cell ({r},{c}) width: engine {}, oracle {:?}",
                    rig.cell_width(r, c),
                    cell.width
                ));
            }
            let has_text = !cell.text.is_empty() && cell.text != " ";
            let default_bg = cell.bg == tililix_conformance::dump::Colour::default();
            if has_text && (rig.bg(r, c) == Color::Default) != default_bg {
                out.push(format!(
                    "cell ({r},{c}) background: engine {:?}, oracle {:?}",
                    rig.bg(r, c),
                    cell.bg
                ));
            }
        }
    }
    let (er, ec, ep) = rig.cursor();
    let oc = (want.cursor.row, want.cursor.col, want.cursor.pending_wrap);
    if (Some(er), Some(ec), ep) != oc {
        out.push(format!("cursor: engine {:?}, oracle {oc:?}", (er, ec, ep)));
    }
    if let Err(e) = rig.invariants() {
        out.push(format!("invariant: {e}"));
    }
    out
}

fn check(name: &str, rows: u16, cols: u16, start: &[u8], bytes: &[u8]) -> Result<(), String> {
    let diffs = differences(rows, cols, start, bytes);
    if diffs.is_empty() || ALLOWED.iter().any(|(p, _)| name.starts_with(p)) {
        return Ok(());
    }
    Err(format!(
        "{name} on {rows}x{cols}, input {:?}:\n  {}",
        String::from_utf8_lossy(bytes),
        diffs.join("\n  ")
    ))
}

const CASES: &[(&str, u16, u16, &str)] = &[
    ("ascii", 4, 10, "hello world foo bar"),
    ("wrap-flags", 3, 5, "abcdefghijkl"),
    ("pending-then-el", 3, 5, "abcde\x1b[K"),
    ("pending-then-cr", 3, 5, "abcde\rX"),
    ("decawm-off", 3, 5, "\x1b[?7labcdefgh"),
    ("margin-wrap", 4, 8, "\x1b[?69h\x1b[1;4sabcdefgh"),
    ("scroll-bottom", 2, 4, "abcdefghijkl"),
    ("wide-edge", 3, 5, "abcd世efg"),
    ("wide-margin", 3, 8, "\x1b[?69h\x1b[1;4sabc世def"),
    ("wide-decawm-off", 3, 5, "\x1b[?7labcd世"),
    ("wide-overwrite", 2, 8, "a世b\x1b[1;3HX\x1b[1;1H"),
    ("combining", 3, 10, "\x1b[?2027he\u{301}xe\u{301}\u{302}"),
    ("zwj", 3, 10, "\x1b[?2027h\u{1F468}\u{200D}\u{1F469}x"),
    ("vs16-widen", 3, 10, "\x1b[?2027h\u{2764}\u{FE0F}x"),
    ("vs16-edge", 3, 4, "\x1b[?2027habc\u{2764}\u{FE0F}"),
    ("wide-one-column", 3, 5, "\x1b[?69h\x1b[2;2s世"),
    ("vs16-edge-legacy", 3, 4, "abc\u{2764}\u{FE0F}"),
    (
        "vs16-decawm-off",
        3,
        4,
        "\x1b[?2027h\x1b[?7labc\u{2764}\u{FE0F}",
    ),
    (
        "vs16-beyond-margin",
        3,
        8,
        "\x1b[?2027h\x1b[?69h\x1b[1;4sabc\u{2764}\x1b[1;5H\u{FE0F}x",
    ),
    ("vs15-narrow", 3, 10, "\x1b[?2027h\u{231A}\u{FE0E}x"),
    ("zero-width-start", 3, 10, "\u{301}a"),
    ("irm", 2, 8, "abcdef\x1b[1;3H\x1b[4hXY"),
    ("irm-wide", 2, 8, "abcdef\x1b[1;3H\x1b[4h世"),
    ("rep", 3, 10, "ab\x1b[5b"),
    ("rep-wide", 3, 10, "世\x1b[3b"),
    ("rep-wrap", 3, 6, "ab\x1b[14b"),
    ("ich-dch", 2, 10, "abcdefghij\x1b[1;3H\x1b[3@\x1b[2P"),
    (
        "ich-margins",
        2,
        10,
        "\x1b[?69h\x1b[3;8sabcdefghij\x1b[1;5H\x1b[2@",
    ),
    (
        "dch-outside",
        2,
        10,
        "\x1b[?69h\x1b[3;8sabcdefghij\x1b[1;1H\x1b[2P",
    ),
    ("ech", 2, 10, "abcdefghij\x1b[1;3H\x1b[4X\x1b[1;10H\x1b[3X"),
    (
        "el-modes",
        3,
        6,
        "abcdef\r\nghijkl\r\nmnopqr\x1b[1;3H\x1b[K\x1b[2;3H\x1b[1K\x1b[3;3H\x1b[2K",
    ),
    (
        "ed-modes",
        4,
        6,
        "aaaaaa\r\nbbbbbb\r\ncccccc\r\ndddddd\x1b[2;3H\x1b[J\x1b[1J",
    ),
    ("ed-2", 3, 6, "aaaaaa\r\nbbbbbb\x1b[44m\x1b[2J"),
    ("il-dl", 5, 6, "a\r\nb\r\nc\r\nd\r\n\x1b[2;1H\x1b[2L\x1b[M"),
    (
        "il-margins",
        6,
        8,
        "\x1b[2;5r\x1b[?69h\x1b[3;6s1\r\n2\r\n3\r\n4\r\n5\x1b[3;4H\x1b[L",
    ),
    (
        "scroll-region",
        6,
        8,
        "\x1b[2;5r1\r\n2\r\n3\r\n4\r\n5\r\n\x1b[S\x1b[T",
    ),
    (
        "su-top-region",
        5,
        5,
        "abcdefghijklmno\x1b[1;4r\x1b[H\x1b[S",
    ),
    (
        "su-top-region-two",
        5,
        5,
        "abcdefghijklmno\x1b[1;4r\x1b[H\x1b[2S",
    ),
    (
        "ind-top-region",
        5,
        5,
        "abcdefghijklmno\x1b[1;4r\x1b[4;1H\n",
    ),
    ("ri-top", 4, 4, "abcd\r\nefgh\x1b[H\x1bM"),
    ("nel", 3, 5, "ab\x1bEcd"),
    (
        "decic-decdc",
        4,
        8,
        "abcdefgh\r\nijklmnop\x1b[1;3H\x1b[2'}\x1b[1'~",
    ),
    (
        "bi-fi",
        3,
        6,
        "\x1b[?69h\x1b[2;5sabcdef\x1b[1;2H\x1b6\x1b[1;5H\x1b9",
    ),
    (
        "sgr-bg-erase",
        3,
        6,
        "\x1b[44mab\x1b[K\x1b[2;1H\x1b[2K\x1b[J",
    ),
    ("sgr-bg-scroll", 3, 4, "\x1b[44mabcdefghijkl\x1b[S"),
    ("sgr-bg-il", 3, 6, "abc\x1b[45m\x1b[1;1H\x1b[L\x1b[2M"),
    (
        "protect-dec",
        2,
        6,
        "\x1b[1\"qabc\x1b[0\"q\x1b[1;1H\x1b[?2K",
    ),
    (
        "protect-dec-plain-el",
        2,
        6,
        "\x1b[1\"qabc\x1b[0\"q\x1b[1;1H\x1b[2K",
    ),
    ("protect-iso", 2, 6, "\x1bVabc\x1bW\x1b[1;1H\x1b[2K"),
    ("protect-iso-ech", 2, 6, "\x1bVabc\x1bW\x1b[1;1H\x1b[3X"),
    (
        "protect-spacer-head",
        3,
        4,
        "\x1b[1\"qabc世\x1b[0\"q\x1b[1;1H\x1b[?1J",
    ),
    (
        "styled-spacer-head",
        3,
        4,
        "\x1b[1;41mabc世\x1b[0m\x1b[1;1H\x1b[?2K",
    ),
    ("charset", 2, 6, "\x1b(0qx\x1b(Bq"),
    ("charset-shift", 2, 6, "\x1b)0\x0eq\x0fq"),
    ("kitty-placeholder", 2, 6, "\u{10EEEE}\u{10EEEE}"),
];

#[test]
fn the_corpus_agrees_with_libghostty() {
    let failures: Vec<String> = CASES
        .iter()
        .filter_map(|(name, rows, cols, text)| {
            check(name, *rows, *cols, START, text.as_bytes()).err()
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        CASES.len(),
        failures.join("\n")
    );
}

const FRAGMENTS: &[&str] = &[
    "abc",
    "hello world",
    "世界",
    "e\u{301}",
    "\u{1F468}\u{200D}\u{1F469}",
    "\u{2764}\u{FE0F}",
    "xyz\r\n",
    "\r",
    "\n",
    "\x1bM",
    "\x1bE",
    "\x1b[3@",
    "\x1b[2P",
    "\x1b[4X",
    "\x1b[K",
    "\x1b[1K",
    "\x1b[2K",
    "\x1b[J",
    "\x1b[1J",
    "\x1b[2J",
    "\x1b[L",
    "\x1b[2M",
    "\x1b[S",
    "\x1b[2T",
    "\x1b[3b",
    "\x1b[4h",
    "\x1b[4l",
    "\x1b[?7l",
    "\x1b[?7h",
    "\x1b[41m",
    "\x1b[44;1m",
    "\x1b[0m",
    "\x1b[2;3r",
    "\x1b[1;3r",
    "\x1b[r",
    "\x1b[?69h",
    "\x1b[?69l",
    "\x1b[2;5s",
    "\x1b[1;1H",
    "\x1b[2;4H",
    "\x1b[A",
    "\x1b[B",
    "\x1b[C",
    "\x1b[D",
    "\x1b[1\"q",
    "\x1b[0\"q",
    "\x1b[?2K",
    "\x1b[?1J",
    "\x1b[2'}",
    "\x1b[1'~",
    "\x1b(0",
    "\x1b(B",
    "\x08",
    "\t",
    "\x1b[?2027h",
    "\x1b[?2027l",
];

fn program(seed: u64) -> (u16, u16, Vec<u8>) {
    let mut rng = Rng::new(seed);
    let rows = 3 + u16::try_from(rng.below(7)).unwrap_or(0);
    let cols = 4 + u16::try_from(rng.below(9)).unwrap_or(0);
    let mut bytes = Vec::new();
    for _ in 0..(8 + rng.below(30)) {
        let frag = FRAGMENTS[usize::try_from(rng.below(FRAGMENTS.len() as u64)).unwrap_or(0)];
        bytes.extend_from_slice(frag.as_bytes());
    }
    (rows, cols, bytes)
}

/// Programs that reach the one divergence the engine keeps on purpose (see `ALLOWED`), so the differential
/// does not repeat it for every seed: a VS16 mark with autowrap off.
fn hits_a_known_divergence(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    text.contains("\x1b[?7l") && text.contains('\u{FE0F}')
}

#[test]
fn seeded_random_programs_agree_with_libghostty() {
    let failures: Vec<String> = (1..=300u64)
        .filter_map(|seed| {
            let (rows, cols, bytes) = program(seed);
            if hits_a_known_divergence(&bytes) {
                return None;
            }
            check(&format!("seed {seed}"), rows, cols, START, &bytes).err()
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} of 300 programs differ (first 5):\n{}",
        failures.len(),
        failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn seeded_random_programs_agree_with_libghostty_with_clusters_on_from_the_start() {
    let failures: Vec<String> = (1001..=1300u64)
        .filter_map(|seed| {
            let (rows, cols, bytes) = program(seed);
            if hits_a_known_divergence(&bytes) {
                return None;
            }
            check(&format!("seed {seed}"), rows, cols, START_CLUSTERS, &bytes).err()
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} of 300 programs differ (first 5):\n{}",
        failures.len(),
        failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn ed_3_empties_the_history_like_libghostty() {
    let bytes = b"a\r\nb\r\nc\r\nd\r\ne\r\nf\x1b[3J";
    let want = oracle(3, 6, START, bytes);
    let mut rig = Rig::new(3, 6);
    rig.feed(START);
    rig.feed(bytes);
    assert!(want.history.is_empty());
    assert!(rig.history_lines().is_empty());
    assert_eq!(
        rig.rows_text(),
        want.screen
            .iter()
            .map(|r| r.text.clone())
            .collect::<Vec<_>>()
    );
    // Without ED 3 the same program keeps history on both sides.
    let kept = oracle(3, 6, START, b"a\r\nb\r\nc\r\nd\r\ne\r\nf");
    let mut rig = Rig::new(3, 6);
    rig.feed(START);
    rig.feed(b"a\r\nb\r\nc\r\nd\r\ne\r\nf");
    assert!(!kept.history.is_empty());
    assert_eq!(!rig.history_lines().is_empty(), !kept.history.is_empty());
}

#[test]
fn rep_counts_past_one_screen_agree_with_libghostty() {
    let setups: &[&str] = &[
        "ab",
        "世",
        "a世",
        "abcde",
        "\x1b[2;3Hx",
        "\x1b[?7lab",
        "\x1b[?69h\x1b[3;7s\x1b[1;4Hab",
        "\x1b[?69h\x1b[3;7s\x1b[2;2H世",
        "\x1b[2;4r\x1b[3;1Hab",
        "e\u{301}",
        // Insert mode: the row-batched REP against libghostty's one shift per copy.
        "\x1b[4hab",
        "\x1b[4hworld\x1b[1;3Hab",
        "\x1b[4h世ab",
        "\x1b[4h\x1b[2;3Hxyz\x1b[2;4H-",
        "\x1b[4h\x1b[?7lab",
        "\x1b[4h─",
        "\x1b[4hw\x1b[1;3H─",
        "\x1b[4h\x1b[?69h\x1b[3;7s\x1b[1;4Hab",
        "\x1b[4h\x1b[2;4r\x1b[3;1Hab",
    ];
    let mut failures = Vec::new();
    for (rows, cols) in [(3u16, 6u16), (4, 7), (5, 10), (2, 9)] {
        for setup in setups {
            for count in [1u32, 13, 30, 47, 100, 999, 4999, 65535] {
                let bytes = format!("{setup}\x1b[{count}b");
                if let Err(e) = check("rep-huge", rows, cols, START_CLUSTERS, bytes.as_bytes()) {
                    failures.push(e);
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} cases differ (first 5):\n{}",
        failures.len(),
        failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
