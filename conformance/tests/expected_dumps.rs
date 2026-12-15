//! The dump adapter is judged against hand-written expectations before it is trusted to judge
//! anything else (spec 2.14.7).

use std::path::PathBuf;

use tililix_conformance::dump::StateDump;
use tililix_conformance::expected::{check, flatten, load_dir};
use tililix_conformance::oracle::OracleSubject;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("dump")
}

#[test]
fn dump_adapter_matches_committed_expected_dumps() {
    let cases = load_dir(&dir()).expect("the committed dumps parse");
    assert!(cases.len() >= 12, "only {} expected dumps", cases.len());
    let mut failures = Vec::new();
    for case in &cases {
        if let Err(e) = check::<OracleSubject>(case) {
            failures.push(format!("{}: {e}", case.name));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_wrong_expectation_is_reported_with_both_values() {
    let mut cases = load_dir(&dir()).unwrap();
    let case = cases
        .iter_mut()
        .find(|c| c.name == "print-and-cursor")
        .unwrap();
    case.expect
        .insert("screen.0.text".into(), "not what is there".into());
    let err = check::<OracleSubject>(case).unwrap_err();
    assert!(
        err.contains("screen.0.text") && err.contains("not what is there") && err.contains("hi"),
        "{err}"
    );
}

#[test]
fn a_key_the_dump_does_not_have_fails_instead_of_passing() {
    let mut cases = load_dir(&dir()).unwrap();
    let case = cases
        .iter_mut()
        .find(|c| c.name == "print-and-cursor")
        .unwrap();
    case.expect.insert("screen.9.text".into(), String::new());
    assert!(check::<OracleSubject>(case)
        .unwrap_err()
        .contains("screen.9.text"));
}

#[test]
fn flatten_names_cells_replies_and_probes() {
    let mut d = StateDump::default();
    d.replies.push(b"\x1b[1;3R".to_vec());
    let flat = flatten(&d);
    assert_eq!(flat["replies.0"], "\\x1b[1;3R");
    assert_eq!(flat["size"], "0x0");
}
