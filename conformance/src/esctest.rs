//! esctest2 results: log parsing and the baseline gate. The runner that produces a log is `runner`.

use std::collections::BTreeSet;

use serde::Deserialize;

/// The most log text one esctest2 run may produce.
pub const MAX_LOG_BYTES: usize = 8 * 1024 * 1024;
/// The most tests one esctest2 log may start.
pub const MAX_RESULT_LINES: usize = 20_000;

/// What one esctest2 run reported.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogResult {
    /// Tests that printed `Passed.`.
    pub passed: BTreeSet<String>,
    /// Tests that printed `*** TEST name FAILED:`.
    pub failed: BTreeSet<String>,
    /// Known bugs and skipped tests together, as esctest2's own summary counts them.
    pub other: usize,
}

fn number(token: &str) -> Option<usize> {
    token.split_whitespace().next()?.parse().ok()
}

/// Parses an esctest2 log.
///
/// # Errors
///
/// When the run did not finish (no summary line), a test ran twice, or the summary counts
/// disagree with the per-test lines.
pub fn parse_log(text: &str) -> Result<LogResult, String> {
    if text.len() > MAX_LOG_BYTES {
        return Err(format!(
            "the log is {} bytes, over the {MAX_LOG_BYTES}-byte cap",
            text.len()
        ));
    }
    if text.lines().filter(|l| l.starts_with("Run test: ")).count() > MAX_RESULT_LINES {
        return Err(format!("the log starts more than {MAX_RESULT_LINES} tests"));
    }
    let mut r = LogResult::default();
    let (mut seen, mut current) = (BTreeSet::new(), None::<String>);
    let mut summary = None;
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("Run test: ") {
            if !seen.insert(name.to_owned()) {
                return Err(format!("test {name} ran twice"));
            }
            current = Some(name.to_owned());
        } else if line == "Passed." {
            if let Some(n) = &current {
                r.passed.insert(n.clone());
            }
        } else if line.starts_with("Fails as expected") || line.starts_with("Skipped because") {
            r.other += 1;
        } else if let Some(rest) = line.strip_prefix("*** TEST ") {
            if let Some(name) = rest.strip_suffix(" FAILED:") {
                r.failed.insert(name.to_owned());
            }
        } else if let Some(inner) = line
            .strip_prefix("*** ")
            .and_then(|l| l.strip_suffix(" ***"))
        {
            let parts: Vec<&str> = inner.split(", ").collect();
            if let [p, k, f] = parts[..] {
                summary = Some((number(p), number(k), number(f)));
            }
        }
    }
    let Some((passed, known, failed)) = summary else {
        return Err("the log has no summary line: the run did not finish".to_owned());
    };
    if seen.is_empty() || r.passed.len() + r.other + r.failed.len() == 0 {
        return Err("the run executed no test: nothing was measured".to_owned());
    }
    if passed != Some(r.passed.len()) || known != Some(r.other) || failed != Some(r.failed.len()) {
        return Err(format!(
            "the summary ({passed:?} passed, {known:?} known, {failed:?} failed) disagrees with the log ({} / {} / {})",
            r.passed.len(),
            r.other,
            r.failed.len()
        ));
    }
    Ok(r)
}

/// All runs reported the same passing and failing sets.
///
/// # Errors
///
/// The names that differ between runs.
pub fn stable(runs: &[LogResult]) -> Result<(), String> {
    let Some(first) = runs.first() else {
        return Ok(());
    };
    let mut unstable = BTreeSet::new();
    for r in &runs[1..] {
        unstable.extend(first.passed.symmetric_difference(&r.passed).cloned());
        unstable.extend(first.failed.symmetric_difference(&r.failed).cloned());
    }
    if unstable.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "unstable across runs: {}",
            unstable.into_iter().take(10).collect::<Vec<_>>().join(", ")
        ))
    }
}

/// The gate: `engine` against the oracle `baseline` and the `known` exceptions. Returns every
/// violation (empty means the gate holds).
pub fn evaluate(
    baseline: &BTreeSet<String>,
    engine: &BTreeSet<String>,
    known: &BTreeSet<String>,
    owner_floor_delta: usize,
) -> Vec<String> {
    let mut errors = Vec::new();
    if engine.len() + owner_floor_delta < baseline.len() {
        errors.push(format!(
            "count: the engine passes {}, the baseline {} (owner floor delta {owner_floor_delta})",
            engine.len(),
            baseline.len()
        ));
    }
    for t in baseline.difference(engine).filter(|t| !known.contains(*t)) {
        errors.push(format!("regression: {t}"));
    }
    for t in known.intersection(engine) {
        errors.push(format!(
            "known test passes: {t} (remove it from esctest-known.toml)"
        ));
    }
    for t in known.difference(baseline) {
        errors.push(format!("known test not in the baseline: {t}"));
    }
    errors
}

/// The whole gate for one run: the baseline must be non-empty and recorded at `pin_commit`, then
/// [`evaluate`] judges the run. Returns every violation (empty means the gate holds).
pub fn check_gate(
    baseline: &BaselineFile,
    pin_commit: &str,
    run: &LogResult,
    known: &KnownFile,
) -> Vec<String> {
    let mut errors = Vec::new();
    if baseline.passed.is_empty() {
        errors.push("the baseline is empty: it would let any run hold".to_owned());
    }
    if baseline.commit != pin_commit {
        errors.push(format!(
            "the baseline was recorded at commit {}, the pin is {pin_commit}: re-record it",
            baseline.commit
        ));
    }
    if errors.is_empty() {
        errors.extend(evaluate(
            &baseline.set(),
            &run.passed,
            &known.names(),
            known.owner_floor_delta,
        ));
    }
    errors
}

/// One exception of `esctest-known.toml`.
#[derive(Clone, Debug, Deserialize)]
pub struct KnownEntry {
    pub test: String,
    pub reason: String,
    /// The id of the `divergences.toml` entry that explains the failure.
    pub divergence: String,
    pub authority: String,
    pub decided: String,
}

/// `esctest-known.toml`.
#[derive(Clone, Debug, Deserialize)]
pub struct KnownFile {
    #[serde(default)]
    pub owner_floor_delta: usize,
    #[serde(default)]
    pub known: Vec<KnownEntry>,
}

impl KnownFile {
    /// Parses the file text.
    ///
    /// # Errors
    ///
    /// The TOML error, which names a missing `reason`, `authority` or `decided`.
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    /// The listed test names.
    pub fn names(&self) -> BTreeSet<String> {
        self.known.iter().map(|k| k.test.clone()).collect()
    }
}

/// `esctest-baseline.toml`: the oracle's passing set at the pinned esctest2 commit.
#[derive(Clone, Debug, Deserialize)]
pub struct BaselineFile {
    pub commit: String,
    pub passed: Vec<String>,
}

impl BaselineFile {
    /// Parses the file text.
    ///
    /// # Errors
    ///
    /// The TOML error.
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    /// The passing names as a set.
    pub fn set(&self) -> BTreeSet<String> {
        self.passed.iter().cloned().collect()
    }
}
