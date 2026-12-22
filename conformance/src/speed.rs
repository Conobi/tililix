//! The speed gate: the pinned recordings it is judged on, and the counters of each subject in separate processes.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

use crate::fetch::sha256_of;
use crate::oracle::OracleSubject;
use crate::shapes::{generate, SHAPES};
use crate::subject::{Subject, SubjectNew};
use crate::types::{Size, SubjectConfig};

/// One recording of real terminal output, pinned by its sum.
#[derive(Clone, Debug, Deserialize)]
pub struct Capture {
    pub name: String,
    pub sha256: String,
}

/// `speed-captures/captures.toml`: the recordings the speed gate is judged on.
#[derive(Clone, Debug, Deserialize)]
pub struct Captures {
    /// The size of every recording.
    pub bytes: u64,
    pub capture: Vec<Capture>,
}

/// The committed list, built in so that no run can be pointed at another one.
#[must_use]
pub fn captures() -> Captures {
    toml::from_str(include_str!("../speed-captures/captures.toml"))
        .expect("the committed captures.toml parses")
}

/// The path of `capture` in `dir`, once its size and sum are the pinned ones.
///
/// # Errors
///
/// What is wrong with the file, naming it but not the directory.
pub fn verified_capture(dir: &Path, capture: &Capture, bytes: u64) -> Result<PathBuf, String> {
    let file = format!("{}.4m", capture.name);
    let path = dir.join(&file);
    let size = std::fs::metadata(&path)
        .map_err(|e| format!("{file}: {e}"))?
        .len();
    if size != bytes {
        return Err(format!("{file}: size {size}, pinned {bytes}"));
    }
    let sum = sha256_of(&path).map_err(|e| format!("{file}: {e}"))?;
    if sum != capture.sha256 {
        return Err(format!("{file}: sha256 {sum}, pinned {}", capture.sha256));
    }
    Ok(path)
}

/// The result of one shape.
#[derive(Clone, Debug, PartialEq)]
pub enum SpeedResult {
    /// The engine/oracle ratio is within its limit.
    Pass {
        ratio: f64,
    },
    Fail {
        ratio: f64,
        limit: f64,
    },
    /// Could not be measured; the text says why.
    NotEvaluated(String),
}

/// The overall answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateVerdict {
    Pass,
    Fail(Vec<String>),
    /// Nothing failed, but not everything was measured.
    NotRun(Vec<String>),
}

/// One result per shape.
#[derive(Clone, Debug)]
pub struct GateReport {
    pub checks: Vec<(String, SpeedResult)>,
}

/// The instruction count of the first `instructions` line of `perf stat -x,` output.
///
/// # Errors
///
/// The reason when the counter is unsupported, not counted or absent.
pub fn parse_perf_csv(text: &str) -> Result<u64, String> {
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
    {
        let fields: Vec<&str> = line.split(',').collect();
        if fields.get(2).is_some_and(|e| e.starts_with("instructions")) {
            return fields[0]
                .trim()
                .parse()
                .map_err(|_| format!("instructions counter {}", fields[0]));
        }
    }
    Err("no instructions line in the perf output".to_owned())
}

/// The task-clock of the first `task-clock` line of `perf stat -x,` output, in nanoseconds.
///
/// Read from the run-time field (whole nanoseconds), not the leading value, which `perf` prints in
/// milliseconds with a locale-dependent decimal mark and two decimals.
///
/// # Errors
///
/// The reason when the counter is unsupported, not counted or absent.
pub fn parse_task_clock_csv(text: &str) -> Result<u64, String> {
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
    {
        let fields: Vec<&str> = line.split(',').collect();
        if fields.get(2).is_some_and(|e| e.starts_with("task-clock")) {
            return match (fields[0].trim().parse::<f64>(), fields.get(3)) {
                (Ok(_), Some(ns)) => ns
                    .trim()
                    .parse()
                    .map_err(|_| format!("task-clock run time {ns}")),
                _ => Err(format!("task-clock counter {}", fields[0])),
            };
        }
    }
    Err("no task-clock line in the perf output".to_owned())
}

/// The engine may cost this many times the oracle on every shape.
const LIMIT: f64 = 1.2;

/// Judges one shape from per-byte instruction counts: at most [`LIMIT`] times the oracle's.
pub fn judge(_shape: &str, oracle: f64, engine: f64) -> SpeedResult {
    if oracle <= 0.0 {
        return SpeedResult::NotEvaluated("the oracle count is zero".to_owned());
    }
    if engine <= 0.0 {
        return SpeedResult::NotEvaluated("the engine count is zero".to_owned());
    }
    let limit = LIMIT;
    let ratio = engine / oracle;
    if ratio <= limit + f64::EPSILON {
        SpeedResult::Pass { ratio }
    } else {
        SpeedResult::Fail { ratio, limit }
    }
}

impl GateReport {
    /// A report over `checks`, with every shape that is missing marked as not measured.
    pub fn new(mut checks: Vec<(String, SpeedResult)>) -> Self {
        for shape in SHAPES {
            if !checks.iter().any(|(n, _)| n == shape) {
                checks.push((
                    shape.to_owned(),
                    SpeedResult::NotEvaluated("not measured".to_owned()),
                ));
            }
        }
        Self { checks }
    }

    /// Every shape not evaluated because the machine has no usable counters.
    pub fn unavailable(reason: &str) -> Self {
        Self::new(
            SHAPES
                .iter()
                .map(|s| {
                    (
                        (*s).to_owned(),
                        SpeedResult::NotEvaluated(format!("no hardware counters: {reason}")),
                    )
                })
                .collect(),
        )
    }

    /// `switch_gate` makes "not evaluated" a failure (the run that decides the switch); otherwise it
    /// is only `NotRun`.
    pub fn verdict(&self, switch_gate: bool) -> GateVerdict {
        let fails: Vec<String> = self
            .checks
            .iter()
            .filter_map(|(n, r)| match r {
                SpeedResult::Fail { ratio, limit } => {
                    Some(format!("{n}: ratio {ratio:.3} above {limit}"))
                }
                _ => None,
            })
            .collect();
        let unmeasured: Vec<String> = self
            .checks
            .iter()
            .filter_map(|(n, r)| match r {
                SpeedResult::NotEvaluated(why) => Some(format!("{n}: {why}")),
                _ => None,
            })
            .collect();
        if !fails.is_empty() {
            return GateVerdict::Fail(fails);
        }
        match (unmeasured.is_empty(), switch_gate) {
            (true, _) => GateVerdict::Pass,
            (false, true) => GateVerdict::Fail(unmeasured),
            (false, false) => GateVerdict::NotRun(unmeasured),
        }
    }

    /// One line per shape.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for (name, r) in &self.checks {
            let line = match r {
                SpeedResult::Pass { ratio } => format!("PASS  {name}: ratio {ratio:.3}"),
                SpeedResult::Fail { ratio, limit } => {
                    format!("FAIL  {name}: ratio {ratio:.3}, limit {limit}")
                }
                SpeedResult::NotEvaluated(why) => format!("not run here  {name}: {why}"),
            };
            out.push_str(&line);
            out.push('\n');
        }
        out
    }
}

/// Instructions retired in user mode by `exe args...`, from `perf stat`.
///
/// # Errors
///
/// When `perf` is missing, refused, or reports no usable counter.
pub fn instructions(exe: &Path, args: &[&str], scratch: &Path) -> Result<u64, String> {
    instructions_via(Path::new("perf"), exe, args, scratch)
}

/// [`instructions`] through the `perf` executable at `perf`. A measured child that exits non-zero
/// fails the measurement even when perf wrote a count: a crashed child's count means nothing.
///
/// # Errors
///
/// As [`instructions`], plus the child's failure status.
pub fn instructions_via(
    perf: &Path,
    exe: &Path,
    args: &[&str],
    scratch: &Path,
) -> Result<u64, String> {
    let out = scratch.join("perf.csv");
    let status = Command::new(perf)
        .args(["stat", "-e", "instructions:u", "-x,", "-o"])
        .arg(&out)
        .arg("--")
        .arg(exe)
        .args(args)
        .stdout(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("perf: {e}"))?;
    let text = std::fs::read_to_string(&out).unwrap_or_default();
    if !status.success() {
        return Err(format!("the measured command failed under perf: {status}"));
    }
    parse_perf_csv(&text)
}

/// The oracle's per-byte instruction counts for every shape through `exe speed-child`, or the
/// reason counters are unusable. The engine side is not measurable yet, so every shape is
/// `NotEvaluated` with the oracle's figure in the reason.
pub fn run_speed(exe: &Path, scratch: &Path, shape_len: usize) -> GateReport {
    let empty = scratch.join("empty.bin");
    if std::fs::write(&empty, b"").is_err() {
        return GateReport::unavailable("the scratch directory is not writable");
    }
    let base = match instructions(
        exe,
        &[
            "speed-child",
            "--subject",
            "oracle",
            "--input",
            &empty.to_string_lossy(),
        ],
        scratch,
    ) {
        Ok(n) => n,
        Err(e) => return GateReport::unavailable(&e),
    };
    let mut checks = Vec::new();
    for shape in SHAPES {
        let bytes = generate(shape, 0x5eed, shape_len).expect("a listed shape generates");
        let path = scratch.join(format!("{shape}.bin"));
        if std::fs::write(&path, &bytes).is_err() {
            return GateReport::unavailable("the scratch directory is not writable");
        }
        let result = match instructions(
            exe,
            &[
                "speed-child",
                "--subject",
                "oracle",
                "--input",
                &path.to_string_lossy(),
            ],
            scratch,
        ) {
            Ok(n) => {
                let per_byte = n.saturating_sub(base) as f64 / bytes.len() as f64;
                SpeedResult::NotEvaluated(format!(
                    "no engine subject yet; the oracle costs {per_byte:.1} instructions per byte"
                ))
            }
            Err(e) => SpeedResult::NotEvaluated(format!("no hardware counters: {e}")),
        };
        checks.push((shape.to_owned(), result));
    }
    GateReport::new(checks)
}

/// libghostty as the app runs it: unlimited lines, so nothing is pruned or compressed in a 4 MiB feed.
#[must_use]
pub fn app_oracle_config() -> SubjectConfig {
    SubjectConfig {
        scrollback: None,
        ..SubjectConfig::default()
    }
}

/// The body of `speed-child`: feeds the file to one subject in 64 KiB chunks, draining replies.
///
/// # Errors
///
/// An unknown subject or an unreadable file.
pub fn speed_child(subject: &str, input: &Path, rows: u16, cols: u16) -> Result<(), String> {
    let bytes = std::fs::read(input).map_err(|e| format!("{}: {e}", input.display()))?;
    match subject {
        "oracle" => {
            let mut s = OracleSubject::new(Size::new(rows, cols), &app_oracle_config());
            for chunk in bytes.chunks(64 * 1024) {
                s.feed(chunk);
                let _ = s.replies();
                let _ = s.events();
            }
            Ok(())
        }
        other => Err(format!(
            "unknown subject {other}: only `oracle` exists until the engine subject lands"
        )),
    }
}
