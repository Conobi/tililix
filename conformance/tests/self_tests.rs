//! The harness proves it can see a difference: every self-test the gate relies on exists.

use std::path::PathBuf;

/// What the harness must be able to do, and the test that proves it.
const SELF_TESTS: [(&str, &str, &str); 14] = [
    (
        "compare detects a one-cell or one-colour difference",
        "mutants",
        "harness_detects_seeded_differences",
    ),
    (
        "compare detects a cursor difference",
        "mutants",
        "dump_mutants_are_detected",
    ),
    (
        "a mutated run is deterministic",
        "mutants",
        "a_mutated_run_is_deterministic",
    ),
    (
        "scanner finds cut points",
        "scanner",
        "ground_offsets_follow_sequence_ends",
    ),
    (
        "scanner never cuts a character",
        "scanner",
        "a_partial_utf8_character_is_not_a_boundary",
    ),
    (
        "ddmin minimality",
        "ddmin",
        "it_reduces_to_the_units_the_predicate_needs",
    ),
    (
        "ddmin never splits a sequence",
        "ddmin",
        "a_sequence_is_never_cut_in_two",
    ),
    (
        "a stale entry fails",
        "divergence",
        "stale_divergence_fails_the_run",
    ),
    (
        "an unexplained difference fails",
        "compare",
        "unexplained_mismatch_prints_a_minimised_case",
    ),
    (
        "a todo entry fails",
        "theirs_ours",
        "gate_b_needs_zero_unexplained_zero_todo_zero_stale",
    ),
    (
        "a filtered run skips the stale check",
        "gate",
        "a_not_selected_check_is_not_run",
    ),
    (
        "a mutant is killed",
        "mutants",
        "harness_detects_seeded_differences",
    ),
    (
        "an inverted resize policy is caught",
        "resize_matrix",
        "a_deliberately_wrong_resize_policy_is_caught",
    ),
    (
        "a suite with zero tests fails",
        "gate",
        "a_suite_with_zero_tests_run_is_fail",
    ),
];

#[test]
fn self_test_list_is_complete() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut missing = Vec::new();
    for (what, file, name) in SELF_TESTS {
        let text = std::fs::read_to_string(dir.join(format!("{file}.rs"))).unwrap_or_default();
        let declared = text.contains(&format!("fn {name}("));
        let ignored = text
            .split(&format!("fn {name}("))
            .next()
            .is_some_and(|before| before.lines().rev().take(3).any(|l| l.contains("#[ignore")));
        if !declared || ignored {
            missing.push(format!("{what}: {file}::{name}"));
        }
    }
    assert!(
        missing.is_empty(),
        "missing or ignored self-tests:\n{}",
        missing.join("\n")
    );
}
