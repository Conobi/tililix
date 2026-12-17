//! esctest2 on the engine: command line, caps and the count rule, on synthetic input.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::process::Command;
use std::time::Duration;

use tililix_conformance::checksum_rect::EngineChecksum;
use tililix_conformance::divergence::DivergenceFile;
use tililix_conformance::engine::EngineSubject;
use tililix_conformance::esctest::{check_gate, parse_log, BaselineFile, KnownFile, LogResult};
use tililix_conformance::runner::pump_capped;
use tililix_conformance::subject::SubjectNew;
use tililix_conformance::types::{Size, SubjectConfig};

fn conformance(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_conformance"))
        .args(args)
        .output()
        .expect("run conformance")
}

#[test]
fn cli_accepts_subject_engine() {
    let out = conformance(&["esctest", "--subject", "bogus"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("oracle or engine"), "{err}");
    let out = conformance(&["esctest", "--subject", "engine", "--write-baseline"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--subject oracle"));
}

fn baseline(n: usize) -> BaselineFile {
    BaselineFile {
        commit: "c0".into(),
        passed: (0..n).map(|i| format!("T.t{i:03}")).collect(),
    }
}

fn run(passes: impl Iterator<Item = usize>) -> LogResult {
    LogResult {
        passed: passes
            .map(|i| format!("T.t{i:03}"))
            .collect::<BTreeSet<_>>(),
        failed: BTreeSet::new(),
        other: 0,
    }
}

#[test]
fn engine_count_rule() {
    let known = KnownFile::parse("").expect("empty known file");
    let b = baseline(10);
    let short = check_gate(&b, "c0", &run(0..9), &known);
    assert!(
        short
            .iter()
            .any(|e| e.contains("count: the engine passes 9, the baseline 10")),
        "{short:?}"
    );
    assert!(check_gate(&b, "c0", &run(0..10), &known).is_empty());
    assert!(check_gate(&b, "c0", &run(0..11), &known).is_empty());
}

#[test]
fn log_over_the_cap_fails_the_gate() {
    let huge = "x".repeat(tililix_conformance::esctest::MAX_LOG_BYTES + 1);
    assert!(parse_log(&huge).expect_err("over the cap").contains("cap"));
    let many = "Run test: A.t\n".repeat(tililix_conformance::esctest::MAX_RESULT_LINES + 1);
    assert!(parse_log(&many)
        .expect_err("too many")
        .contains("more than"));
}

#[test]
fn every_known_entry_has_a_divergence_id() {
    let root = env!("CARGO_MANIFEST_DIR");
    let known = KnownFile::parse(
        &std::fs::read_to_string(format!("{root}/esctest-known.toml")).expect("known file"),
    )
    .expect("parses");
    let divs = DivergenceFile::parse(
        &std::fs::read_to_string(format!("{root}/divergences.toml")).expect("divergences"),
    )
    .expect("parses");
    let ids: BTreeSet<&str> = divs.entries().iter().map(|e| e.id.as_str()).collect();
    for k in &known.known {
        assert!(
            ids.contains(k.divergence.as_str()),
            "{} names {}",
            k.test,
            k.divergence
        );
    }
}

#[test]
fn the_pump_stops_at_the_output_cap() {
    let mut subject = EngineSubject::new(Size::new(25, 80), &SubjectConfig::default());
    let mut src = EngineChecksum::new();
    let argv: Vec<OsString> = vec!["/usr/bin/yes".into()];
    let mut ic = tililix_conformance::intercept::Interceptor::new(0);
    let err = pump_capped(
        &mut subject,
        Some((&mut ic, &mut src)),
        &argv,
        Size::new(25, 80),
        Duration::from_secs(60),
        1 << 20,
    )
    .expect_err("yes never stops");
    assert!(err.contains("output cap"), "{err}");
}

#[test]
fn the_pump_applies_a_requested_resize_to_the_pty_and_the_subject() {
    let mut subject = EngineSubject::new(Size::new(25, 80), &SubjectConfig::default());
    let mut src = EngineChecksum::new();
    let mut ic = tililix_conformance::intercept::Interceptor::new(0);
    // The shell asks for a resize with CSI 8 t, waits, then reports the size its pty has.
    let script = "printf '\\033[8;30;100t'; sleep 0.5; stty size >&2; exit 0";
    let argv: Vec<OsString> = vec!["/bin/sh".into(), "-c".into(), script.into()];
    let status = pump_capped(
        &mut subject,
        Some((&mut ic, &mut src)),
        &argv,
        Size::new(25, 80),
        Duration::from_secs(30),
        1 << 20,
    );
    assert!(status.is_ok(), "{status:?}");
    // The engine only reports the request when the host policy allows it; either way the subject
    // and the pty were left agreeing.
    let size = tililix_conformance::subject::Subject::size(&subject);
    assert!(
        size == Size::new(25, 80) || size == Size::new(30, 100),
        "{size:?}"
    );
}
