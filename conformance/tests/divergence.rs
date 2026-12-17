//! The reviewed list of intended differences: what an entry may explain, and when it is stale.

use tililix_conformance::diff::FieldDiff;
use tililix_conformance::divergence::{Context, DivergenceFile, Verdict};
use tililix_conformance::types::Size;

fn file(text: &str) -> DivergenceFile {
    DivergenceFile::parse(text).unwrap_or_else(|e| panic!("{e}"))
}

fn diff(path: &str, theirs: &str, ours: &str) -> FieldDiff {
    FieldDiff {
        path: path.into(),
        at: String::new(),
        theirs: theirs.into(),
        ours: ours.into(),
    }
}

fn ctx(seqs: &str) -> Context {
    Context::new(seqs.as_bytes(), Size::new(24, 80))
}

const REP: &str = r#"
[[divergence]]
id = "rep-large-count"
class = "intended"
trigger = { seq = "CSI Pn b", when = "Pn > rows*cols" }
fields = ["cells", "cursor"]
after = "stop"
theirs = "repeats Pn times"
ours = "caps at the screen"
authority = "spec 7"
decided = "2026-12-15"
"#;

#[test]
fn divergence_entry_needs_both_values() {
    let one_sided = REP.replace("ours = \"caps at the screen\"\n", "");
    assert!(DivergenceFile::parse(&one_sided)
        .unwrap_err()
        .contains("theirs and ours"));
    let neither = REP
        .replace("theirs = \"repeats Pn times\"\n", "")
        .replace("ours = \"caps at the screen\"\n", "");
    assert!(
        DivergenceFile::parse(&neither).is_ok(),
        "an entry with neither value is allowed"
    );
}

#[test]
fn fields_are_never_empty_or_a_wildcard() {
    assert!(
        DivergenceFile::parse(&REP.replace(r#"["cells", "cursor"]"#, "[]"))
            .unwrap_err()
            .contains("fields")
    );
    assert!(
        DivergenceFile::parse(&REP.replace(r#"["cells", "cursor"]"#, r#"["*"]"#))
            .unwrap_err()
            .contains("fields")
    );
}

#[test]
fn an_unknown_class_or_trigger_is_refused() {
    assert!(DivergenceFile::parse(&REP.replace("intended", "wishful")).is_err());
    assert!(DivergenceFile::parse(&REP.replace("CSI Pn b", "frobnicate")).is_err());
    assert!(DivergenceFile::parse(&REP.replace("Pn > rows*cols", "Pn ?? 3")).is_err());
}

#[test]
fn entry_explains_only_listed_fields_after_its_trigger() {
    let mut f = file(REP);
    let before = ctx("abc");
    // No trigger yet: nothing is explained.
    assert_eq!(
        f.classify(&[diff("cells.text", "a", "b")], &before),
        Verdict::Unexplained
    );
    // The trigger occurred (a count above 1920), so cells and cursor are explained ...
    let after = ctx("abc\x1b[5000b");
    assert_eq!(
        f.classify(
            &[diff("cells.text", "a", "b"), diff("cursor.col", "1", "2")],
            &after
        ),
        Verdict::Truncated("rep-large-count".into())
    );
    // ... but a field outside the list is not.
    assert_eq!(
        f.classify(
            &[diff("cells.text", "a", "b"), diff("title", "x", "y")],
            &after
        ),
        Verdict::Unexplained
    );
}

#[test]
fn the_when_expression_gates_the_trigger() {
    let mut f = file(REP);
    assert_eq!(
        f.classify(&[diff("cells.text", "a", "b")], &ctx("\x1b[10b")),
        Verdict::Unexplained
    );
}

#[test]
fn fired_entry_truncates_the_stream() {
    let mut f = file(REP);
    let v = f.classify(&[diff("cells.text", "a", "b")], &ctx("\x1b[5000b"));
    assert_eq!(v, Verdict::Truncated("rep-large-count".into()));
    assert!(f.truncates("rep-large-count"));
}

#[test]
fn a_mask_entry_explains_without_truncating() {
    let masked = REP.replace("after = \"stop\"", "after = \"mask(title)\"");
    let mut f = file(&masked);
    let c = ctx("\x1b[5000b");
    assert_eq!(
        f.classify(&[diff("cells.text", "a", "b"), diff("title", "x", "y")], &c),
        Verdict::Explained("rep-large-count".into())
    );
}

#[test]
fn stale_divergence_fails_the_run() {
    let mut f = file(REP);
    assert_eq!(f.stale(), vec!["rep-large-count".to_owned()]);
    f.classify(&[diff("cells.text", "a", "b")], &ctx("\x1b[5000b"));
    assert!(f.stale().is_empty());
}

#[test]
fn a_trigger_that_changed_nothing_does_not_count_as_fired() {
    let mut f = file(REP);
    f.classify(&[], &ctx("\x1b[5000b"));
    assert_eq!(f.stale(), vec!["rep-large-count".to_owned()]);
}

#[test]
fn todo_entries_explain_but_are_counted() {
    let todo = REP.replace("intended", "todo");
    let mut f = file(&todo);
    f.classify(&[diff("cells.text", "a", "b")], &ctx("\x1b[5000b"));
    assert_eq!(f.open_todos(), vec!["rep-large-count".to_owned()]);
}

#[test]
fn after_seq_requires_an_earlier_matching_sequence() {
    let text = r#"
[[divergence]]
id = "needs-osc"
class = "intended"
trigger = { seq = "CSI Pn m", after_seq = ["OSC 4"] }
fields = ["colours"]
after = "mask(colours)"
authority = "test"
decided = "2026-12-15"
"#;
    let mut f = file(text);
    let d = [diff("colours.fg", "a", "b")];
    assert_eq!(f.classify(&d, &ctx("\x1b[1m")), Verdict::Unexplained);
    assert_eq!(
        f.classify(&d, &ctx("\x1b]4;1;rgb:00/00/00\x07\x1b[1m")),
        Verdict::Explained("needs-osc".into())
    );
}

#[test]
fn trigger_patterns_match_markers_literals_and_escapes() {
    let text = r#"
[[divergence]]
id = "p"
class = "intended"
trigger = { seq = ["CSI ? Pm h", "ESC c", "CSI 4 h"] }
fields = ["modes"]
after = "mask(modes)"
authority = "test"
decided = "2026-12-15"
"#;
    for (stream, hit) in [
        ("\x1b[?1049h", true),
        ("\x1bc", true),
        ("\x1b[4h", true),
        ("\x1b[5h", false),
        ("\x1b[1049h", false),
    ] {
        let mut f = file(text);
        let v = f.classify(&[diff("modes.alt_screen", "a", "b")], &ctx(stream));
        assert_eq!(v != Verdict::Unexplained, hit, "{stream:?}");
    }
}

#[test]
fn an_empty_token_in_a_trigger_needs_an_empty_parameter() {
    let text = r#"
[[divergence]]
id = "p"
class = "intended"
trigger = { seq = "CSI Pm empty m" }
fields = ["cells.attrs"]
after = "stop"
authority = "test"
decided = "2026-12-15"
"#;
    for (stream, hit) in [
        ("\x1b[1;m", true),
        ("\x1b[;m", true),
        ("\x1b[1:m", true),
        ("\x1b[2;;100m", true),
        ("\x1b[;5m", true),
        ("\x1b[1;2m", false),
        ("\x1b[1;0m", false),
        ("\x1b[1m", false),
        ("\x1b[m", false),
    ] {
        let mut f = file(text);
        let v = f.classify(&[diff("cells.attrs", "a", "b")], &ctx(stream));
        assert_eq!(v != Verdict::Unexplained, hit, "{stream:?}");
    }
}

#[test]
fn a_colon_in_a_trigger_needs_a_colon_group() {
    let text = r#"
[[divergence]]
id = "p"
class = "intended"
trigger = { seq = "CSI Pm : m" }
fields = ["cells.attrs"]
after = "stop"
authority = "test"
decided = "2026-12-15"
"#;
    for (stream, hit) in [
        ("\x1b[2:24m", true),
        ("\x1b[:3;7m", true),
        ("\x1b[2;24m", false),
        ("\x1b[1m", false),
    ] {
        let mut f = file(text);
        let v = f.classify(&[diff("cells.attrs", "a", "b")], &ctx(stream));
        assert_eq!(v != Verdict::Unexplained, hit, "{stream:?}");
    }
}

#[test]
fn a_resize_entry_explains_nothing_in_a_stream_that_never_resized() {
    let text = r#"
[[divergence]]
id = "r"
class = "intended"
trigger = { seq = "CSI Pn ; Pn H", when = "cols < 80", resize = true }
fields = ["cells.attrs"]
after = "stop"
authority = "test"
decided = "2026-12-15"
"#;
    let d = [diff("cells.attrs", "a", "b")];
    let stream = Context::new(b"\x1b[2;3H", Size::new(24, 40));
    assert_eq!(file(text).classify(&d, &stream), Verdict::Unexplained);
    let resized = Context::after_resize(b"\x1b[2;3H", Size::new(24, 40));
    assert_ne!(file(text).classify(&d, &resized), Verdict::Unexplained);
}

#[test]
fn the_committed_file_parses() {
    let text =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/divergences.toml")).unwrap();
    let f = DivergenceFile::parse(&text).unwrap();
    assert!(
        f.entries()
            .iter()
            .all(|e| !e.authority.is_empty() && !e.decided.is_empty()),
        "every committed entry names its authority and its decision date"
    );
}
