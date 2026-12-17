//! The smoke grammar run: 2,000 generated streams through both subjects, nothing unexplained.

use tililix_conformance::differential::run_streams;
use tililix_conformance::divergence::DivergenceFile;
use tililix_conformance::grammar::{streams, Options, SEED};

#[test]
fn smoke_grammar_run_has_no_unexplained() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/divergences.toml"))
        .expect("file");
    let mut div = DivergenceFile::parse(&text).expect("parses");
    let tally = run_streams(&streams(SEED, 2000, Options::default()), &mut div);
    println!("{}", tally.summary());
    let first: Vec<&String> = tally.failures.iter().take(400).collect();
    assert_eq!(
        tally.unexplained,
        0,
        "{} unexplained; the first {}:\n{}",
        tally.unexplained,
        first.len(),
        first
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
}
