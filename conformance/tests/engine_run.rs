//! `conformance run --engine` through the binary.

use std::process::Command;

fn run(args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_conformance"))
        .args(args)
        .output()
        .expect("run conformance");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn run_engine_prints_one_line_per_stream_and_a_tally() {
    let args = ["run", "--engine", "--tier", "smoke", "--corpus", "shape:*"];
    let (code, a) = run(&args);
    assert_eq!(code, Some(0), "a measurement, never a gate");
    let tally = a.lines().last().expect("a tally line");
    let n: Vec<usize> = tally
        .split_whitespace()
        .filter_map(|w| w.parse().ok())
        .collect();
    assert_eq!(n.len(), 6, "{tally}");
    assert_eq!(
        n[0],
        tililix_conformance::shapes::SHAPES.len(),
        "one stream per shape"
    );
    assert_eq!(
        n[1..].iter().sum::<usize>(),
        n[0],
        "the categories add up to the streams"
    );
    assert!(a.lines().count() > n[0]);
    assert_eq!(run(&args).1, a, "two runs print the same bytes");
}

#[test]
fn run_without_a_subject_flag_is_a_usage_error_naming_both() {
    let out = Command::new(env!("CARGO_BIN_EXE_conformance"))
        .args(["run"])
        .output()
        .expect("run conformance");
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--self") && err.contains("--engine"));
}
