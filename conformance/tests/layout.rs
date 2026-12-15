//! The harness reaches both subjects through path dependencies.

use std::process::Command;

#[test]
fn both_subjects_are_linked_through_path_dependencies() {
    let (oracle, engine) = tililix_conformance::subject_types();
    assert!(oracle.ends_with("::Terminal"), "oracle type: {oracle}");
    assert!(engine.contains("Mutex"), "engine type: {engine}");
}

#[test]
fn the_binary_without_a_command_prints_usage_and_exits_2() {
    let out = Command::new(env!("CARGO_BIN_EXE_conformance"))
        .output()
        .expect("run conformance");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("usage:"));
}
