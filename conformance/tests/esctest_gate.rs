//! The esctest2 log parser and the baseline arithmetic, on synthetic logs.

use std::collections::BTreeSet;

use tililix_conformance::esctest::{evaluate, parse_log, stable, KnownFile};

const GOOD: &str = "Run test: CUPTests.test_a\nPassed.\n\nRun test: CUPTests.test_b\nFails as expected: nope\n\nRun test: EDTests.test_c\nSkipped because terminal lacks requisite capability: vt520\n\nRun test: EDTests.test_d\nPassed.\n\n*** 2 tests passed, 2 known bugs, 0 tests failed ***\n";

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn a_finished_log_yields_the_pass_set() {
    let r = parse_log(GOOD).unwrap();
    assert_eq!(r.passed, set(&["CUPTests.test_a", "EDTests.test_d"]));
    assert_eq!(r.other, 2);
    assert!(r.failed.is_empty());
}

#[test]
fn failures_are_named_and_counted_against_the_summary() {
    let log = "Run test: A.t1\n*** TEST A.t1 FAILED:\nTraceback...\n\nRun test: A.t2\nPassed.\n\n*** 1 test passed, 0 known bugs, 1 TEST FAILED ***\nFailing tests:\nA.t1\n";
    let r = parse_log(log).unwrap();
    assert_eq!(r.failed, set(&["A.t1"]));
    assert_eq!(r.passed, set(&["A.t2"]));
}

#[test]
fn a_log_without_a_summary_is_an_unfinished_run() {
    let cut = GOOD.split("*** ").next().unwrap();
    assert!(parse_log(cut).unwrap_err().contains("did not finish"));
}

#[test]
fn a_summary_that_disagrees_with_the_lines_is_refused() {
    let bad = GOOD.replace("2 tests passed", "3 tests passed");
    assert!(parse_log(&bad).unwrap_err().contains("summary"));
}

#[test]
fn a_test_run_twice_is_refused() {
    let dup = "Run test: X.a\nPassed.\nRun test: X.a\nPassed.\n*** 2 tests passed, 0 known bugs, 0 tests failed ***\n".to_owned();
    assert!(parse_log(&dup).unwrap_err().contains("twice"));
}

#[test]
fn esctest_runner_tally_is_stable_across_three_runs() {
    let a = parse_log(GOOD).unwrap();
    assert!(stable(&[a.clone(), a.clone(), a.clone()]).is_ok());
    let flaky = parse_log(
        &GOOD
            .replace("Passed.\n\n*** 2", "Fails as expected: x\n\n*** 1")
            .replace("2 known bugs", "3 known bugs"),
    )
    .unwrap();
    let err = stable(&[a.clone(), flaky, a]).unwrap_err();
    assert!(err.contains("EDTests.test_d"), "{err}");
}

#[test]
fn the_engine_may_not_fall_below_the_baseline() {
    let b = set(&["a", "b", "c"]);
    assert!(evaluate(&b, &set(&["a", "b", "c", "d"]), &set(&[]), 0).is_empty());
    let errs = evaluate(&b, &set(&["a", "b"]), &set(&[]), 0);
    assert!(
        errs.iter().any(|e| e.contains("count"))
            && errs.iter().any(|e| e.contains("regression: c")),
        "{errs:?}"
    );
}

#[test]
fn a_known_missing_test_and_the_owner_floor_delta_are_allowed() {
    let b = set(&["a", "b", "c"]);
    assert!(evaluate(&b, &set(&["a", "b"]), &set(&["c"]), 1).is_empty());
    // A known test must still be below the count floor unless the delta covers it.
    assert!(!evaluate(&b, &set(&["a", "b"]), &set(&["c"]), 0).is_empty());
}

#[test]
fn esctest_known_test_that_passes_fails_the_run() {
    let b = set(&["a", "b", "c"]);
    let errs = evaluate(&b, &set(&["a", "b", "c"]), &set(&["c"]), 0);
    assert!(
        errs.iter().any(|e| e.contains("known test passes: c")),
        "{errs:?}"
    );
}

#[test]
fn a_known_test_outside_the_baseline_is_stale() {
    let errs = evaluate(&set(&["a"]), &set(&["a"]), &set(&["zzz"]), 0);
    assert!(
        errs.iter().any(|e| e.contains("not in the baseline: zzz")),
        "{errs:?}"
    );
}

#[test]
fn the_committed_known_file_parses_and_has_a_zero_floor_delta() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/esctest-known.toml"))
        .unwrap();
    let k = KnownFile::parse(&text).unwrap();
    assert_eq!(k.owner_floor_delta, 0);
    assert!(
        k.known.is_empty(),
        "entries arrive with the plan that creates each difference"
    );
    assert!(
        KnownFile::parse("[[known]]\ntest = \"a\"\n").is_err(),
        "an entry needs reason, authority and date"
    );
}

#[test]
fn the_committed_baseline_is_the_oracles_stable_pass_set_at_the_pinned_commit() {
    use tililix_conformance::esctest::BaselineFile;
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/esctest-baseline.toml");
    let text = std::fs::read_to_string(path).expect("esctest-baseline.toml is committed");
    assert!(text.len() < 64 * 1024, "{} bytes", text.len());
    let b = BaselineFile::parse(&text).unwrap();
    assert_eq!(b.commit, "2798f12149a19c3295e9b4853ab2da4b2eff1b2b");
    assert!(b.passed.len() > 300, "{} tests", b.passed.len());
    let mut sorted = b.passed.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted, b.passed, "sorted and without duplicates");
    assert!(
        b.passed.iter().all(|n| n.contains('.')),
        "names are Class.test"
    );
}

fn baseline(commit: &str, names: &[&str]) -> tililix_conformance::esctest::BaselineFile {
    tililix_conformance::esctest::BaselineFile {
        commit: commit.to_owned(),
        passed: names.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn known() -> KnownFile {
    KnownFile::parse("").unwrap()
}

#[test]
fn an_empty_baseline_never_holds() {
    use tililix_conformance::esctest::check_gate;
    let run = parse_log(GOOD).unwrap();
    let errors = check_gate(&baseline("c1", &[]), "c1", &run, &known());
    assert!(
        errors.iter().any(|e| e.contains("baseline is empty")),
        "{errors:?}"
    );
}

#[test]
fn a_baseline_of_another_commit_never_holds() {
    use tililix_conformance::esctest::check_gate;
    let run = parse_log(GOOD).unwrap();
    let b = baseline("old", &["CUPTests.test_a", "EDTests.test_d"]);
    let errors = check_gate(&b, "new", &run, &known());
    assert!(errors.iter().any(|e| e.contains("commit")), "{errors:?}");
}

#[test]
fn a_matching_baseline_and_run_hold() {
    use tililix_conformance::esctest::check_gate;
    let run = parse_log(GOOD).unwrap();
    let b = baseline("c1", &["CUPTests.test_a", "EDTests.test_d"]);
    assert!(check_gate(&b, "c1", &run, &known()).is_empty());
}

#[test]
fn a_run_that_executed_no_test_is_an_error() {
    let err = parse_log("*** 0 tests passed, 0 known bugs, 0 tests failed ***\n").unwrap_err();
    assert!(err.contains("no test"), "{err}");
}

#[test]
fn a_run_whose_tests_all_have_no_outcome_is_an_error() {
    let err = parse_log("Run test: A.t1\n\n*** 0 tests passed, 0 known bugs, 0 tests failed ***\n")
        .unwrap_err();
    assert!(err.contains("no test"), "{err}");
}

#[test]
fn a_run_with_a_zero_summary_is_an_error_even_with_outcome_lines() {
    let err = parse_log(
        "Run test: A.t1\nPassed.\n\n*** 0 tests passed, 0 known bugs, 0 tests failed ***\n",
    )
    .unwrap_err();
    assert!(err.contains("summary"), "{err}");
}
