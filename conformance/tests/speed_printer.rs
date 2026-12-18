//! Speed comparison: the engine's parse-and-print path against libghostty on the harness's own shapes.
//!
//! Run: cargo test --release --manifest-path conformance/Cargo.toml --test speed_printer -- --ignored --nocapture
//! Needs `perf` and `perf_event_paranoid <= 1`; without counters it prints "not run here" and passes. Gated, at
//! 1.2 times the oracle (speed::judge): task-clock time, minimum of interleaved runs per side with idle subtracted,
//! on the eight shapes at 4 MiB and on the four `{shape}-long` floods of 16 to 36 MiB (`SPEED_LONG=1`, or no
//! `SPEED_ONLY`). The gated engine is the product facade (`Engine::feed`, the code the app calls) and the gated
//! oracle is libghostty as the app runs it, with unlimited lines (`speed::app_oracle_config`). Printed and never
//! judged: the run spread on `{name}-spread`, the exact per-change instruction counts on `{name}-instructions`, the
//! Rig (parser, decoder and printer without the apply loop) on `{shape}-rig`, the 1,000-line oracle on
//! `{shape}-oracle-1000`, `sgr-heavy` without any maintenance (the path a host that never gets a call degrades to)
//! and the cost of draining the compression both subjects leave for idle time. The engine calls `maintain` after
//! each 64 KiB chunk the way a host does during a flood: a busy call, so deferred freeze work runs but no idle
//! compression does, and libghostty compresses nothing either.

use std::fmt::Write as _;
use std::process::Command;
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::shapes::{generate, Rng};
use tililix_conformance::speed::{
    app_oracle_config, judge, parse_perf_csv, parse_task_clock_csv, SpeedResult,
};
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Size, SubjectConfig};

const SHAPES: [&str; 8] = [
    "ascii-flood",
    "sgr-heavy",
    "cup-heavy",
    "wide-heavy",
    "scroll-region-heavy",
    "combining-flood",
    "zwj-flood",
    "short-runs",
];
const LEN: usize = 4 << 20;
/// Interleaved runs per side of every timed row, and of the idle measurement.
const RUNS: usize = 10;
/// Printed once above the table: how the gated figures are taken.
const HEADER: &str = "speed: task-clock, N=10 interleaved runs per side, minimum; idle = minimum of 10 empty-input runs per side, subtracted";

/// Floods gated on their own `{shape}-long` rows: at least twice the rows a 4 MiB feed keeps in the raw budget.
/// Each is `(row name, shape, bytes)`.
const LONG: [(&str, &str, usize); 4] = [
    ("ascii-flood-long", "ascii-flood", 16 << 20),
    ("sgr-heavy-long", "sgr-heavy", 36 << 20),
    ("wide-heavy-long", "wide-heavy", 16 << 20),
    ("short-runs-long", "short-runs", 16 << 20),
];

/// Every gated row name: the eight shapes at 4 MiB and the four long floods.
fn gated_names() -> Vec<&'static str> {
    SHAPES
        .iter()
        .copied()
        .chain(LONG.iter().map(|&(name, ..)| name))
        .collect()
}

/// The gated row: `{name}: oracle {o}, engine {e}, ratio {r:.2}, engine {x:.1}/B -> PASS|FAIL`, with `o` and `e`
/// in task-clock nanoseconds and `x` the engine's nanoseconds per input byte (`len`).
fn verdict_line(name: &str, o: f64, e: f64, len: usize, verdict: &str) -> String {
    format!(
        "{name}: oracle {o:.0}, engine {e:.0}, ratio {:.2}, engine {:.1}/B -> {verdict}",
        e / o.max(1.0),
        e / len as f64
    )
}

/// The verdict pattern `<name>: oracle <n>, engine <n>, ratio <d.dd>, engine <d.d>/B -> PASS|FAIL` with a gated
/// name, matched by hand: the conformance crate takes no regex dependency.
fn is_verdict(line: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let fixed = |s: &str, places: usize| {
        s.split_once('.')
            .is_some_and(|(i, f)| digits(i) && f.len() == places && digits(f))
    };
    let Some((name, rest)) = line.split_once(": oracle ") else {
        return false;
    };
    let Some((o, rest)) = rest.split_once(", engine ") else {
        return false;
    };
    let Some((e, rest)) = rest.split_once(", ratio ") else {
        return false;
    };
    let Some((ratio, rest)) = rest.split_once(", engine ") else {
        return false;
    };
    let Some((per_byte, verdict)) = rest.split_once("/B -> ") else {
        return false;
    };
    gated_names().contains(&name)
        && digits(o)
        && digits(e)
        && fixed(ratio, 2)
        && fixed(per_byte, 1)
        && matches!(verdict, "PASS" | "FAIL")
}

/// The `expected` names no verdict line in `lines` carries.
fn missing_gated<'a>(lines: &[String], expected: &[&'a str]) -> Vec<&'a str> {
    expected
        .iter()
        .copied()
        .filter(|name| {
            !lines
                .iter()
                .any(|l| is_verdict(l) && l.starts_with(&format!("{name}: ")))
        })
        .collect()
}

/// The value of a measurement the harness cannot go on without; panics naming `row` once counters worked.
fn required<T>(row: &str, what: &str, value: Option<T>) -> T {
    value.unwrap_or_else(|| panic!("{row}: {what} failed"))
}

/// Minimum, median and maximum of `runs` (sorted in place; the median is the upper middle).
fn spread(runs: &mut [u64]) -> (u64, u64, u64) {
    runs.sort_unstable();
    (runs[0], runs[runs.len() / 2], runs[runs.len() - 1])
}

fn spread_line(name: &str, o: (u64, u64, u64), e: (u64, u64, u64)) -> String {
    format!(
        "{name}-spread (not gated): oracle min/median/max {}/{}/{} ns, engine min/median/max {}/{}/{} ns",
        o.0, o.1, o.2, e.0, e.1, e.2
    )
}

fn instructions_line(name: &str, o: f64, e: f64) -> String {
    format!(
        "{name}-instructions (not gated): oracle {o:.0}, engine {e:.0}, ratio {:.2}",
        e / o.max(1.0)
    )
}

fn rig_line(shape: &str, facade: f64, rig: f64) -> String {
    format!(
        "{shape}-rig (not gated): engine {rig:.0} ({:.1}/B), facade share {:.1} instructions per byte",
        rig / LEN as f64,
        (facade - rig) / LEN as f64
    )
}

fn oracle_1000_line(shape: &str, o1000: f64) -> String {
    format!(
        "{shape}-oracle-1000 (not gated): oracle {o1000:.0} ({:.1}/B)",
        o1000 / LEN as f64
    )
}

/// Mode 2027 on, then `base` followed by `unit` repeated `per_cell` times, again and again, until `len` bytes.
fn flood(base: &str, unit: &str, per_cell: usize, len: usize) -> Vec<u8> {
    let mut out = String::from("\x1b[?2027h");
    while out.len() < len {
        out.push_str(base);
        for _ in 0..per_cell {
            out.push_str(unit);
        }
    }
    out.into_bytes()
}

/// Text runs of 1 to 8 printable bytes between SGRs, a CRLF now and then: the shape of prompts and TUIs.
fn short_runs(len: usize) -> Vec<u8> {
    let mut rng = Rng::new(0x5107_0000_0000_0001);
    let mut out = String::new();
    while out.len() < len {
        let sgr = [0, 1, 31, 32, 34, 36, 90][rng.below(7) as usize];
        let _ = write!(out, "\x1b[{sgr}m");
        for _ in 0..=rng.below(8) {
            out.push(char::from(0x21 + rng.below(0x5d) as u8));
        }
        if rng.below(12) == 0 {
            out.push_str("\r\n");
        }
    }
    out.into_bytes()
}

#[test]
#[ignore = "child of the speed comparison"]
fn speed_child() {
    let subject = std::env::var("SPEED_SUBJECT").unwrap_or_default();
    let shape = std::env::var("SPEED_SHAPE").unwrap_or_default();
    let reads_input = subject != "dump" && std::env::var("SPEED_INPUT").is_ok();
    // Bytes to generate (`dump` only): the 4 MiB default, or the long-row length.
    let len = std::env::var("SPEED_LEN")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(LEN);
    let bytes = match shape.as_str() {
        // No shape (a bare `--ignored` run reaches this child without one) does nothing, as `idle` does.
        "" | "idle" => Vec::new(),
        _ if reads_input => Vec::new(),
        // One cell with a growing cluster (mode 2027 on), then a fresh cell every 200 scalars.
        "combining-flood" => flood("e", "\u{301}", 200, len),
        "zwj-flood" => flood("\u{1F468}", "\u{200D}\u{1F469}", 100, len),
        "short-runs" => short_runs(len),
        _ => generate(&shape, 1, len).expect("a known shape"),
    };
    // Profiling: `SPEED_INPUT=<file>` with subject `dump` writes the shape there, and any other subject reads it
    // back instead of generating, so a profile holds only the subject's own work.
    let bytes = match std::env::var("SPEED_INPUT") {
        Ok(path) if subject == "dump" => {
            std::fs::write(&path, &bytes).expect("a writable path");
            Vec::new()
        }
        Ok(path) => std::fs::read(path).expect("a readable file"),
        Err(_) => bytes,
    };
    match subject.as_str() {
        "generate" | "dump" => {}
        "oracle" | "oracle-drain" | "oracle-1000" => {
            let config = if subject == "oracle-1000" {
                SubjectConfig::default()
            } else {
                app_oracle_config()
            };
            let mut o = OracleSubject::new(Size::new(24, 80), &config);
            bytes.chunks(64 << 10).for_each(|c| o.feed(c));
            if subject == "oracle-drain" {
                o.compress_until_done();
            }
        }
        _ => {}
    }
}

/// Whether `SPEED_ONLY` (a comma list; empty means every shape) names `shape`.
fn selected(only: &str, shape: &str) -> bool {
    only.is_empty() || only.split(',').any(|s| s == shape)
}

#[test]
fn an_empty_selection_means_every_shape() {
    assert!(SHAPES.iter().all(|s| selected("", s)));
    assert!(selected("cup-heavy,short-runs", "short-runs"));
    assert!(!selected("cup-heavy", "short-runs"));
}

/// The count in `perf stat` output, only when the measured child exited successfully (perf forwards its status).
fn counted_if_succeeded(child_succeeded: bool, perf_stderr: &str) -> Option<u64> {
    if !child_succeeded {
        return None;
    }
    parse_perf_csv(perf_stderr).ok()
}

#[test]
fn a_failed_child_yields_no_count() {
    let out = "175212,,instructions:u,580999,100,00,,\n";
    assert_eq!(counted_if_succeeded(true, out), Some(175_212));
    assert_eq!(counted_if_succeeded(false, out), None);
    assert_eq!(
        counted_if_succeeded(true, "<not supported>,,instructions:u,0,0,,\n"),
        None
    );
    assert_eq!(counted_if_succeeded(true, ""), None);
}

/// Every ungated line the table prints, built by the real formatters.
fn every_new_line() -> Vec<String> {
    vec![
        rig_line("ascii-flood", 1.0e8, 4.2e7),
        oracle_1000_line("ascii-flood", 5.0e7),
        spread_line("ascii-flood", (1, 2, 3), (4, 5, 6)),
        spread_line("sgr-heavy-long", (1, 2, 3), (4, 5, 6)),
        instructions_line("ascii-flood", 9.0e8, 2.0e9),
        instructions_line("sgr-heavy-long", 9.0e8, 2.0e9),
        "ascii-flood-worst-head (not gated): 9.1/B".to_owned(),
        "sgr-heavy-no-maintenance (not gated): oracle 1, engine 2, ratio 2.00, engine 0.0/B"
            .to_owned(),
    ]
}

#[test]
fn the_gated_set_is_the_twelve_rows() {
    let mut names = gated_names();
    assert_eq!(names.len(), 12);
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 12);
    for long in [
        "ascii-flood-long",
        "sgr-heavy-long",
        "wide-heavy-long",
        "short-runs-long",
    ] {
        assert!(names.contains(&long), "{long}");
    }
    for shape in SHAPES {
        assert!(names.contains(&shape), "{shape}");
    }
}

#[test]
fn the_verdict_pattern_matches_exactly_the_gated_lines_and_none_of_the_others() {
    // Key mutation: a new line starts with `{gated name}: `.
    for name in gated_names() {
        for verdict in ["PASS", "FAIL"] {
            let line = verdict_line(name, 4.0e7, 6.0e7, LEN, verdict);
            assert!(is_verdict(&line), "{line}");
        }
    }
    let original =
        "cup-heavy: oracle 311186049, engine 513760000, ratio 1.65, engine 122.5/B -> FAIL";
    assert!(is_verdict(original));
    for bad in [
        "short-runs: oracle 1, engine 2, ratio 0.50, engine 0.0/B -> PASS (at or below the base)",
        "ascii-flood: oracle 1, engine 2, ratio 0.5, engine 0.0/B -> PASS",
        "ascii-flood: oracle 1, engine 2, ratio 0.50, engine 0.00/B -> PASS",
        "zig-flood: oracle 1, engine 2, ratio 0.50, engine 0.0/B -> PASS",
        "ascii-flood-long (not gated): 16 MiB, oracle 1, engine 2, ratio 0.50",
        " ascii-flood: oracle 1, engine 2, ratio 0.50, engine 0.0/B -> PASS",
    ] {
        assert!(!is_verdict(bad), "{bad}");
    }
    for line in every_new_line() {
        assert!(!is_verdict(&line), "{line}");
        assert!(
            !gated_names()
                .iter()
                .any(|s| line.starts_with(&format!("{s}: "))),
            "{line}"
        );
    }
}

#[test]
fn a_full_run_prints_all_twelve_gated_rows() {
    let mut lines: Vec<String> = gated_names()
        .iter()
        .map(|n| verdict_line(n, 4.0e7, 6.0e7, LEN, "PASS"))
        .collect();
    let all = gated_names();
    assert!(missing_gated(&lines, &all).is_empty());
    let dropped = lines.remove(7);
    assert_eq!(missing_gated(&lines, &all), ["short-runs"]);
    // A gated name only in an ungated line does not count.
    lines.push(spread_line("short-runs", (1, 2, 3), (4, 5, 6)));
    assert_eq!(missing_gated(&lines, &all), ["short-runs"]);
    // A selection is checked against its own names only.
    assert!(missing_gated(&lines, &["cup-heavy"]).is_empty());
    assert_eq!(missing_gated(&lines, &["short-runs"]), ["short-runs"]);
    lines.push(dropped);
    assert!(missing_gated(&lines, &all).is_empty());
}

#[test]
#[should_panic(expected = "wide-heavy: the oracle child failed")]
fn a_failing_child_after_the_probe_panics_with_the_row_name() {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "exit 3"]);
    required("wide-heavy", "the oracle child", instructions(cmd));
}

#[test]
fn a_present_measurement_passes_through() {
    assert_eq!(required("row", "what", Some(7)), 7);
}

#[test]
fn the_spread_is_minimum_median_maximum() {
    assert_eq!(spread(&mut [5, 1, 9, 3, 7, 2, 8, 4, 6, 10]), (1, 6, 10));
}

#[test]
fn short_runs_is_judged_at_one_and_a_fifth_like_every_shape() {
    assert!(matches!(
        judge("short-runs", 100.0, 120.0),
        SpeedResult::Pass { .. }
    ));
    assert!(matches!(
        judge("short-runs", 100.0, 120.1),
        SpeedResult::Fail { .. }
    ));
}

#[test]
fn the_app_mode_oracle_keeps_unlimited_lines_and_the_default_stays_a_thousand() {
    assert_eq!(
        tililix_conformance::speed::app_oracle_config().scrollback,
        None
    );
    assert_eq!(SubjectConfig::default().scrollback, Some(1000));
}

#[test]
fn the_app_mode_oracle_prunes_nothing_in_a_scrolling_flood() {
    let bytes = generate("ascii-flood", 1, 1 << 20).expect("a known shape");
    let lines = bytes.iter().filter(|&&b| b == b'\n').count() as u64;
    let mut app = OracleSubject::new(Size::new(24, 80), &app_oracle_config());
    let mut capped = OracleSubject::new(Size::new(24, 80), &SubjectConfig::default());
    for chunk in bytes.chunks(64 << 10) {
        app.feed(chunk);
        capped.feed(chunk);
    }
    assert!(
        app.retained_rows() >= lines,
        "{} < {lines}",
        app.retained_rows()
    );
    assert!(
        capped.retained_rows() < lines,
        "the 1,000-line oracle should have pruned"
    );
}

#[test]
fn a_failing_child_is_not_counted_by_perf() {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "exit 3"]);
    // Without counters here the result is None as well; with them the failed status must still give None.
    assert_eq!(instructions(cmd), None);
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "exit 3"]);
    assert_eq!(task_clock(cmd), None);
}

#[test]
fn a_scratch_dir_refuses_an_existing_path_and_is_removed_on_drop() {
    use std::os::unix::fs::PermissionsExt;
    let root = ScratchDir::create_in(&std::env::temp_dir(), "speed-printer-test").expect("created");
    let mode = std::fs::metadata(&root.0)
        .expect("exists")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    let taken = root.0.join("taken");
    let first = ScratchDir::create_at(taken.clone()).expect("a fresh path");
    let err = ScratchDir::create_at(taken.clone())
        .err()
        .expect("an existing dir is refused");
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    // A planted symlink, to a directory or to nothing, is refused rather than followed.
    for (name, to) in [
        ("link-to-dir", taken.clone()),
        ("dangling", root.0.join("absent")),
    ] {
        let planted = root.0.join(name);
        std::os::unix::fs::symlink(&to, &planted).expect("symlink");
        assert!(ScratchDir::create_at(planted).is_err());
    }
    assert!(!root.0.join("absent").exists());
    drop(first);
    assert!(!taken.exists());
    let path = root.0.clone();
    drop(root);
    assert!(!path.exists());
}

/// The stderr of `cmd` under `perf stat -e {event}` (C locale, so the CSV keeps its dot), or `None` without
/// counters or when the child fails.
fn perf_stat(cmd: Command, event: &str) -> Option<String> {
    let out = Command::new("perf")
        .args(["stat", "-x,", "-e", event, "--"])
        .arg(cmd.get_program())
        .args(cmd.get_args())
        .envs(cmd.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))))
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stderr).into_owned())
}

/// User instructions of `cmd` under `perf stat`, or `None` without counters or when the child fails.
fn instructions(cmd: Command) -> Option<u64> {
    let text = perf_stat(cmd, "instructions:u")?;
    counted_if_succeeded(true, &text)
}

/// Task-clock nanoseconds (user plus kernel CPU time of the fresh process) of `cmd`, or `None` as `instructions`.
///
/// `perf stat` over `getrusage`: it reads the same per-task clock but reports it in whole nanoseconds, where
/// `RUSAGE_CHILDREN` deltas are tick-sampled on some kernels, and the harness already depends on perf.
fn task_clock(cmd: Command) -> Option<u64> {
    parse_task_clock_csv(&perf_stat(cmd, "task-clock")?).ok()
}

/// A private scratch directory, removed with the guard on every path out of the test.
struct ScratchDir(std::path::PathBuf);

impl ScratchDir {
    /// Creates `<parent>/<prefix>-<pid>-<nanos>-<n>` mode 0700, failing if the path exists (never follows a
    /// planted symlink or reuses a directory); a few other names are tried on `AlreadyExists`.
    fn create_in(parent: &std::path::Path, prefix: &str) -> std::io::Result<Self> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        for attempt in 0..8u32 {
            let path = parent.join(format!("{prefix}-{}-{nanos}-{attempt}", std::process::id()));
            match Self::create_at(path) {
                Ok(dir) => return Ok(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(std::io::ErrorKind::AlreadyExists.into())
    }

    /// Creates exactly `path` mode 0700, not its parents; fails if anything (a symlink included) is there.
    fn create_at(path: std::path::PathBuf) -> std::io::Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The oracle's own test binary running `subject` over the recorded `input`.
fn oracle_cmd(subject: &str, shape: &str, input: &str) -> Option<Command> {
    let mut cmd = Command::new(std::env::current_exe().ok()?);
    cmd.args([
        "--ignored",
        "--exact",
        "speed_child",
        "--nocapture",
        "--test-threads=1",
    ])
    .env("SPEED_SUBJECT", subject)
    .env("SPEED_SHAPE", shape)
    .env("SPEED_INPUT", input);
    Some(cmd)
}

/// The engine child (no libghostty on its link line) in `mode` over the recorded `input`.
fn engine_cmd(mode: &str, input: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_speed-engine-child"));
    cmd.args([mode, input]);
    cmd
}

/// Instructions of the oracle child.
fn counted_oracle(subject: &str, shape: &str, input: &str) -> Option<u64> {
    instructions(oracle_cmd(subject, shape, input)?)
}

/// Instructions of the engine child.
fn counted_engine(mode: &str, input: &str) -> Option<u64> {
    instructions(engine_cmd(mode, input))
}

/// `RUNS` task-clock runs per side, alternating oracle and engine so slow drift in machine load hits both.
fn interleaved(shape: &str, input: &str) -> Option<(Vec<u64>, Vec<u64>)> {
    let (mut o, mut e) = (Vec::new(), Vec::new());
    for _ in 0..RUNS {
        o.push(task_clock(oracle_cmd("oracle", shape, input)?)?);
        e.push(task_clock(engine_cmd("facade", input))?);
    }
    Some((o, e))
}

/// The timed rows' shared figures: each side's idle (minimum of empty-input runs), taken once.
fn idle_floor(dir: &std::path::Path) -> Option<(u64, u64)> {
    let empty = dir.join("empty.bin");
    std::fs::write(&empty, b"").ok()?;
    let (o, e) = interleaved("idle", empty.to_str()?)?;
    Some((*o.iter().min()?, *e.iter().min()?))
}

/// Prints the gated verdict line and its ungated spread line for one row; returns the verdict line.
fn print_timed(
    name: &str,
    len: usize,
    idle: (u64, u64),
    mut o: Vec<u64>,
    mut e: Vec<u64>,
) -> String {
    for t in &mut o {
        *t = t.saturating_sub(idle.0);
    }
    for t in &mut e {
        *t = t.saturating_sub(idle.1);
    }
    let (so, se) = (spread(&mut o), spread(&mut e));
    let verdict = match judge(name, so.0 as f64, se.0 as f64) {
        SpeedResult::Pass { .. } => "PASS",
        SpeedResult::Fail { .. } => "FAIL",
        _ => "not evaluated",
    };
    let line = verdict_line(name, so.0 as f64, se.0 as f64, len, verdict);
    println!("{line}");
    println!("{}", spread_line(name, so, se));
    line
}

/// Records `shape` of `len` bytes into a file under the temp directory, once, for every child to read back.
fn record(shape: &str, len: usize, dir: &std::path::Path) -> Option<String> {
    let path = dir.join(format!("{shape}-{len}.bin")).to_str()?.to_owned();
    let status = Command::new(std::env::current_exe().ok()?)
        .args([
            "--ignored",
            "--exact",
            "speed_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("SPEED_SUBJECT", "dump")
        .env("SPEED_SHAPE", shape)
        .env("SPEED_INPUT", &path)
        .env("SPEED_LEN", len.to_string())
        .output()
        .ok()?
        .status;
    status.success().then_some(path)
}

#[test]
#[ignore = "local speed comparison: needs perf and perf_event_paranoid <= 1"]
fn engine_against_libghostty_per_shape() {
    if counted_oracle("generate", "idle", "/dev/null").is_none() {
        println!("not run here: no hardware counters (needs perf and `sudo sysctl kernel.perf_event_paranoid=1`)");
        return;
    }
    // Counters work from here on: any later failure is a broken row, never a quiet pass.
    let only = std::env::var("SPEED_ONLY").unwrap_or_default();
    let long = std::env::var("SPEED_LONG").is_ok_and(|v| v == "1") || only.is_empty();
    let scratch = ScratchDir::create_in(&std::env::temp_dir(), "speed-printer")
        .expect("a fresh private temp directory");
    let dir = scratch.0.clone();
    let idle = required("idle", "the task-clock idle measurement", idle_floor(&dir));
    println!("{HEADER}");
    let mut printed = Vec::new();
    let mut expected = Vec::new();
    for shape in SHAPES {
        if !selected(&only, shape) {
            continue;
        }
        expected.push(shape);
        let input = required(shape, "recording the input", record(shape, LEN, &dir));
        let (o_runs, e_runs) = required(shape, "the timed children", interleaved(shape, &input));
        printed.push(print_timed(shape, LEN, idle, o_runs, e_runs));
        // What each child spends starting up and reading the file, taken off its own count.
        let base_o = required(
            shape,
            "the oracle baseline child",
            counted_oracle("generate", shape, &input),
        );
        let base_e = required(
            shape,
            "the engine baseline child",
            counted_engine("none", &input),
        );
        let o = required(
            shape,
            "the oracle child",
            counted_oracle("oracle", shape, &input),
        );
        let rig = required(shape, "the rig child", counted_engine("feed", &input));
        let facade = required(shape, "the facade child", counted_engine("facade", &input));
        let o1000 = required(
            shape,
            "the oracle-1000 child",
            counted_oracle("oracle-1000", shape, &input),
        );
        let (o, rig, facade, o1000) = (
            o.saturating_sub(base_o) as f64,
            rig.saturating_sub(base_e) as f64,
            facade.saturating_sub(base_e) as f64,
            o1000.saturating_sub(base_o) as f64,
        );
        println!("{}", instructions_line(shape, o, facade));
        // The Rig is the printer row: what the apply loop and the once-per-feed maintenance cost is the difference.
        println!("{}", rig_line(shape, facade, rig));
        println!("{}", oracle_1000_line(shape, o1000));
        // Printed only: the degrade path and the idle compression drain are not gated.
        if shape == "sgr-heavy" {
            let bare = required(
                shape,
                "the degrade-path child",
                counted_engine("no-maintenance", &input),
            );
            let bare = bare.saturating_sub(base_e) as f64;
            println!(
                "sgr-heavy-no-maintenance (not gated): oracle {o:.0}, engine {bare:.0}, ratio {:.2}, engine {:.1}/B",
                bare / o.max(1.0),
                bare / LEN as f64
            );
        }
        let od = required(
            shape,
            "the oracle drain child",
            counted_oracle("oracle-drain", shape, &input),
        );
        let ed = required(
            shape,
            "the engine drain child",
            counted_engine("drain", &input),
        );
        // The drain is what a drained child costs over the busy one: the feed is identical.
        let (od, ed) = (
            od.saturating_sub(base_o) as f64 - o,
            ed.saturating_sub(base_e) as f64 - rig,
        );
        println!(
            "{shape}-idle-compression (not gated): oracle {od:.0} ({:.1}/B), engine {ed:.0} ({:.1}/B)",
            od / LEN as f64,
            ed / LEN as f64
        );
    }
    if long {
        for (name, shape, len) in LONG {
            if !selected(&only, name) {
                continue;
            }
            expected.push(name);
            let input = required(name, "recording the input", record(shape, len, &dir));
            let (o_runs, e_runs) = required(name, "the timed children", interleaved(shape, &input));
            printed.push(print_timed(name, len, idle, o_runs, e_runs));
            let base_o = required(
                name,
                "the oracle baseline child",
                counted_oracle("generate", shape, &input),
            );
            let base_e = required(
                name,
                "the engine baseline child",
                counted_engine("none", &input),
            );
            let o = required(
                name,
                "the oracle child",
                counted_oracle("oracle", shape, &input),
            );
            let e = required(name, "the facade child", counted_engine("facade", &input));
            println!(
                "{}",
                instructions_line(
                    name,
                    o.saturating_sub(base_o) as f64,
                    e.saturating_sub(base_e) as f64
                )
            );
        }
    }
    drop(scratch);
    // Only a missing row is an error: a FAIL verdict is a result the switch gate reads from the lines.
    let missing = missing_gated(&printed, &expected);
    assert!(
        missing.is_empty(),
        "gated rows without a verdict: {missing:?}"
    );
    println!("skipped (OSC or alternate screen, not run by the test dispatcher): alt-screen-app, prompt-redraw, status-line");
}
