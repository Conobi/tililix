//! The speed gate's arithmetic and its refusal to pass without counters.

use tililix_conformance::shapes::SHAPES;
use tililix_conformance::speed::{
    judge, parse_perf_csv, parse_task_clock_csv, GateReport, GateVerdict, SpeedResult,
};

#[test]
fn perf_csv_lines_are_parsed_and_unsupported_counters_are_errors() {
    let ok = "# started on Tue\n\n123456789,,instructions:u,2000000,100.00,,\n";
    assert_eq!(parse_perf_csv(ok).unwrap(), 123_456_789);
    let no = "<not supported>,,instructions:u,0,100.00,,\n";
    assert!(parse_perf_csv(no).unwrap_err().contains("not supported"));
    assert!(parse_perf_csv("").unwrap_err().contains("no instructions"));
}

#[test]
fn task_clock_is_read_in_nanoseconds_from_the_run_time_field() {
    let ok = "12.34,msec,task-clock,12345678,100.00,1.000,CPUs utilized\n";
    assert_eq!(parse_task_clock_csv(ok).unwrap(), 12_345_678);
    assert!(parse_task_clock_csv("<not supported>,,task-clock,0,0,,\n").is_err());
    assert!(parse_task_clock_csv("")
        .unwrap_err()
        .contains("no task-clock"));
}

#[test]
fn every_shape_may_cost_a_fifth_more_than_the_oracle() {
    assert!(matches!(
        judge("ascii-flood", 100.0, 120.0),
        SpeedResult::Pass { .. }
    ));
    assert!(matches!(
        judge("ascii-flood", 100.0, 120.1),
        SpeedResult::Fail { .. }
    ));
    assert!(matches!(
        judge("sgr-heavy", 100.0, 120.0),
        SpeedResult::Pass { .. }
    ));
    assert!(matches!(
        judge("sgr-heavy", 100.0, 120.1),
        SpeedResult::Fail { .. }
    ));
    assert!(
        matches!(judge("sgr-heavy", 0.0, 1.0), SpeedResult::NotEvaluated(_)),
        "a zero oracle count is no measurement"
    );
}

fn all(result: SpeedResult) -> GateReport {
    GateReport::new(
        SHAPES
            .iter()
            .map(|s| ((*s).to_owned(), result.clone()))
            .collect(),
    )
}

#[test]
fn speed_gate_without_counters_fails() {
    let report = GateReport::unavailable("perf_event_paranoid is 2");
    // In the switch-gate run no counters is a failure ...
    match report.verdict(true) {
        GateVerdict::Fail(why) => assert!(why.iter().any(|w| w.contains("counters")), "{why:?}"),
        other => panic!("expected Fail, got {other:?}"),
    }
    // ... elsewhere it only says it did not run.
    assert!(matches!(report.verdict(false), GateVerdict::NotRun(_)));
    assert!(!report.render().contains("PASS"));
}

#[test]
fn every_shape_must_pass_for_the_gate_to_pass() {
    let pass = SpeedResult::Pass { ratio: 1.0 };
    assert_eq!(all(pass.clone()).verdict(true), GateVerdict::Pass);
    let mut checks: Vec<_> = SHAPES
        .iter()
        .map(|s| ((*s).to_owned(), pass.clone()))
        .collect();
    checks[3].1 = SpeedResult::Fail {
        ratio: 1.4,
        limit: 1.2,
    };
    assert!(matches!(
        GateReport::new(checks).verdict(false),
        GateVerdict::Fail(_)
    ));
}

#[test]
fn a_shape_that_was_not_measured_counts_as_not_evaluated() {
    let report = GateReport::new(vec![(
        "ascii-flood".into(),
        SpeedResult::Pass { ratio: 1.0 },
    )]);
    assert!(matches!(report.verdict(false), GateVerdict::NotRun(_)));
    assert!(matches!(report.verdict(true), GateVerdict::Fail(_)));
}

#[test]
fn an_engine_count_of_zero_is_no_measurement() {
    assert!(matches!(
        judge("sgr-heavy", 1.0, 0.0),
        SpeedResult::NotEvaluated(_)
    ));
}

/// A stand-in `perf` that runs the measured command, writes a count, and exits like the command.
fn fake_perf(dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("perf");
    std::fs::write(
        &path,
        "#!/bin/sh\nwhile [ \"$1\" != -o ]; do shift; done\nout=$2; shift 3\n\"$@\"\nrc=$?\nprintf '12345,,instructions:u,1,100.00,,\\n' > \"$out\"\nexit $rc\n",
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[test]
fn a_measured_child_that_fails_fails_the_measurement_even_with_counts() {
    use tililix_conformance::speed::instructions_via;
    let dir = std::env::temp_dir().join(format!("tililix-conf-speed-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let perf = fake_perf(&dir);
    let ok = instructions_via(&perf, std::path::Path::new("/bin/true"), &[], &dir);
    assert_eq!(ok, Ok(12345));
    let bad = instructions_via(&perf, std::path::Path::new("/bin/false"), &[], &dir);
    assert!(
        bad.unwrap_err().contains("failed"),
        "a failing child must fail"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
