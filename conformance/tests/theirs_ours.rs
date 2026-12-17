//! What an entry states about each subject's text is checked, and the gate's tally rules.

use std::time::Duration;

use tililix_conformance::ddmin::ddmin_capped;
use tililix_conformance::diff::FieldDiff;
use tililix_conformance::differential::{judge_tally, Tally};
use tililix_conformance::divergence::{Context, DivergenceFile, Verdict};
use tililix_conformance::types::Size;

const ENTRY: &str = r#"
[[divergence]]
id = "tab-width"
class = "intended"
trigger = { seq = "CSI Pn g" }
fields = ["cursor.col"]
after = "stop"
theirs = "stops at 8"
ours = "stops at 4"
THEIRS_IS
OURS_IS
authority = "test"
decided = "2026-12-18"
"#;

fn file(theirs_is: &str, ours_is: &str) -> DivergenceFile {
    let text = ENTRY
        .replace("THEIRS_IS", theirs_is)
        .replace("OURS_IS", ours_is);
    DivergenceFile::parse(&text).unwrap_or_else(|e| panic!("{e}"))
}

fn diff(theirs: &str, ours: &str) -> FieldDiff {
    FieldDiff {
        path: "cursor.col".into(),
        at: String::new(),
        theirs: theirs.into(),
        ours: ours.into(),
    }
}

fn ctx() -> Context {
    Context::new(b"\x1b[3g", Size::new(24, 80))
}

#[test]
fn theirs_must_match_the_oracle_field() {
    let mut f = file("theirs_is = { \"cursor.col\" = \"8\" }", "");
    assert!(matches!(
        f.classify(&[diff("8", "4")], &ctx()),
        Verdict::Truncated(_)
    ));
    assert_eq!(f.classify(&[diff("5", "4")], &ctx()), Verdict::Unexplained);
}

#[test]
fn ours_must_match_the_engine_field() {
    let mut f = file("", "ours_is = { \"cursor.col\" = \"4\" }");
    assert!(matches!(
        f.classify(&[diff("8", "4")], &ctx()),
        Verdict::Truncated(_)
    ));
    assert_eq!(f.classify(&[diff("8", "5")], &ctx()), Verdict::Unexplained);
}

#[test]
fn an_entry_without_theirs_ours_is_a_wildcard() {
    let mut f = file("", "");
    assert!(matches!(
        f.classify(&[diff("anything", "else")], &ctx()),
        Verdict::Truncated(_)
    ));
}

#[test]
fn the_committed_entries_all_state_theirs_and_ours() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/divergences.toml"))
        .expect("file");
    let f = DivergenceFile::parse(&text).expect("parses");
    for e in f.entries() {
        assert!(
            e.theirs.is_some() && e.ours.is_some(),
            "{} states no theirs/ours",
            e.id
        );
    }
}

fn clean() -> Tally {
    Tally {
        streams: 10,
        equal: 10,
        ..Tally::default()
    }
}

#[test]
fn gate_b_needs_zero_unexplained_zero_todo_zero_stale() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/divergences.toml"))
        .expect("file");
    let plain = file("", "");
    assert!(judge_tally(&clean(), &plain, false).is_empty());
    let mut bad = clean();
    bad.unexplained = 1;
    assert!(judge_tally(&bad, &plain, false)
        .iter()
        .any(|w| w.contains("unexplained")));
    let todo = DivergenceFile::parse(
        &ENTRY
            .replace("THEIRS_IS", "")
            .replace("OURS_IS", "")
            .replace("intended", "todo"),
    )
    .expect("parses");
    assert!(judge_tally(&clean(), &todo, false)
        .iter()
        .any(|w| w.contains("todo")));
    // Stale: nothing fired in `plain`, so a full run reports it and a filtered run does not look.
    assert!(judge_tally(&clean(), &plain, true)
        .iter()
        .any(|w| w.contains("stale")));
    assert!(judge_tally(&clean(), &plain, false).is_empty());
    let _ = text;
}

#[test]
fn gate_b_does_not_hold_when_nothing_was_compared() {
    for t in [
        Tally::default(),
        Tally {
            streams: 5,
            no_checkpoints: 5,
            ..Tally::default()
        },
    ] {
        assert!(judge_tally(&t, &file("", ""), false)
            .iter()
            .any(|w| w.contains("no stream")));
    }
}

#[test]
fn truncated_streams_are_listed_per_entry() {
    let mut t = clean();
    t.truncated_by.insert("sgr-cut-colour-forms".into(), 3);
    assert!(t.summary().contains("truncated by sgr-cut-colour-forms: 3"));
}

#[test]
fn ddmin_stops_at_its_run_cap() {
    let input = vec![b'a'; 4096];
    let mut calls = 0usize;
    let out = ddmin_capped(&input, Duration::from_secs(30), 5, &mut |_| {
        calls += 1;
        true
    });
    assert!(out.timed_out);
    assert!(calls <= 5, "{calls} runs");
}
