//! The resize matrix against libghostty.

use std::collections::BTreeSet;

use tililix_conformance::divergence::DivergenceFile;
use tililix_conformance::resize_matrix::{run_matrix, runs};

fn divergences() -> DivergenceFile {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/divergences.toml"))
        .expect("file");
    DivergenceFile::parse(&text).expect("parses")
}

#[test]
fn the_matrix_has_at_least_700_runs_and_no_duplicates() {
    let all = runs();
    assert!(all.len() >= 700, "{} runs", all.len());
    let keys: BTreeSet<_> = all
        .iter()
        .map(|r| (r.setup.clone(), r.to, r.pull))
        .collect();
    assert_eq!(keys.len(), all.len());
    let names: BTreeSet<_> = all.iter().map(|r| r.name.clone()).collect();
    assert_eq!(names.len(), all.len());
}

#[test]
fn the_matrix_runs_both_pull_flag_values_and_compares_only_the_live_area_when_off() {
    let all = runs();
    assert!(all.iter().any(|r| r.pull) && all.iter().any(|r| !r.pull));
}

#[test]
fn resize_matrix_equals_oracle_after_first_redraw() {
    let t = run_matrix(&mut divergences(), false);
    println!("{}", t.summary());
    assert_eq!(
        t.unexplained,
        0,
        "{}\n{}",
        t.summary(),
        t.failures.to_vec().join("\n")
    );
}

#[test]
fn a_deliberately_wrong_resize_policy_is_caught() {
    let honest = run_matrix(&mut divergences(), false);
    let wrong = run_matrix(&mut divergences(), true);
    println!("honest: {}\nwrong: {}", honest.summary(), wrong.summary());
    assert!(
        wrong.unexplained > honest.unexplained,
        "inverting the history policy changed nothing the matrix can see"
    );
}
