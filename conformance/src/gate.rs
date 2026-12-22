//! The switch gate: five checks, one report. `Pass` needs all five evaluated and passing.
//!
//! A check that could not run is `NotRun`, which counts as a failure of the gate: an unevaluated
//! check never reads as green. Thresholds live where they are measured; this module only reads.

use std::fmt::Write as _;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::scratch::Scratch;
use crate::speed::captures;

/// The five checks, in report order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// esctest2 on the engine against the oracle's baseline.
    A,
    /// The full differential: zero unexplained, zero `todo`, zero stale.
    B,
    /// The committed cases, property suites and exhaustive suites.
    C,
    /// Every supported sequence has a case and a grammar workout.
    D,
    /// The speed measurement.
    E,
}

impl Check {
    /// All five, in order.
    pub const ALL: [Check; 5] = [Check::A, Check::B, Check::C, Check::D, Check::E];

    /// The letter used on the command line.
    pub fn letter(self) -> char {
        match self {
            Check::A => 'a',
            Check::B => 'b',
            Check::C => 'c',
            Check::D => 'd',
            Check::E => 'e',
        }
    }

    /// What the check measures, for the report line.
    pub fn title(self) -> &'static str {
        match self {
            Check::A => "esctest2",
            Check::B => "differential",
            Check::C => "suites",
            Check::D => "coverage",
            Check::E => "speed",
        }
    }

    /// The check named by `letter` (either case).
    pub fn from_letter(letter: char) -> Option<Check> {
        Check::ALL
            .into_iter()
            .find(|c| c.letter() == letter.to_ascii_lowercase())
    }

    fn index(self) -> usize {
        Check::ALL.iter().position(|c| *c == self).unwrap_or(0)
    }
}

/// What one check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Evaluated and holding; the text is the evidence.
    Pass(String),
    /// Evaluated and not holding.
    Fail(String),
    /// Could not be evaluated; counts as a failure of the gate.
    NotRun(String),
}

impl Verdict {
    fn word(&self) -> &'static str {
        match self {
            Verdict::Pass(_) => "PASS",
            Verdict::Fail(_) => "FAIL",
            Verdict::NotRun(_) => "NOT RUN",
        }
    }

    fn text(&self) -> &str {
        match self {
            Verdict::Pass(t) | Verdict::Fail(t) | Verdict::NotRun(t) => t,
        }
    }
}

/// The five verdicts, and whether every check was asked for.
#[derive(Clone, Debug)]
pub struct GateReport {
    verdicts: [Verdict; 5],
    partial: bool,
}

impl GateReport {
    /// True only when all five checks were evaluated and passed.
    pub fn pass(&self) -> bool {
        !self.partial && self.verdicts.iter().all(|v| matches!(v, Verdict::Pass(_)))
    }

    /// The verdict of `check`.
    pub fn verdict(&self, check: Check) -> &Verdict {
        &self.verdicts[check.index()]
    }

    /// One line per check, then one summary line starting `gate: `.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for c in Check::ALL {
            let v = self.verdict(c);
            let _ = writeln!(
                out,
                "{} {}: {} ({})",
                c.letter(),
                c.title(),
                v.word(),
                v.text()
            );
        }
        let failed: Vec<char> = Check::ALL
            .iter()
            .filter(|c| matches!(self.verdict(**c), Verdict::Fail(_)))
            .map(|c| c.letter())
            .collect();
        let unevaluated: Vec<char> = Check::ALL
            .iter()
            .filter(|c| matches!(self.verdict(**c), Verdict::NotRun(_)))
            .map(|c| c.letter())
            .collect();
        if self.pass() {
            out.push_str("gate: PASS\n");
        } else if self.partial {
            let _ = writeln!(
                out,
                "gate: PARTIAL (a subset ran; failed {failed:?}, not evaluated {unevaluated:?})"
            );
        } else {
            let _ = writeln!(
                out,
                "gate: FAIL ({} failed, {} not evaluated: {})",
                failed.len(),
                unevaluated.len(),
                failed
                    .iter()
                    .chain(unevaluated.iter())
                    .map(char::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        out
    }
}

/// Evaluates the checks in `only` (all when `None`) with `eval`, in order. A check left out is
/// `NotRun`, and the report is partial: a subset can never print PASS.
pub fn run_gate(eval: &mut dyn FnMut(Check) -> Verdict, only: Option<&[Check]>) -> GateReport {
    let verdicts = Check::ALL.map(|c| match only {
        Some(list) if !list.contains(&c) => Verdict::NotRun("not selected".to_owned()),
        _ => eval(c),
    });
    GateReport {
        verdicts,
        partial: only.is_some_and(|l| l.len() < Check::ALL.len()),
    }
}

// ----- check (e): the speed measurement -------------------------------------------------------

/// The most output of the speed run that is read.
pub const SPEED_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
/// The most lines of the speed run that are read.
pub const SPEED_OUTPUT_LINES: usize = 2_000;
/// The ratio every recording must stay at or under.
pub const SPEED_LIMIT: f64 = 1.2;

/// One recording's row: `{name}: oracle {o}, engine {e}, ratio {r}, engine {x}/B -> PASS|FAIL`, or
/// `{name}: not evaluated: {why}`.
enum SpeedRow {
    Measured { ratio: f64, said_pass: bool },
    NotEvaluated,
}

/// The row of `line` and the name it claims. Ungated rows carry `(not gated)` before their colon, so no
/// name with a space is a row.
fn parse_speed_row(line: &str) -> Option<(&str, SpeedRow)> {
    // `--nocapture` makes libtest print `test <name> ... ` in front of the first line a test prints.
    let line = match line
        .strip_prefix("test ")
        .and_then(|l| l.split_once(" ... "))
    {
        Some((_, rest)) => rest,
        None => line,
    };
    let (name, rest) = line.split_once(": ")?;
    if name.is_empty() || name.contains(' ') {
        return None;
    }
    if rest.starts_with("not evaluated: ") {
        return Some((name, SpeedRow::NotEvaluated));
    }
    let (head, verdict) = rest.strip_prefix("oracle ")?.split_once(" -> ")?;
    let ratio = head
        .split(", ")
        .find_map(|p| p.strip_prefix("ratio "))?
        .parse::<f64>()
        .ok()?;
    let said_pass = match verdict {
        "PASS" => true,
        "FAIL" => false,
        _ => return None,
    };
    Some((name, SpeedRow::Measured { ratio, said_pass }))
}

/// Reads the printed `speed_printer` report. `exit_ok` is the run's exit status.
///
/// Every recording of [`captures`] needs exactly one row and no other name may have one. Each ratio is
/// re-checked here against [`SPEED_LIMIT`]; a verdict that disagrees with its ratio fails the check.
/// A recording that was not evaluated makes the check `NotRun`, unless something else already fails it.
/// Synthetic shapes are printed `(not gated)` and ignored.
pub fn read_speed(out: &str, exit_ok: bool) -> Verdict {
    if out.len() > SPEED_OUTPUT_BYTES || out.lines().count() > SPEED_OUTPUT_LINES {
        return Verdict::NotRun("the speed output is over its read cap".to_owned());
    }
    if let Some(l) = out.lines().find(|l| l.starts_with("not run here")) {
        return Verdict::NotRun(l.to_owned());
    }
    let mut failures: Vec<String> = out
        .lines()
        .filter(|l| l.starts_with("speed: no profile"))
        .map(str::to_owned)
        .collect();
    let rows: Vec<(&str, SpeedRow, &str)> = out
        .lines()
        .filter_map(|l| parse_speed_row(l).map(|(name, row)| (name, row, l)))
        .collect();
    let names: Vec<String> = captures().capture.into_iter().map(|c| c.name).collect();
    let mut missing = Vec::new();
    let mut unevaluated = Vec::new();
    for name in &names {
        let mut found = rows.iter().filter(|(n, ..)| n == name);
        let Some((_, row, line)) = found.next() else {
            missing.push(name.as_str());
            continue;
        };
        if found.next().is_some() {
            failures.push(format!("more than one row for: {name}"));
        }
        match *row {
            SpeedRow::NotEvaluated => unevaluated.push((*line).to_owned()),
            SpeedRow::Measured { ratio, said_pass } => {
                let within = ratio <= SPEED_LIMIT + f64::EPSILON;
                if within != said_pass {
                    failures.push(format!("{line} (verdict disagrees with its ratio)"));
                } else if !within {
                    failures.push((*line).to_owned());
                }
            }
        }
    }
    for (name, ..) in &rows {
        if !names.iter().any(|n| n == name) {
            failures.push(format!("row with an unknown name: {name}"));
        }
    }
    if !missing.is_empty() {
        failures.push(format!("no row for: {}", missing.join(", ")));
    }
    if !failures.is_empty() {
        failures.extend(unevaluated);
        return Verdict::Fail(failures.join("; "));
    }
    if !exit_ok {
        return Verdict::Fail("every ratio holds but the speed run exited non-zero".to_owned());
    }
    if !unevaluated.is_empty() {
        return Verdict::NotRun(unevaluated.join("; "));
    }
    Verdict::Pass(format!(
        "{} recordings at most {SPEED_LIMIT}x the oracle",
        names.len()
    ))
}

// ----- check (c): the suites ----------------------------------------------------------------------

/// Where a named test lives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The engine's library tests.
    Lib,
    /// One engine integration test file.
    Test(&'static str),
}

/// One cargo invocation of check (c).
#[derive(Clone, Debug)]
pub struct Suite {
    /// Names the suite in a failure.
    pub label: String,
    /// Arguments after `cargo`.
    pub args: Vec<String>,
    /// Extra environment.
    pub env: Vec<(String, String)>,
    /// Tests this suite runs by name: each must exist, or the suite is silently empty.
    pub named: Vec<(Target, &'static str)>,
    /// External tools it needs on `PATH`.
    pub needs: Vec<&'static str>,
}

/// The property-test case count of the nightly run.
pub const NIGHTLY_CASES: u32 = 10_000;

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

fn one_ignored(test: &'static str, name: &'static str) -> Suite {
    Suite {
        label: format!("{test}::{name}"),
        args: strings(&[
            "test",
            "--release",
            "-p",
            "tililix-engine",
            "--locked",
            "--test",
            test,
            "--",
            "--ignored",
            name,
        ]),
        env: Vec::new(),
        named: vec![(Target::Test(test), name)],
        needs: Vec::new(),
    }
}

/// Every suite check (c) runs, by cargo invocation.
pub fn suites(shuttle_target: &Path) -> Vec<Suite> {
    let mut v = vec![
        Suite {
            label: "conformance: committed cases, self-tests, grammar".to_owned(),
            args: strings(&[
                "test",
                "--release",
                "--manifest-path",
                "conformance/Cargo.toml",
                "--locked",
                "--no-fail-fast",
            ]),
            env: Vec::new(),
            named: Vec::new(),
            needs: Vec::new(),
        },
        Suite {
            label: "engine: every test at the nightly property count".to_owned(),
            args: strings(&[
                "test",
                "--release",
                "-p",
                "tililix-engine",
                "--locked",
                "--no-fail-fast",
            ]),
            env: vec![("PROPTEST_CASES".to_owned(), NIGHTLY_CASES.to_string())],
            named: Vec::new(),
            needs: Vec::new(),
        },
        Suite {
            label: "engine: exhaustive parser chunking and Kitty key stack".to_owned(),
            args: strings(&[
                "test",
                "--release",
                "-p",
                "tililix-engine",
                "--lib",
                "--locked",
                "--",
                "--ignored",
                "chunk_independence_params_exhaustive",
                "chunk_independence_strings_exhaustive",
                "kitty_stack_matches_the_model_to_depth_6",
            ]),
            env: Vec::new(),
            named: vec![
                (Target::Lib, "chunk_independence_params_exhaustive"),
                (Target::Lib, "chunk_independence_strings_exhaustive"),
                (Target::Lib, "kitty_stack_matches_the_model_to_depth_6"),
            ],
            needs: Vec::new(),
        },
    ];
    for (test, name) in [
        (
            "input_kitty_adversarial",
            "kitty_grid_every_output_is_one_known_unit_and_bounded",
        ),
        (
            "input_legacy_adversarial",
            "legacy_grid_every_output_is_one_complete_unit_and_bounded",
        ),
        ("input_mouse_axis", "mouse_axis_conversion_exhaustive"),
        (
            "unicode_break",
            "break_agrees_with_the_sequence_reference_long",
        ),
        (
            "input_paste_adversarial",
            "sixty_four_mib_of_escape_is_sixty_four_mib_of_spaces",
        ),
        ("engine_adversarial", "feed_any_length_correct_64_mib"),
    ] {
        v.push(one_ignored(test, name));
    }
    let mut tcap = one_ignored("engine_terminfo", "the_expander_agrees_with_tput");
    tcap.needs = vec!["tic", "tput"];
    v.push(tcap);
    v.push(Suite {
        label: "engine: Kitty animation properties at 30000 cases".to_owned(),
        args: strings(&[
            "test",
            "--release",
            "-p",
            "tililix-engine",
            "--locked",
            "--test",
            "kitty_anim_prop",
        ]),
        env: vec![("PROPTEST_CASES".to_owned(), "30000".to_owned())],
        named: Vec::new(),
        needs: Vec::new(),
    });
    v.push(Suite {
        label: "engine: shuttle schedules (history, sync, Kitty pool)".to_owned(),
        args: strings(&[
            "test",
            "-p",
            "tililix-engine",
            "--locked",
            "--test",
            "storage_history_shuttle",
            "--test",
            "sync_shuttle",
            "--test",
            "kitty_pool_shuttle",
        ]),
        env: vec![
            ("RUSTFLAGS".to_owned(), "--cfg shuttle".to_owned()),
            (
                "CARGO_TARGET_DIR".to_owned(),
                shuttle_target.display().to_string(),
            ),
        ],
        named: Vec::new(),
        needs: Vec::new(),
    });
    v
}

/// What one invocation did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuiteRun {
    /// The process exited 0.
    pub ok: bool,
    /// Tests that passed, summed over every `test result:` line.
    pub passed: u32,
    /// Why it could not run, if it did not.
    pub skipped: Option<String>,
}

/// The tests that passed in `out`: the sum of every `N passed` of a `test result: ok.` line.
pub fn passed_count(out: &str) -> u32 {
    out.lines()
        .filter_map(|l| l.strip_prefix("test result: ok. "))
        .filter_map(|l| l.split_once(" passed")?.0.trim().parse::<u32>().ok())
        .sum()
}

/// Judges every invocation: each must exit 0 and run at least one test, and there must be one.
pub fn judge_suites(runs: &[(String, SuiteRun)]) -> Verdict {
    if runs.is_empty() {
        return Verdict::Fail("no suite was run".to_owned());
    }
    let mut failed = Vec::new();
    let mut not_run = Vec::new();
    let mut tests = 0u32;
    for (label, r) in runs {
        if let Some(why) = &r.skipped {
            not_run.push(format!("{label}: {why}"));
        } else if !r.ok {
            failed.push(format!("{label}: failed"));
        } else if r.passed == 0 {
            failed.push(format!("{label}: ran 0 tests"));
        } else {
            tests += r.passed;
        }
    }
    if !failed.is_empty() {
        Verdict::Fail(failed.join("; "))
    } else if !not_run.is_empty() {
        Verdict::NotRun(not_run.join("; "))
    } else {
        Verdict::Pass(format!("{} invocations, {tests} tests", runs.len()))
    }
}

/// The last `max` bytes of the file, as text.
fn tail(path: &Path, max: u64) -> String {
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map_or(0, |m| m.len());
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(max)));
    let mut buf = Vec::new();
    let _ = f.take(max).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

/// Runs `cargo args...` in `root` with the output sent to files, and returns the exit status and the
/// last [`SPEED_OUTPUT_BYTES`] of stdout. No shell is involved.
///
/// # Errors
///
/// When the scratch files or the process cannot be created.
pub fn run_cargo(
    root: &Path,
    args: &[String],
    env: &[(String, String)],
) -> Result<(bool, String), String> {
    let scratch = Scratch::create(&std::env::temp_dir(), "gate")?;
    let (so, se) = (scratch.path().join("out"), scratch.path().join("err"));
    let open = |p: &PathBuf| std::fs::File::create(p).map_err(|e| format!("{}: {e}", p.display()));
    let status = Command::new("cargo")
        .args(args)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::from(open(&so)?))
        .stderr(Stdio::from(open(&se)?))
        .status()
        .map_err(|e| format!("cargo: {e}"))?;
    let out = tail(&so, SPEED_OUTPUT_BYTES as u64);
    Ok((status.success(), out))
}

/// Whether `tool` is on `PATH`.
pub fn have_tool(tool: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(tool).is_file()))
}

/// The target directory of the shuttle build: `gate-shuttle` inside the workspace's own target
/// directory (`CARGO_TARGET_DIR`, else `<repo>/target`), never a fixed name in the shared temp dir.
pub fn shuttle_target(repo: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| repo.join("target"), PathBuf::from)
        .join("gate-shuttle")
}

/// Runs every suite in `root` and judges them.
pub fn run_suites(root: &Path, shuttle_target: &Path) -> Verdict {
    let mut runs = Vec::new();
    for s in suites(shuttle_target) {
        println!("gate c: {}", s.label);
        if let Some(t) = s.needs.iter().find(|t| !have_tool(t)) {
            runs.push((
                s.label.clone(),
                SuiteRun {
                    ok: false,
                    passed: 0,
                    skipped: Some(format!("{t} is not installed")),
                },
            ));
            continue;
        }
        let run = match run_cargo(root, &s.args, &s.env) {
            Ok((ok, out)) => SuiteRun {
                ok,
                passed: passed_count(&out),
                skipped: None,
            },
            Err(e) => SuiteRun {
                ok: false,
                passed: 0,
                skipped: Some(e),
            },
        };
        runs.push((s.label.clone(), run));
    }
    judge_suites(&runs)
}

/// Runs the speed measurement and the two freeze gates, and reads them. The measurement needs
/// `TILILIX_SPEED_CAPTURES`, `perf` and what `scripts/pgo.sh trainer` needs; local machines only.
pub fn run_speed(root: &Path) -> Verdict {
    let measure = [
        "test",
        "--release",
        "--manifest-path",
        "conformance/Cargo.toml",
        "--locked",
        "--test",
        "speed_printer",
        "--",
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ];
    let printer = match run_cargo(root, &strings(&measure), &[]) {
        // The verdict names only what fails: the whole table is the report of the run.
        Ok((ok, out)) => {
            print!("{out}");
            read_speed(&out, ok)
        }
        Err(e) => return Verdict::NotRun(e),
    };
    let mut parts = vec![format!("recordings: {}", verdict_text(&printer))];
    let mut worst = printer;
    for (test, name) in [
        ("storage_freeze_gate", "freeze_instruction_budgets"),
        ("freeze_gate", "freeze_strategy_report"),
    ] {
        let args = strings(&[
            "test",
            "--release",
            "-p",
            "tililix-engine",
            "--locked",
            "--test",
            test,
            "--",
            "--ignored",
            "--nocapture",
            name,
        ]);
        let v = match run_cargo(root, &args, &[]) {
            Ok((true, out)) if passed_count(&out) >= 1 => Verdict::Pass(format!("{name} holds")),
            Ok((true, out)) if out.contains("not run here") => {
                Verdict::NotRun(format!("{name}: not run here"))
            }
            Ok((true, _)) => Verdict::NotRun(format!("{name}: ran no test")),
            Ok((false, _)) => Verdict::Fail(format!("{name} failed")),
            Err(e) => Verdict::NotRun(e),
        };
        parts.push(verdict_text(&v));
        worst = worse(worst, v);
    }
    parts.push(load_note(one_minute_load(), cpu_count()));
    match worst {
        Verdict::Pass(_) => Verdict::Pass(parts.join("; ")),
        Verdict::Fail(_) => Verdict::Fail(parts.join("; ")),
        Verdict::NotRun(_) => Verdict::NotRun(parts.join("; ")),
    }
}

/// The one-minute load average, when the platform reports it.
fn one_minute_load() -> Option<f64> {
    std::fs::read_to_string("/proc/loadavg")
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn cpu_count() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

/// The load line printed next to check (e)'s result. CPU time is noisy under load, so a load above
/// half the CPUs adds a warning; the verdict itself is never changed.
pub fn load_note(load: Option<f64>, cpus: usize) -> String {
    match load {
        None => "load unknown".to_owned(),
        Some(l) if l > cpus as f64 / 2.0 => {
            format!("speed: machine busy (load {l} on {cpus} CPUs), result not reliable")
        }
        Some(l) => format!("load {l} on {cpus} CPUs"),
    }
}

fn verdict_text(v: &Verdict) -> String {
    format!("{} {}", v.word(), v.text())
}

/// The more severe of two verdicts: Fail over NotRun over Pass.
pub fn worse(a: Verdict, b: Verdict) -> Verdict {
    let rank = |v: &Verdict| match v {
        Verdict::Pass(_) => 0,
        Verdict::NotRun(_) => 1,
        Verdict::Fail(_) => 2,
    };
    if rank(&b) > rank(&a) {
        b
    } else {
        a
    }
}
