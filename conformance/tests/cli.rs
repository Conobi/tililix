//! The binary's contract: exit codes and the shape of its output.

use std::process::{Command, Output};

fn conformance(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_conformance"))
        .args(args)
        .output()
        .expect("run conformance")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn no_command_is_a_usage_error() {
    let out = conformance(&[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("usage:"));
}

#[test]
fn help_succeeds_and_lists_the_commands() {
    let out = conformance(&["--help"]);
    assert_eq!(out.status.code(), Some(0));
    let help = text(&out.stdout);
    for cmd in ["run", "esctest", "speed", "fetch", "minimise"] {
        assert!(help.contains(cmd), "{cmd} missing from the help");
    }
}

#[test]
fn run_without_self_says_the_engine_comparison_is_not_available() {
    let out = conformance(&["run"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("--self"));
}

#[test]
fn unknown_commands_and_flags_are_usage_errors() {
    assert_eq!(conformance(&["frobnicate"]).status.code(), Some(2));
    assert_eq!(
        conformance(&["run", "--self", "--bogus"]).status.code(),
        Some(2)
    );
}

#[test]
fn a_self_run_over_a_filtered_corpus_passes() {
    let out = conformance(&["run", "--self", "--corpus", "case:ascii*"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("ok  case:ascii-print"));
}

#[test]
fn a_corpus_filter_that_matches_nothing_is_an_error() {
    assert_eq!(
        conformance(&["run", "--self", "--corpus", "nothing-matches-this"])
            .status
            .code(),
        Some(1)
    );
}

#[test]
fn minimise_prints_a_pasteable_case_for_a_seeded_defect() {
    let dir = std::env::temp_dir().join(format!("tililix-conf-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("stream.bin");
    std::fs::write(&file, b"junk\x1b[2;3r\x1b[3;1Hxy\r\nzz\r\nmore").unwrap();
    let out = conformance(&[
        "minimise",
        "--mutant",
        "StreamIgnoreDecstbm",
        "--rows",
        "4",
        "--cols",
        "10",
        file.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let report = text(&out.stdout);
    assert!(
        report.contains("[[case]]") && report.contains("input = "),
        "{report}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn speed_reports_not_run_without_counters_and_fails_the_switch_gate() {
    let out = conformance(&["speed"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let report = text(&out.stdout);
    if report.contains("not run here") {
        assert_eq!(
            conformance(&["speed", "--switch-gate"]).status.code(),
            Some(1)
        );
    }
}

#[test]
fn speed_child_feeds_a_file_and_exits() {
    let dir = std::env::temp_dir().join(format!("tililix-conf-child-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("in.bin");
    std::fs::write(&file, b"hello\x1b[1mworld\r\n").unwrap();
    let ok = conformance(&[
        "speed-child",
        "--subject",
        "oracle",
        "--input",
        file.to_str().unwrap(),
    ]);
    assert_eq!(ok.status.code(), Some(0));
    let bad = conformance(&[
        "speed-child",
        "--subject",
        "engine",
        "--input",
        file.to_str().unwrap(),
    ]);
    assert_eq!(bad.status.code(), Some(1));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn every_flag_the_gate_help_lists_is_accepted() {
    // `gate --only z` reaches the gate's own validation (exit 2 with its message) only when the
    // flags before it parse; an unknown flag is refused earlier with a different message.
    for flag in ["--smoke", "--full", "--nightly", "--first-run"] {
        let out = conformance(&["gate", flag, "--only", "z"]);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!err.contains("unknown flag"), "{flag}: {err}");
        assert!(err.contains("letters a to e"), "{flag}: {err}");
    }
}
