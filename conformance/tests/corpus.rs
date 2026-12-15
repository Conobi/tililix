//! The corpora the harness feeds: committed seed cases and seeded generators.

use std::path::PathBuf;
use std::time::Duration;

use tililix_conformance::compare::{compare, CompareOpts, Outcome};
use tililix_conformance::corpus::{load_cases, streams, Stream};
use tililix_conformance::divergence::DivergenceFile;
use tililix_conformance::expected::check;
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::scanner::scan;
use tililix_conformance::shapes::{generate, SHAPES};
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Level, SubjectConfig};

fn cases_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("cases")
}

fn oracle(s: &Stream) -> OracleSubject {
    OracleSubject::new(s.size, &SubjectConfig::default())
}

#[test]
fn seed_cases_load_with_both_input_forms() {
    let cases = load_cases(&cases_dir()).unwrap();
    assert!(cases.len() >= 13, "{} seed cases", cases.len());
    assert!(cases.iter().all(|c| c.bytes().is_ok()));
}

#[test]
fn seed_cases_match_their_hand_derived_expectations() {
    let mut failures = Vec::new();
    for case in load_cases(&cases_dir()).unwrap() {
        if let Err(e) = check::<OracleSubject>(&case) {
            failures.push(format!("{}: {e}", case.name));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn shapes_are_deterministic_distinct_and_whole() {
    assert_eq!(SHAPES.len(), 8);
    let mut seen = Vec::new();
    for name in SHAPES {
        let a = generate(name, 7, 5000).unwrap();
        assert_eq!(
            a,
            generate(name, 7, 5000).unwrap(),
            "{name} is not deterministic"
        );
        assert_ne!(
            a,
            generate(name, 8, 5000).unwrap(),
            "{name} ignores its seed"
        );
        assert!(a.len() >= 5000, "{name} is short");
        assert_eq!(
            *scan(&a).ground.last().unwrap(),
            a.len(),
            "{name} ends inside a sequence"
        );
        assert!(!seen.contains(&a), "{name} equals another shape");
        seen.push(a);
    }
    assert!(generate("nope", 1, 10).is_none());
}

#[test]
fn oracle_equals_oracle_on_every_corpus() {
    let all = streams(&cases_dir(), 30_000).unwrap();
    assert!(all.len() >= 21);
    let opts = CompareOpts {
        minimise_budget: Duration::from_secs(5),
        ..CompareOpts::default()
    };
    for s in &all {
        let mut div = DivergenceFile::default();
        let out = compare(&mut || (oracle(s), oracle(s)), &s.bytes, &mut div, &opts);
        assert!(matches!(out, Outcome::Equal { .. }), "{}: {out:?}", s.name);
    }
}

#[test]
fn oracle_is_chunk_invariant_on_every_corpus() {
    for s in streams(&cases_dir(), 20_000).unwrap() {
        let ground = scan(&s.bytes).ground;
        let mut whole = oracle(&s);
        whole.feed(&s.bytes);
        let want = whole.dump(Level::L1);
        // Sixteen evenly chosen ground cuts, plus every cut for short streams.
        let step = (ground.len() / 16).max(1);
        for &cut in ground.iter().step_by(step) {
            let mut split = oracle(&s);
            split.feed(&s.bytes[..cut]);
            split.feed(&s.bytes[cut..]);
            assert_eq!(split.dump(Level::L1), want, "{} cut at {cut}", s.name);
        }
    }
}

#[test]
fn a_broken_hex_input_is_an_error_not_a_panic() {
    let dir = std::env::temp_dir().join(format!("tililix-conf-hex-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("bad.toml"),
        "[[case]]\nname = \"bad\"\nrows = 1\ncols = 1\ninput_hex = \"abc\"\n",
    )
    .unwrap();
    let cases = load_cases(&dir).unwrap();
    assert!(cases[0].bytes().unwrap_err().contains("odd"));
    std::fs::remove_dir_all(&dir).unwrap();
}
