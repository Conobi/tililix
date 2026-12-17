//! First speed measurement: the engine's parse-and-print path against libghostty on the harness's own shapes.
//!
//! Run: cargo test --release --manifest-path conformance/Cargo.toml --test speed_printer -- --ignored --nocapture
//! Needs `perf` and `perf_event_paranoid <= 1`; without counters it prints "not run here" and passes. The numbers
//! are for the report; the limits are those of speed::judge: 1.0 times the oracle for `ascii-flood`, 1.2 times
//! for the other shapes, and `short-runs` against its own base. The Rig includes the parser and decoder, as the
//! oracle includes its stream parser. The engine subject calls `maintain` after each 64 KiB chunk the way a host
//! does during a flood: a busy call, so deferred freeze work runs but no idle compression does, and libghostty
//! compresses nothing either. Three rows are printed and never judged: `sgr-heavy` without any maintenance (the
//! path a host that never gets a call degrades to), and the cost of draining the compression both subjects
//! leave for idle time.

use std::fmt::Write as _;
use std::process::Command;
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::shapes::{generate, Rng};
use tililix_conformance::speed::{judge, parse_perf_csv, SpeedResult};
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
/// Engine instructions of the `short-runs` row at the commit that introduced it (the read baseline subtracted);
/// the row must never exceed it. Set from the first measurement.
const SHORT_RUNS_BASE: u64 = 1_217_536_442;
/// A `short-runs` figure below this share of the base (in percent) is a broken measurement, not a speed-up.
const SHORT_RUNS_FLOOR_PERCENT: u64 = 1;

/// The `short-runs` verdict: at or below the base passes, but a figure under the floor is refused.
fn short_runs_verdict(engine: u64) -> &'static str {
    if engine < SHORT_RUNS_BASE / 100 * SHORT_RUNS_FLOOR_PERCENT {
        "FAIL (below the floor: the measurement is broken)"
    } else if engine <= SHORT_RUNS_BASE {
        "PASS (at or below the base)"
    } else {
        "FAIL (above the base)"
    }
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
    let bytes = match shape.as_str() {
        // No shape (a bare `--ignored` run reaches this child without one) does nothing, as `idle` does.
        "" | "idle" => Vec::new(),
        _ if reads_input => Vec::new(),
        // One cell with a growing cluster (mode 2027 on), then a fresh cell every 200 scalars.
        "combining-flood" => flood("e", "\u{301}", 200, LEN),
        "zwj-flood" => flood("\u{1F468}", "\u{200D}\u{1F469}", 100, LEN),
        "short-runs" => short_runs(LEN),
        _ => generate(&shape, 1, LEN).expect("a known shape"),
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
        "oracle" | "oracle-drain" => {
            let mut o = OracleSubject::new(Size::new(24, 80), &SubjectConfig::default());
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
fn the_short_runs_verdict_refuses_a_figure_below_the_floor() {
    assert!(short_runs_verdict(SHORT_RUNS_BASE).starts_with("PASS"));
    assert!(short_runs_verdict(SHORT_RUNS_BASE / 2).starts_with("PASS"));
    assert!(short_runs_verdict(SHORT_RUNS_BASE + 1).starts_with("FAIL"));
    assert!(short_runs_verdict(0).starts_with("FAIL"));
    assert!(short_runs_verdict(SHORT_RUNS_BASE / 100 - 1).starts_with("FAIL"));
}

#[test]
fn a_failing_child_is_not_counted_by_perf() {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "exit 3"]);
    // Without counters here the result is None as well; with them the failed status must still give None.
    assert_eq!(instructions(cmd), None);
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

/// User instructions of `cmd` under `perf stat`, or `None` without counters or when the child fails.
fn instructions(cmd: Command) -> Option<u64> {
    let out = Command::new("perf")
        .args(["stat", "-x,", "-e", "instructions:u", "--"])
        .arg(cmd.get_program())
        .args(cmd.get_args())
        .envs(cmd.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))))
        .output()
        .ok()?;
    counted_if_succeeded(out.status.success(), &String::from_utf8_lossy(&out.stderr))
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

/// Instructions of the oracle's own test binary running `subject` over the recorded `input`.
fn counted_oracle(subject: &str, shape: &str, input: &str) -> Option<u64> {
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
    instructions(cmd)
}

/// Instructions of the engine child (no libghostty on its link line) in `mode` over the recorded `input`.
fn counted_engine(mode: &str, input: &str) -> Option<u64> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_speed-engine-child"));
    cmd.args([mode, input]);
    instructions(cmd)
}

/// Records `shape` into a file under the temp directory, once, for every child to read back.
fn record(shape: &str, dir: &std::path::Path) -> Option<String> {
    let path = dir.join(format!("{shape}.bin")).to_str()?.to_owned();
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
    let only = std::env::var("SPEED_ONLY").unwrap_or_default();
    let scratch = ScratchDir::create_in(&std::env::temp_dir(), "speed-printer")
        .expect("a fresh private temp directory");
    let dir = scratch.0.clone();
    for shape in SHAPES {
        if !selected(&only, shape) {
            continue;
        }
        let Some(input) = record(shape, &dir) else {
            println!("not run here: recording the {shape} input failed");
            return;
        };
        // What each child spends starting up and reading the file, taken off its own figure.
        let (Some(base_o), Some(base_e)) = (
            counted_oracle("generate", shape, &input),
            counted_engine("none", &input),
        ) else {
            println!("not run here: the {shape} baseline child failed");
            return;
        };
        let (Some(o), Some(e)) = (
            counted_oracle("oracle", shape, &input),
            counted_engine("feed", &input),
        ) else {
            println!("not run here: the {shape} child failed");
            return;
        };
        let (o, e) = (
            o.saturating_sub(base_o) as f64,
            e.saturating_sub(base_e) as f64,
        );
        let verdict = if shape == "short-runs" {
            short_runs_verdict(e as u64)
        } else {
            match judge(shape, o, e) {
                SpeedResult::Pass { .. } => "PASS",
                SpeedResult::Fail { .. } => "FAIL",
                _ => "not evaluated",
            }
        };
        println!(
            "{shape}: oracle {o:.0}, engine {e:.0}, ratio {:.2}, engine {:.1}/B -> {verdict}",
            e / o.max(1.0),
            e / LEN as f64
        );
        // The product facade over the same bytes: the printer row above plus what the apply loop and the
        // once-per-feed maintenance cost. Printed only; `maintain` runs inside `feed`, so its share is not separable.
        if let Some(f) = counted_engine("facade", &input) {
            let f = f.saturating_sub(base_e) as f64;
            println!(
                "{shape}-facade (not gated): engine {f:.0} ({:.1}/B), facade share {:.1} instructions per byte",
                f / LEN as f64,
                (f - e) / LEN as f64
            );
        }
        // Printed only: the degrade path and the idle compression drain are not gated.
        if shape == "sgr-heavy" {
            let Some(bare) = counted_engine("no-maintenance", &input) else {
                println!("not run here: the {shape} degrade-path child failed");
                return;
            };
            let bare = bare.saturating_sub(base_e) as f64;
            println!(
                "sgr-heavy-no-maintenance (not gated): oracle {o:.0}, engine {bare:.0}, ratio {:.2}, engine {:.1}/B",
                bare / o.max(1.0),
                bare / LEN as f64
            );
        }
        let (Some(od), Some(ed)) = (
            counted_oracle("oracle-drain", shape, &input),
            counted_engine("drain", &input),
        ) else {
            println!("not run here: the {shape} drain child failed");
            return;
        };
        // The drain is what a drained child costs over the busy one: the feed is identical.
        let (od, ed) = (
            od.saturating_sub(base_o) as f64 - o,
            ed.saturating_sub(base_e) as f64 - e,
        );
        println!(
            "{shape}-idle-compression (not gated): oracle {od:.0} ({:.1}/B), engine {ed:.0} ({:.1}/B)",
            od / LEN as f64,
            ed / LEN as f64
        );
    }
    drop(scratch);
    println!("skipped (OSC or alternate screen, not run by the test dispatcher): alt-screen-app, prompt-redraw, status-line");
}
