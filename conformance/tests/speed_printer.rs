//! Speed comparison of the engine against libghostty as the app runs it, with unlimited lines
//! (`speed::app_oracle_config`): task-clock time, minimum of interleaved runs per side with idle subtracted, 24x80.
//!
//! Run: TILILIX_SPEED_CAPTURES=<dir> cargo test --release --manifest-path conformance/Cargo.toml --test speed_printer \
//!      -- --ignored --nocapture --test-threads=1
//! Needs `perf` and `perf_event_paranoid <= 1`; without counters it prints "not run here" and passes.
//!
//! Judged, at 1.2 times the oracle (speed::judge): the recordings of `speed-captures/captures.toml`, read from
//! `TILILIX_SPEED_CAPTURES` after their size and sum are checked, one `{name}: ...` row each, 40 runs a side. The
//! engine side is `tililix-engine-train` built with a profile by `scripts/pgo.sh trainer` (`pgo.sh` says what that
//! needs); without a profile the run fails rather than time a plain build.
//!
//! Printed and never judged, on the eight synthetic shapes at 4 MiB and the four `{shape}-long` floods of 16 to
//! 36 MiB (`SPEED_LONG=1`, or no `SPEED_ONLY`), with the engine built without a profile: the product facade
//! (`Engine::feed`) on `{name} (not gated)`, 10 runs a side, the run spread on `{name}-spread`, the exact per-change
//! instruction counts on `{name}-instructions`, the Rig (parser, decoder and printer without the apply loop) on
//! `{shape}-rig`, the 1,000-line oracle on `{shape}-oracle-1000`, `sgr-heavy` without any maintenance (the path a
//! host that never gets a call degrades to) and the cost of draining the compression both subjects leave for idle
//! time. The Rig calls `maintain` after each 64 KiB chunk the way a host does during a flood: a busy call, so
//! deferred freeze work runs but no idle compression does, and libghostty compresses nothing either.

use std::fmt::Write as _;
use std::process::Command;
use tililix_conformance::gate::{read_speed, Verdict};
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::shapes::{generate, Rng};
use tililix_conformance::speed::{
    app_oracle_config, captures, judge, parse_perf_csv, parse_task_clock_csv, verified_capture,
    SpeedResult,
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
/// Interleaved runs per side of every synthetic row, and of its idle measurement.
const RUNS: usize = 10;
/// Interleaved runs per side of every recording, and of their idle measurement.
const CAPTURE_RUNS: usize = 40;

/// Floods timed on their own `{shape}-long` rows: at least twice the rows a 4 MiB feed keeps in the raw budget.
/// Each is `(row name, shape, bytes)`.
const LONG: [(&str, &str, usize); 4] = [
    ("ascii-flood-long", "ascii-flood", 16 << 20),
    ("sgr-heavy-long", "sgr-heavy", 36 << 20),
    ("wide-heavy-long", "wide-heavy", 16 << 20),
    ("short-runs-long", "short-runs", 16 << 20),
];

/// `oracle {o}, engine {e}, ratio {r}, engine {x}/B`, with `o` and `e` in task-clock nanoseconds and `x` the
/// engine's nanoseconds per input byte (`len`).
fn figures(o: f64, e: f64, len: usize) -> String {
    format!(
        "oracle {o:.0}, engine {e:.0}, ratio {:.3}, engine {:.1}/B",
        e / o.max(1.0),
        e / len as f64
    )
}

/// The judged row of a recording, as `gate::read_speed` reads it.
fn recording_line(name: &str, o: f64, e: f64, len: usize) -> String {
    match judge(name, o, e) {
        SpeedResult::Pass { .. } => format!("{name}: {} -> PASS", figures(o, e, len)),
        SpeedResult::Fail { .. } => format!("{name}: {} -> FAIL", figures(o, e, len)),
        SpeedResult::NotEvaluated(why) => not_evaluated_line(name, &why),
    }
}

fn not_evaluated_line(name: &str, why: &str) -> String {
    format!("{name}: not evaluated: {why}")
}

/// The row of a synthetic shape: the same figures, no verdict.
fn shape_line(name: &str, o: f64, e: f64, len: usize) -> String {
    format!("{name} (not gated): {}", figures(o, e, len))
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

#[test]
fn the_printed_rows_are_what_the_gate_reads() {
    let recordings = captures().capture;
    let report = |engine: f64| -> String {
        let mut out: Vec<String> = recordings
            .iter()
            .map(|c| recording_line(&c.name, 4.0e7, 4.0e7, LEN))
            .collect();
        out[0] = recording_line(&recordings[0].name, 4.0e7, engine, LEN);
        // Every ungated line, over the limit, built by the real formatters.
        out.extend([
            shape_line("sgr-heavy", 1.0, 9.0, LEN),
            shape_line("sgr-heavy-long", 1.0, 9.0, LEN),
            spread_line("tree", (1, 2, 3), (4, 5, 6)),
            instructions_line("tree", 1.0, 9.0),
            rig_line("tree", 1.0e8, 4.2e7),
            oracle_1000_line("tree", 5.0e7),
        ]);
        out.join("\n")
    };
    assert!(matches!(read_speed(&report(4.8e7), true), Verdict::Pass(_)));
    assert!(matches!(read_speed(&report(4.9e7), true), Verdict::Fail(_)));
    // A zero count is no measurement, and reads as such.
    assert!(matches!(read_speed(&report(0.0), true), Verdict::NotRun(_)));
}

#[test]
fn the_trainer_keeps_unlimited_history_like_the_app_mode_oracle() {
    use tililix_engine::storage::ScreenKey;
    const LINES: u64 = 200_000;
    let mut bytes = String::new();
    for i in 0..LINES {
        let _ = write!(bytes, "line {i}\r\n");
    }
    let mut oracle = OracleSubject::new(Size::new(24, 80), &app_oracle_config());
    bytes
        .as_bytes()
        .chunks(64 << 10)
        .for_each(|c| oracle.feed(c));
    let mut engine = tililix_engine_train::feed(bytes.as_bytes()).expect("the trainer's engine");
    engine.screens_mut().settle();
    let frozen = engine.screens().get(ScreenKey::Primary).frozen();
    let (mut id, end) = (frozen.first_line(), frozen.frozen_end());
    let oldest = frozen.line(id).and_then(Result::ok).map(|l| l.text);
    assert_eq!(
        oldest.as_deref().map(str::trim_end),
        Some("line 0"),
        "the oldest line is gone"
    );
    let mut kept = 0u64;
    while id < end {
        kept += 1;
        id = id.saturating_add(1);
    }
    // Settled, only the screen is left unfrozen.
    let live = u64::from(engine.size().rows);
    assert!(kept + live >= LINES, "the engine kept {kept} of {LINES}");
    assert!(
        oracle.retained_rows() >= LINES,
        "libghostty kept {} of {LINES}",
        oracle.retained_rows()
    );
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

/// `runs` task-clock runs per side, alternating oracle and engine so slow drift in machine load hits both.
fn interleaved(
    runs: usize,
    input: &str,
    engine: impl Fn(&str) -> Command,
) -> Option<(Vec<u64>, Vec<u64>)> {
    let (mut o, mut e) = (Vec::new(), Vec::new());
    for _ in 0..runs {
        o.push(task_clock(oracle_cmd("oracle", "idle", input)?)?);
        e.push(task_clock(engine(input))?);
    }
    Some((o, e))
}

/// The timed rows' shared figures: each side's idle (minimum of empty-input runs), taken once.
fn idle_floor(
    dir: &std::path::Path,
    runs: usize,
    engine: impl Fn(&str) -> Command,
) -> Option<(u64, u64)> {
    let empty = dir.join("empty.bin");
    std::fs::write(&empty, b"").ok()?;
    let (o, e) = interleaved(runs, empty.to_str()?, engine)?;
    Some((*o.iter().min()?, *e.iter().min()?))
}

/// Takes each side's idle off its runs and returns their spreads.
fn less_idle(
    idle: (u64, u64),
    mut o: Vec<u64>,
    mut e: Vec<u64>,
) -> ((u64, u64, u64), (u64, u64, u64)) {
    for t in &mut o {
        *t = t.saturating_sub(idle.0);
    }
    for t in &mut e {
        *t = t.saturating_sub(idle.1);
    }
    (spread(&mut o), spread(&mut e))
}

/// The non-profile engine facade, which the synthetic rows time.
fn facade(input: &str) -> Command {
    engine_cmd("facade", input)
}

/// Prints the row of one synthetic shape and its spread line.
fn print_shape(name: &str, len: usize, idle: (u64, u64), o: Vec<u64>, e: Vec<u64>) {
    let (so, se) = less_idle(idle, o, e);
    println!("{}", shape_line(name, so.0 as f64, se.0 as f64, len));
    println!("{}", spread_line(name, so, se));
}

/// The trainer built with a profile of this very tree, or why there is none.
fn profile_guided_trainer() -> Result<std::path::PathBuf, String> {
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/pgo.sh");
    let out = Command::new(script)
        .args(["trainer", "--locked"])
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| format!("pgo.sh: {e}"))?;
    if !out.status.success() {
        return Err(format!("pgo.sh trainer: {}", out.status));
    }
    let path = std::path::PathBuf::from(String::from_utf8_lossy(&out.stdout).trim_end());
    if path.is_file() {
        Ok(path)
    } else {
        Err("pgo.sh printed no trainer".to_owned())
    }
}

#[test]
#[ignore = "local speed comparison: needs the recordings, perf and perf_event_paranoid <= 1"]
fn engine_against_libghostty_per_recording() {
    if counted_oracle("generate", "idle", "/dev/null").is_none() {
        println!("not run here: no hardware counters (needs perf and `sudo sysctl kernel.perf_event_paranoid=1`)");
        return;
    }
    let dir = std::env::var_os("TILILIX_SPEED_CAPTURES").map(std::path::PathBuf::from);
    let pinned = captures();
    let mut usable = Vec::new();
    for capture in &pinned.capture {
        let checked = dir
            .as_deref()
            .ok_or_else(|| "TILILIX_SPEED_CAPTURES is not set".to_owned())
            .and_then(|d| verified_capture(d, capture, pinned.bytes));
        match checked {
            Ok(path) => usable.push((&capture.name, path)),
            Err(why) => println!("{}", not_evaluated_line(&capture.name, &why)),
        }
    }
    if usable.is_empty() {
        return;
    }
    let trainer = profile_guided_trainer().unwrap_or_else(|why| {
        println!("speed: no profile-guided trainer: {why}");
        panic!("{why}");
    });
    let trained = |input: &str| {
        let mut cmd = Command::new(&trainer);
        cmd.arg(input);
        cmd
    };
    let scratch = ScratchDir::create_in(&std::env::temp_dir(), "speed-captures")
        .expect("a fresh private temp directory");
    let idle = required(
        "idle",
        "the task-clock idle measurement",
        idle_floor(&scratch.0, CAPTURE_RUNS, trained),
    );
    println!("speed: recordings, profile-guided engine, task-clock, N={CAPTURE_RUNS} interleaved runs per side, minimum; idle = minimum of {CAPTURE_RUNS} empty-input runs per side, subtracted (oracle {} ns, engine {} ns)", idle.0, idle.1);
    for (name, path) in usable {
        let input = required(name, "a UTF-8 path", path.to_str());
        let (o, e) = required(
            name,
            "the timed children",
            interleaved(CAPTURE_RUNS, input, trained),
        );
        let (so, se) = less_idle(idle, o, e);
        println!(
            "{}",
            recording_line(name, so.0 as f64, se.0 as f64, pinned.bytes as usize)
        );
        println!("{}", spread_line(name, so, se));
    }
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
    let idle = required(
        "idle",
        "the task-clock idle measurement",
        idle_floor(&dir, RUNS, facade),
    );
    println!("speed: synthetic shapes (not gated), engine without a profile, task-clock, N={RUNS} interleaved runs per side, minimum, idle subtracted");
    for shape in SHAPES {
        if !selected(&only, shape) {
            continue;
        }
        let input = required(shape, "recording the input", record(shape, LEN, &dir));
        let (o_runs, e_runs) = required(
            shape,
            "the timed children",
            interleaved(RUNS, &input, facade),
        );
        print_shape(shape, LEN, idle, o_runs, e_runs);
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
            let input = required(name, "recording the input", record(shape, len, &dir));
            let (o_runs, e_runs) = required(
                name,
                "the timed children",
                interleaved(RUNS, &input, facade),
            );
            print_shape(name, len, idle, o_runs, e_runs);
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
    println!("skipped (OSC or alternate screen, not run by the test dispatcher): alt-screen-app, prompt-redraw, status-line");
}
