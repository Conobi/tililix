//! Check (e) reads the speed session's printed report; the two fixtures pin both short-runs forms.
//! Numbers are task-clock nanoseconds and nanoseconds per input byte; `-instructions` and `-spread`
//! rows are never gated.

use tililix_conformance::gate::{gated_shapes, load_note, read_speed, Verdict};

const TODAY: &str = include_str!("data/speed_printer_today.txt");
const TASK_CLOCK: &str = include_str!("data/speed_report_task_clock.txt");
const SAMPLE: &str = include_str!("data/speed_report_sample.txt");
const COMING: &str = include_str!("data/speed_printer_coming.txt");

fn all_pass() -> String {
    gated_shapes()
        .iter()
        .map(|s| format!("{s}: oracle 100, engine 110, ratio 1.10, engine 5.0/B -> PASS\n"))
        .collect()
}

#[test]
fn gate_reads_the_speed_report() {
    for text in [TODAY, COMING] {
        let Verdict::Fail(why) = read_speed(text, true) else {
            panic!("today's numbers must fail");
        };
        for needle in [
            "ascii-flood: oracle",
            "ratio 3.92",
            "ratio 2.91",
            "ratio 1.65",
            "ratio 3.33",
            "ratio 1.21",
            "short-runs: oracle",
            "ratio 3.39",
        ] {
            assert!(why.contains(needle), "{needle} missing from {why}");
        }
        assert!(!why.contains("-rig"), "report-only rows are ignored: {why}");
    }
}

#[test]
fn a_passing_report_is_pass() {
    assert!(matches!(read_speed(&all_pass(), true), Verdict::Pass(_)));
}

#[test]
fn a_report_only_row_never_counts() {
    let text = format!("{}ascii-flood-long (not gated): oracle 1, engine 99, ratio 99.00, engine 1.0/B -> FAIL\nascii-flood-oracle-1000 (not gated): oracle 1, engine 99, ratio 99.00, engine 1.0/B -> FAIL\n", all_pass());
    assert!(matches!(read_speed(&text, true), Verdict::Pass(_)));
}

#[test]
fn a_verdict_that_disagrees_with_its_ratio_fails() {
    let text = all_pass().replace(
        "ascii-flood: oracle 100, engine 110, ratio 1.10, engine 5.0/B -> PASS",
        "ascii-flood: oracle 100, engine 300, ratio 3.00, engine 5.0/B -> PASS",
    );
    let Verdict::Fail(why) = read_speed(&text, true) else {
        panic!("must fail")
    };
    assert!(why.contains("disagrees"), "{why}");
}

#[test]
fn ratio_one_point_two_is_the_limit_for_every_shape() {
    let text = all_pass().replace("ratio 1.10", "ratio 1.20");
    assert!(matches!(read_speed(&text, true), Verdict::Pass(_)));
    let text = all_pass().replace(
        "ratio 1.10, engine 5.0/B -> PASS",
        "ratio 1.21, engine 5.0/B -> FAIL",
    );
    assert!(matches!(read_speed(&text, true), Verdict::Fail(_)));
}

#[test]
fn missing_short_runs_line_fails() {
    let text: String = all_pass()
        .lines()
        .filter(|l| !l.starts_with("short-runs"))
        .map(|l| format!("{l}\n"))
        .collect();
    let Verdict::Fail(why) = read_speed(&text, true) else {
        panic!("a missing required row fails")
    };
    assert!(why.contains("short-runs"), "{why}");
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
    let mut out = String::from("test engine_against_libghostty_per_shape ... ");
    out.push_str(&all_pass());
    assert!(
        matches!(read_speed(&out, true), Verdict::Pass(_)),
        "{:?}",
        read_speed(&out, true)
    );
    let fixture = format!("test engine_against_libghostty_per_shape ... {TODAY}");
    let Verdict::Fail(why) = read_speed(&fixture, true) else {
        panic!("today's numbers must fail");
    };
    assert!(why.contains("ascii-flood: oracle"), "{why}");
}

#[test]
fn instruction_and_spread_rows_are_not_gated() {
    let text = format!(
        "{}ascii-flood-instructions (not gated): oracle 1, engine 99, ratio 99.00, engine 1.0/B -> FAIL\nascii-flood-spread (not gated): oracle 1, engine 99, ratio 99.00, engine 1.0/B -> FAIL\n",
        all_pass()
    );
    assert!(matches!(read_speed(&text, true), Verdict::Pass(_)));
}

#[test]
fn the_task_clock_report_with_its_twelve_rows_passes() {
    assert!(matches!(read_speed(TASK_CLOCK, true), Verdict::Pass(_)));
    assert_eq!(gated_shapes().len(), 12);
}

#[test]
fn a_report_without_the_long_rows_fails_naming_them() {
    let text: String = TASK_CLOCK
        .lines()
        .filter(|l| !l.starts_with("wide-heavy-long"))
        .map(|l| format!("{l}\n"))
        .collect();
    let Verdict::Fail(why) = read_speed(&text, true) else {
        panic!("a missing required row fails")
    };
    assert!(why.contains("wide-heavy-long"), "{why}");
}

#[test]
fn todays_reports_lack_the_new_rows_and_fail() {
    for text in [TODAY, COMING] {
        let Verdict::Fail(why) = read_speed(text, true) else {
            panic!("fails")
        };
        assert!(
            why.contains("zwj-flood") && why.contains("short-runs-long"),
            "{why}"
        );
    }
}

#[test]
fn the_speed_sessions_own_report_fails_on_exactly_six_lines() {
    let Verdict::Fail(why) = read_speed(SAMPLE, true) else {
        panic!("the report has ratios above 1.2");
    };
    let failing = [
        "sgr-heavy",
        "wide-heavy",
        "short-runs",
        "sgr-heavy-long",
        "wide-heavy-long",
        "short-runs-long",
    ];
    for shape in failing {
        assert!(
            why.contains(&format!("{shape}: oracle")),
            "{shape} missing from {why}"
        );
    }
    assert_eq!(why.matches("-> FAIL").count(), failing.len(), "{why}");
    assert!(!why.contains("cup-heavy: oracle"), "1.19 passes: {why}");
    assert!(!why.contains("disagrees"), "{why}");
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
