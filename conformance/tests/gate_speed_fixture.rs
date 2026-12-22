//! The speed check reads the printed report: one gated row per real recording, synthetic shapes printed
//! beside them and never judged. Numbers are task-clock nanoseconds and nanoseconds per input byte.

use tililix_conformance::gate::{load_note, read_speed, Verdict};

/// The recordings the check is judged on, written out so that a shorter list in `captures.toml` shows here.
const RECORDINGS: [&str; 22] = [
    "bat-256",
    "bat-truecolor",
    "git-log-p",
    "ls-la-R",
    "tree",
    "eza-la-R",
    "cargo-test-colour",
    "plain-logs",
    "cjk-po-zh",
    "cjk-po-ja",
    "cjk-po-ko",
    "cjk-man",
    "accent-po",
    "accent-man",
    "vim-redraw",
    "htop-redraw",
    "btop-boxes",
    "text-ru",
    "text-el",
    "text-ja",
    "text-zh",
    "man-ru",
];

fn row(name: &str, ratio: &str, verdict: &str) -> String {
    format!("{name}: oracle 100, engine 110, ratio {ratio}, engine 5.0/B -> {verdict}\n")
}

/// A report in which every recording passes.
fn all_pass() -> String {
    RECORDINGS.iter().map(|n| row(n, "1.100", "PASS")).collect()
}

/// [`all_pass`] with the row of `name` replaced.
fn with_row(name: &str, replacement: &str) -> String {
    all_pass().replace(&row(name, "1.100", "PASS"), replacement)
}

fn failure(text: &str) -> String {
    match read_speed(text, true) {
        Verdict::Fail(why) => why,
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[test]
fn every_recording_within_the_limit_passes() {
    let Verdict::Pass(why) = read_speed(&all_pass(), true) else {
        panic!("{:?}", read_speed(&all_pass(), true));
    };
    assert!(why.contains("22 recordings"), "{why}");
}

#[test]
fn a_synthetic_shape_over_the_limit_passes() {
    let text = format!(
        "{}sgr-heavy (not gated): oracle 100, engine 300, ratio 3.000, engine 5.0/B\n\
         short-runs-long (not gated): oracle 100, engine 300, ratio 3.000, engine 5.0/B\n\
         sgr-heavy-spread (not gated): oracle min/median/max 1/2/3 ns, engine min/median/max 4/5/6 ns\n",
        all_pass()
    );
    assert!(matches!(read_speed(&text, true), Verdict::Pass(_)));
}

#[test]
fn a_recording_over_the_limit_fails() {
    let why = failure(&with_row("tree", &row("tree", "1.210", "FAIL")));
    assert!(
        why.contains("tree: oracle") && why.contains("1.210"),
        "{why}"
    );
}

#[test]
fn the_limit_itself_passes() {
    let text = with_row("tree", &row("tree", "1.200", "PASS"));
    assert!(matches!(read_speed(&text, true), Verdict::Pass(_)));
}

#[test]
fn a_verdict_that_disagrees_with_its_ratio_fails() {
    let why = failure(&with_row("tree", &row("tree", "3.000", "PASS")));
    assert!(why.contains("disagrees"), "{why}");
}

#[test]
fn a_missing_recording_fails_naming_it() {
    for name in RECORDINGS {
        let why = failure(&with_row(name, ""));
        assert!(why.contains(&format!("no row for: {name}")), "{why}");
    }
}

#[test]
fn a_duplicate_recording_fails_even_when_both_rows_pass() {
    let text = format!("{}{}", all_pass(), row("tree", "1.000", "PASS"));
    let why = failure(&text);
    assert!(why.contains("more than one row for: tree"), "{why}");
}

#[test]
fn an_unknown_name_fails() {
    let text = format!(
        "{}ascii-flood: oracle 100, engine 110, ratio 1.100, engine 5.0/B -> PASS\n",
        all_pass()
    );
    let why = failure(&text);
    assert!(why.contains("unknown name: ascii-flood"), "{why}");
}

#[test]
fn a_recording_not_evaluated_does_not_pass() {
    let text = with_row("tree", "tree: not evaluated: tree.4m: missing\n");
    let Verdict::NotRun(why) = read_speed(&text, true) else {
        panic!("{:?}", read_speed(&text, true));
    };
    assert!(why.contains("tree.4m: missing"), "{why}");
}

#[test]
fn a_failure_outweighs_a_recording_not_evaluated() {
    let text = with_row("tree", "tree: not evaluated: tree.4m: missing\n").replace(
        &row("cjk-man", "1.100", "PASS"),
        &row("cjk-man", "2.000", "FAIL"),
    );
    let why = failure(&text);
    assert!(why.contains("cjk-man") && why.contains("tree.4m"), "{why}");
}

#[test]
fn a_missing_profile_fails_saying_why() {
    let text = "speed: no profile-guided trainer: pgo.sh exit status 3\n";
    let why = failure(text);
    assert!(why.contains("no profile-guided trainer"), "{why}");
}

#[test]
fn missing_counters_is_not_run() {
    let text = "not run here: no hardware counters (needs perf and `sudo sysctl kernel.perf_event_paranoid=1`)\n";
    let Verdict::NotRun(why) = read_speed(text, true) else {
        panic!("not run")
    };
    assert!(why.contains("no hardware counters"), "{why}");
}

#[test]
fn speed_output_over_the_cap_is_not_run() {
    let big = "x\n".repeat(2_001);
    assert!(matches!(read_speed(&big, true), Verdict::NotRun(_)));
    let wide = "y".repeat(4 * 1024 * 1024 + 1);
    assert!(matches!(read_speed(&wide, true), Verdict::NotRun(_)));
}

#[test]
fn a_nonzero_exit_with_good_ratios_fails() {
    assert!(matches!(read_speed(&all_pass(), false), Verdict::Fail(_)));
}

#[test]
fn a_libtest_prefix_on_the_first_row_does_not_hide_it() {
    let out = format!(
        "test engine_against_libghostty_per_recording ... {}",
        all_pass()
    );
    assert!(
        matches!(read_speed(&out, true), Verdict::Pass(_)),
        "{:?}",
        read_speed(&out, true)
    );
}

#[test]
fn a_busy_machine_is_flagged_without_changing_anything_else() {
    assert_eq!(load_note(Some(0.5), 8), "load 0.5 on 8 CPUs");
    assert_eq!(load_note(Some(4.0), 8), "load 4 on 8 CPUs");
    assert_eq!(
        load_note(Some(4.5), 8),
        "speed: machine busy (load 4.5 on 8 CPUs), result not reliable"
    );
    assert_eq!(load_note(None, 8), "load unknown");
}
