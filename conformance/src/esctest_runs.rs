//! Running the pinned esctest2 against either subject and judging the runs against the baseline.

use std::path::Path;
use std::time::Duration;

use crate::checksum_rect::EngineChecksum;
use crate::engine::EngineSubject;
use crate::esctest::{check_gate, parse_log, stable, BaselineFile, KnownFile, LogResult};
use crate::fetch::{cache_root, ensure, parse_pins, Curl};
use crate::intercept::Interceptor;
use crate::oracle::OracleSubject;
use crate::runner::{esctest_dir, find_python, run_esctest, EsctestConfig};
use crate::scratch::Scratch;
use crate::subject::SubjectNew;
use crate::types::{Size, SubjectConfig};

/// The XTCHECKSUM bits esctest2 expects at start (xterm patch 411 with the 7-bit mask).
pub const CHECKSUM_BITS: u8 = 23;

/// Which subject esctest2 drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    /// libghostty-vt.
    Oracle,
    /// tililix-engine, answered through the harness's checksum source.
    Engine,
}

/// The pin named `esctest2`.
///
/// # Errors
///
/// A message when `pins.toml` is unreadable or lacks it.
pub fn pin(root: &Path, name: &str) -> Result<crate::fetch::Pin, String> {
    let text = std::fs::read_to_string(root.join("pins.toml")).map_err(|e| e.to_string())?;
    parse_pins(&text)?
        .into_iter()
        .find(|p| p.name == name)
        .ok_or_else(|| format!("no pin named {name}"))
}

/// Runs esctest2 `runs` times against `which`, printing one line per run; the runs must agree.
///
/// # Errors
///
/// A message when a run cannot start or finish, a log is over its cap, or the runs differ.
pub fn run_many(root: &Path, which: Which, runs: usize) -> Result<Vec<LogResult>, String> {
    let pin = pin(root, "esctest2")?;
    let tree = ensure(&pin, &cache_root()?, &Curl)?;
    let python = find_python().ok_or_else(|| "python3 is not on PATH".to_owned())?;
    let mut results = Vec::new();
    for i in 0..runs {
        let dir = Scratch::create(&std::env::temp_dir(), &format!("esctest{i}"))?;
        let cfg = EsctestConfig {
            python: python.clone(),
            dir: esctest_dir(&tree, &pin.commit),
            scratch: dir.path().to_owned(),
            deadline: Duration::from_secs(900),
        };
        let size = Size::new(25, 80);
        let subject_cfg = SubjectConfig {
            xt_checksum_extension: Some(CHECKSUM_BITS),
            ..SubjectConfig::default()
        };
        let log = match which {
            Which::Oracle => {
                let mut subject = OracleSubject::new(size, &subject_cfg);
                run_esctest::<_, crate::intercept::NoChecksum>(&mut subject, None, &cfg)?
            }
            Which::Engine => {
                let mut subject = EngineSubject::new(size, &subject_cfg);
                let (mut ic, mut src) = (Interceptor::new(CHECKSUM_BITS), EngineChecksum::new());
                let log = run_esctest(&mut subject, Some((&mut ic, &mut src)), &cfg)?;
                if src.flooded() {
                    return Err(format!(
                        "the run asked for more than {} checksums",
                        crate::checksum_rect::MAX_REQUESTS
                    ));
                }
                log
            }
        };
        let r = parse_log(&log)?;
        println!(
            "run {}: {} passed, {} known or skipped, {} failed",
            i + 1,
            r.passed.len(),
            r.other,
            r.failed.len()
        );
        results.push(r);
    }
    stable(&results)?;
    Ok(results)
}

/// The gate for one engine run: the oracle baseline, the known exceptions and the count rule.
///
/// # Errors
///
/// The unreadable files, or the list of violations joined by newlines.
pub fn judge(root: &Path, run: &LogResult) -> Result<String, String> {
    let pin = pin(root, "esctest2")?;
    let read =
        |name: &str| std::fs::read_to_string(root.join(name)).map_err(|e| format!("{name}: {e}"));
    let baseline = BaselineFile::parse(&read("esctest-baseline.toml")?)?;
    let known = KnownFile::parse(&read("esctest-known.toml")?)?;
    let errors = check_gate(&baseline, &pin.commit, run, &known);
    if errors.is_empty() {
        Ok(format!(
            "{} passed, baseline {}",
            run.passed.len(),
            baseline.passed.len()
        ))
    } else {
        Err(errors.join("\n"))
    }
}
