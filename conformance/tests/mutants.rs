//! The harness must notice defects it is known to be able to see: ten stream mutants and ten
//! dump mutants over a stream built to exercise all of them.

use std::time::Duration;

use tililix_conformance::compare::{compare, CompareOpts, Outcome};
use tililix_conformance::divergence::DivergenceFile;
use tililix_conformance::mutant::{Mutant, MutantSubject, DUMP_MUTANTS, STREAM_MUTANTS};
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::SubjectNew;
use tililix_conformance::types::{Size, SubjectConfig};

const SIZE: Size = Size::new(8, 20);

/// Touches every feature the twenty mutants break.
fn rich_stream() -> Vec<u8> {
    let mut s = Vec::new();
    // Long printable run (the byte-dropper needs 997 bytes), with wrapping and scrolling.
    for i in 0..60 {
        s.extend_from_slice(format!("line {i:03} of the rich stream\r\n").as_bytes());
    }
    s.extend_from_slice(b"\x1b[2J\x1b[H");
    // Margins and scrolling both ways.
    s.extend_from_slice(b"\x1b[2;6r\x1b[3;1Hr3\r\nr4\r\nr5\x1b[2S\x1b[1T\x1b[r");
    // A short cursor-forward in mid-row, where an off-by-one lands the next character a column early.
    s.extend_from_slice(b"\x1b[5;2H\x1b[4Cc");
    // Cursor forward to the last column (pending wrap), a move back, a print, a move forward.
    s.extend_from_slice(b"\x1b[8;1H\x1b[20Cz\x1b[Dq\x1b[Cr\r\n");
    // A tab stop set and used, then a wide character right at the edge.
    s.extend_from_slice(b"\x1b[1;5H\x1bH\r\t\t|\x1b[2;20H\xe4\xb8\x80x\r\n");
    // Colours, attributes, link, title, pwd, charset.
    s.extend_from_slice(
        b"\x1b[1;38;2;10;20;30mbold\x1b[22;2mfaint\x1b[0m\x1b[4;58;2;1;2;3mu\x1b[0m",
    );
    s.extend_from_slice(b"\x1b]8;id=a;http://x.test\x1b\\lnk\x1b]8;;\x1b\\");
    s.extend_from_slice(b"\x1b]2;a title\x07\x1b]7;file:///tmp/p\x07\x1b(0qq\x1b(B");
    // Save the cursor on the primary screen, query modes, go to the alternate screen, change
    // the hidden one's state, query again.
    s.extend_from_slice(
        b"\x1b[3;3H\x1b7\x1b[?25$p\x1b[?7$p\x1b[?1049h\x1b[4;4H\x1b7\x1bH\x1b(0\x1b[31malt\x1b[6n",
    );
    s
}

fn make(m: Mutant) -> impl FnMut() -> (OracleSubject, MutantSubject) {
    move || {
        (
            OracleSubject::new(SIZE, &SubjectConfig::default()),
            MutantSubject::new(SIZE, &SubjectConfig::default(), m),
        )
    }
}

fn opts() -> CompareOpts {
    // 40 checkpoints: several replies and long chunks per feed, so reordering and byte drops show.
    CompareOpts {
        max_checkpoints: 40,
        minimise_budget: Duration::from_secs(0),
        ..CompareOpts::default()
    }
}

#[test]
fn an_unmutated_pair_is_equal_on_the_rich_stream() {
    let mut div = DivergenceFile::default();
    let out = compare(&mut make(Mutant::None), &rich_stream(), &mut div, &opts());
    assert!(matches!(out, Outcome::Equal { .. }), "{out:?}");
}

#[test]
fn harness_detects_seeded_differences() {
    assert_eq!(STREAM_MUTANTS.len(), 10);
    let stream = rich_stream();
    let mut missed = Vec::new();
    for &m in STREAM_MUTANTS {
        let mut div = DivergenceFile::default();
        if !matches!(
            compare(&mut make(m), &stream, &mut div, &opts()),
            Outcome::Unexplained(_)
        ) {
            missed.push(format!("{m:?}"));
        }
    }
    assert!(missed.is_empty(), "undetected stream mutants: {missed:?}");
}

#[test]
fn dump_mutants_are_detected() {
    assert_eq!(DUMP_MUTANTS.len(), 10);
    let stream = rich_stream();
    let mut missed = Vec::new();
    for &m in DUMP_MUTANTS {
        let mut div = DivergenceFile::default();
        if !matches!(
            compare(&mut make(m), &stream, &mut div, &opts()),
            Outcome::Unexplained(_)
        ) {
            missed.push(format!("{m:?}"));
        }
    }
    assert!(missed.is_empty(), "undetected dump mutants: {missed:?}");
}

#[test]
fn a_mutated_run_is_deterministic() {
    let stream = rich_stream();
    let first = compare(
        &mut make(Mutant::StreamCufOffByOne),
        &stream,
        &mut DivergenceFile::default(),
        &opts(),
    );
    let second = compare(
        &mut make(Mutant::StreamCufOffByOne),
        &stream,
        &mut DivergenceFile::default(),
        &opts(),
    );
    assert_eq!(first, second);
}
