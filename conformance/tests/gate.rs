//! The five-check report and the suite table of check (c).

use std::path::Path;
use std::process::Command;

use tililix_conformance::gate::{
    judge_suites, passed_count, run_gate, shuttle_target, suites, Check, GateReport, SuiteRun,
    Target, Verdict,
};

fn pass() -> Verdict {
    Verdict::Pass("ok".into())
}

fn report(eval: &mut dyn FnMut(Check) -> Verdict) -> GateReport {
    run_gate(eval, None)
}

#[test]
fn pass_needs_all_five_evaluated() {
    let r = report(&mut |c| {
        if c == Check::C {
            Verdict::NotRun("no tic".into())
        } else {
            pass()
        }
    });
    assert!(!r.pass());
    let text = r.render();
    assert!(text.contains("c suites: NOT RUN (no tic)"), "{text}");
    assert!(
        text.contains("gate: FAIL (0 failed, 1 not evaluated: c)"),
        "{text}"
    );
}

#[test]
fn fail_names_the_check_and_the_reason() {
    let r = report(&mut |c| {
        if c == Check::E {
            Verdict::Fail("ascii-flood ratio 3.92".into())
        } else {
            pass()
        }
    });
    let text = r.render();
    assert!(
        text.contains("e speed: FAIL (ascii-flood ratio 3.92)"),
        "{text}"
    );
    assert!(
        text.contains("gate: FAIL (1 failed, 0 not evaluated: e)"),
        "{text}"
    );
}

#[test]
fn render_prints_pass_only_for_all_five() {
    let all = report(&mut |_| pass());
    assert!(all.pass());
    assert!(all.render().ends_with("gate: PASS\n"));
    let subset = run_gate(&mut |_| pass(), Some(&[Check::A, Check::B]));
    assert!(!subset.pass());
    let text = subset.render();
    assert!(
        text.contains("gate: PARTIAL") && !text.contains("gate: PASS"),
        "{text}"
    );
}

#[test]
fn a_not_selected_check_is_not_run() {
    let subset = run_gate(&mut |_| pass(), Some(&[Check::D]));
    assert_eq!(
        subset.verdict(Check::A),
        &Verdict::NotRun("not selected".into())
    );
    assert!(matches!(subset.verdict(Check::D), Verdict::Pass(_)));
}

fn conformance(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_conformance"))
        .args(args)
        .output()
        .expect("run")
}

#[test]
fn gate_is_no_longer_a_usage_error() {
    assert_eq!(conformance(&["gate", "--help"]).status.code(), Some(0));
    assert_eq!(conformance(&["gate", "--bogus"]).status.code(), Some(2));
    assert_eq!(conformance(&["gate", "--only", "z"]).status.code(), Some(2));
}

#[test]
fn passed_count_sums_every_result_line() {
    let out = "test result: ok. 3 passed; 0 failed\ntest result: FAILED. 9 passed; 1 failed\ntest result: ok. 4 passed; 0 failed\n";
    assert_eq!(passed_count(out), 7);
}

#[test]
fn a_suite_with_zero_tests_run_is_fail() {
    let ok = |n| SuiteRun {
        ok: true,
        passed: n,
        skipped: None,
    };
    assert!(matches!(
        judge_suites(&[("a".into(), ok(3))]),
        Verdict::Pass(_)
    ));
    let Verdict::Fail(why) = judge_suites(&[("a".into(), ok(3)), ("b".into(), ok(0))]) else {
        panic!("fail")
    };
    assert!(why.contains("b: ran 0 tests"), "{why}");
    let bad = SuiteRun {
        ok: false,
        passed: 5,
        skipped: None,
    };
    assert!(matches!(
        judge_suites(&[("c".into(), bad)]),
        Verdict::Fail(_)
    ));
    let skipped = SuiteRun {
        ok: false,
        passed: 0,
        skipped: Some("tic is not installed".into()),
    };
    assert!(matches!(
        judge_suites(&[("t".into(), skipped)]),
        Verdict::NotRun(_)
    ));
}

#[test]
fn judging_no_suites_at_all_is_a_fail() {
    assert!(matches!(judge_suites(&[]), Verdict::Fail(_)));
}

#[test]
fn ignored_exhaustive_suites_are_in_the_list() {
    let all = suites(Path::new("/nonexistent"));
    let named: Vec<&str> = all
        .iter()
        .flat_map(|s| s.named.iter().map(|(_, n)| *n))
        .collect();
    for must in [
        "chunk_independence_params_exhaustive",
        "chunk_independence_strings_exhaustive",
        "kitty_stack_matches_the_model_to_depth_6",
    ] {
        assert!(named.contains(&must), "{must} is not in check (c)");
    }
    let labels: Vec<&str> = all.iter().map(|s| s.label.as_str()).collect();
    assert!(labels.iter().any(|l| l.contains("shuttle")));
}

#[test]
fn suite_names_exist() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for s in suites(Path::new("/nonexistent")) {
        for (target, name) in &s.named {
            let (args, label): (Vec<&str>, String) = match target {
                Target::Lib => (vec!["--lib"], "lib".into()),
                Target::Test(t) => (vec!["--test", t], (*t).to_owned()),
            };
            let out = Command::new("cargo")
                .args(["test", "--release", "-p", "tililix-engine", "--locked"])
                .args(&args)
                .args(["--", "--list", "--ignored"])
                .current_dir(&root)
                .output()
                .expect("cargo test --list");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(
                text.contains(name),
                "{name} is not an ignored test of {label}"
            );
        }
    }
    for t in [
        "storage_history_shuttle",
        "sync_shuttle",
        "kitty_pool_shuttle",
        "kitty_anim_prop",
    ] {
        assert!(
            root.join(format!("crates/tililix-engine/tests/{t}.rs"))
                .is_file(),
            "{t}"
        );
    }
}

#[test]
fn the_shuttle_target_is_not_under_the_shared_temp_dir() {
    let target = shuttle_target(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").as_path());
    assert!(!target.starts_with(std::env::temp_dir()), "{target:?}");
    assert!(target.ends_with("gate-shuttle"));
}
