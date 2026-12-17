//! The `conformance` commands. Hand-parsed on purpose: five commands do not justify a parser crate.

use std::path::Path;
use std::time::Duration;

use crate::compare::{compare, render_failure, CompareOpts, Outcome};
use crate::corpus::streams;
use crate::divergence::DivergenceFile;
use crate::engine::EngineSubject;
use crate::esctest::{check_gate, parse_log, stable, BaselineFile, KnownFile};
use crate::fetch::{cache_root, ensure, parse_pins, Curl};
use crate::mutant::{Mutant, MutantSubject};
use crate::oracle::OracleSubject;
use crate::runner::{esctest_dir, find_python, run_esctest, EsctestConfig};
use crate::scratch::Scratch;
use crate::speed::{run_speed, speed_child, GateVerdict};
use crate::subject::SubjectNew;
use crate::types::{Size, SubjectConfig};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

const USAGE: &str = "usage: conformance <command>
  run --self [--tier smoke|full] [--corpus GLOB]   compare the oracle with itself over the corpora
  run --engine [--tier smoke|full] [--corpus GLOB] compare the oracle with the engine over the corpora
  esctest --subject oracle [--runs N] [--write-baseline]
  speed [--switch-gate]                            instruction counts per shape (needs perf counters)
  speed-child --subject S --input FILE [--rows R --cols C]
  fetch [NAME]                                     download and verify the pinned archives
  minimise --mutant NAME FILE [--rows R --cols C]  shrink a mismatch to a pasteable case
exit status: 0 ok, 1 a check failed, 2 usage";

/// Parsed `--flag value` pairs and bare words.
struct Args {
    flags: Vec<(String, Option<String>)>,
    words: Vec<String>,
}

const VALUE_FLAGS: [&str; 10] = [
    "--tier",
    "--corpus",
    "--subject",
    "--runs",
    "--input",
    "--rows",
    "--cols",
    "--mutant",
    "--shape-len",
    "--name",
];
const BOOL_FLAGS: [&str; 4] = ["--self", "--engine", "--write-baseline", "--switch-gate"];

fn parse(args: &[String]) -> Result<Args, String> {
    let (mut flags, mut words) = (Vec::new(), Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if VALUE_FLAGS.contains(&a.as_str()) {
            let v = it.next().ok_or_else(|| format!("{a} needs a value"))?;
            flags.push((a.clone(), Some(v.clone())));
        } else if BOOL_FLAGS.contains(&a.as_str()) {
            flags.push((a.clone(), None));
        } else if a.starts_with("--") {
            return Err(format!("unknown flag {a}"));
        } else {
            words.push(a.clone());
        }
    }
    Ok(Args { flags, words })
}

impl Args {
    fn has(&self, f: &str) -> bool {
        self.flags.iter().any(|(n, _)| n == f)
    }
    fn get(&self, f: &str) -> Option<&str> {
        self.flags
            .iter()
            .find(|(n, _)| n == f)
            .and_then(|(_, v)| v.as_deref())
    }
    fn num<T: std::str::FromStr>(&self, f: &str, default: T) -> Result<T, String> {
        self.get(f).map_or(Ok(default), |v| {
            v.parse().map_err(|_| format!("{f}: {v:?} is not a number"))
        })
    }
}

/// `*` matches any run of characters; everything else is literal.
fn glob(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let (mut at, last) = (0usize, parts.len() - 1);
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            if !text.starts_with(part) {
                return false;
            }
            at = part.len();
        } else if i == last {
            return text.len() >= at + part.len() && text.ends_with(part);
        } else {
            match text[at..].find(part) {
                Some(p) => at += p + part.len(),
                None => return false,
            }
        }
    }
    at == text.len()
}

/// Runs a command; returns the process exit status.
pub fn run(args: &[String]) -> u8 {
    let Some(cmd) = args.first() else {
        eprintln!("{USAGE}");
        return 2;
    };
    if cmd == "--help" || cmd == "-h" {
        println!("{USAGE}");
        return 0;
    }
    let parsed = match parse(&args[1..]) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("conformance: {e}\n{USAGE}");
            return 2;
        }
    };
    let result = match cmd.as_str() {
        "run" => cmd_run(&parsed),
        "esctest" => cmd_esctest(&parsed),
        "speed" => cmd_speed(&parsed),
        "speed-child" => cmd_speed_child(&parsed),
        "fetch" => cmd_fetch(&parsed),
        "minimise" => cmd_minimise(&parsed),
        other => Err(Fail::Usage(format!(
            "unknown or not yet available command {other}"
        ))),
    };
    match result {
        Ok(()) => 0,
        Err(Fail::Check(m)) => {
            eprintln!("conformance: {m}");
            1
        }
        Err(Fail::Usage(m)) => {
            eprintln!("conformance: {m}\n{USAGE}");
            2
        }
    }
}

enum Fail {
    Check(String),
    Usage(String),
}

impl From<String> for Fail {
    fn from(m: String) -> Self {
        Fail::Check(m)
    }
}

fn cmd_run(a: &Args) -> Result<(), Fail> {
    let engine = a.has("--engine");
    if engine == a.has("--self") {
        return Err(Fail::Usage(
            "`run` needs exactly one of --self (the oracle against itself) or --engine (the oracle against the engine)".into(),
        ));
    }
    let shape_len = match a.get("--tier").unwrap_or("smoke") {
        "smoke" => 20_000,
        "full" => 200_000,
        other => return Err(Fail::Usage(format!("--tier {other}: smoke or full"))),
    };
    let filter = a.get("--corpus").unwrap_or("*");
    let all = streams(&Path::new(ROOT).join("cases"), shape_len)?;
    let chosen: Vec<_> = all.iter().filter(|s| glob(filter, &s.name)).collect();
    if chosen.is_empty() {
        return Err(Fail::Check(format!("no stream matches {filter:?}")));
    }
    if engine {
        return run_engine(&chosen);
    }
    let opts = CompareOpts::default();
    let mut bad = 0;
    for s in chosen {
        let mut div = DivergenceFile::default();
        let make = || {
            (
                OracleSubject::new(s.size, &SubjectConfig::default()),
                OracleSubject::new(s.size, &SubjectConfig::default()),
            )
        };
        match compare(&mut { make }, &s.bytes, &mut div, &opts) {
            Outcome::Equal { checkpoints } if checkpoints > 0 => {
                println!("ok  {} ({checkpoints} checkpoints)", s.name)
            }
            other => {
                bad += 1;
                match other {
                    Outcome::Unexplained(f) => println!("{}", render_failure(&s.name, s.size, &f)),
                    o => println!("FAIL {}: {o:?}", s.name),
                }
            }
        }
    }
    if bad == 0 {
        Ok(())
    } else {
        Err(Fail::Check(format!("{bad} stream(s) differ")))
    }
}

/// Compares the oracle with the engine over `chosen`, one line per stream and a tally.
///
/// A measurement, not a gate: the exit status is 0 whatever the tally. Nothing is written to disk.
fn run_engine(chosen: &[&crate::corpus::Stream]) -> Result<(), Fail> {
    let text = std::fs::read_to_string(Path::new(ROOT).join("divergences.toml"))
        .map_err(|e| format!("divergences.toml: {e}"))?;
    let opts = CompareOpts::default();
    // equal, explained, truncated, unexplained, no checkpoints
    let mut tally = [0usize; 5];
    for s in chosen {
        // `compare` counts the entries that fire, so every stream parses a fresh file.
        let mut div = DivergenceFile::parse(&text)?;
        let make = || {
            (
                OracleSubject::new(s.size, &SubjectConfig::default()),
                EngineSubject::new(s.size, &SubjectConfig::default()),
            )
        };
        match compare(&mut { make }, &s.bytes, &mut div, &opts) {
            Outcome::Equal { .. } => {
                tally[0] += 1;
                println!("equal {}", s.name);
            }
            Outcome::Explained { ids, .. } => {
                tally[1] += 1;
                println!("explained {} {}", s.name, ids.join(","));
            }
            Outcome::Truncated { id, at } => {
                tally[2] += 1;
                println!("truncated {} {id} at {at}", s.name);
            }
            Outcome::Unexplained(f) => {
                tally[3] += 1;
                println!("UNEXPLAINED {}", render_failure(&s.name, s.size, &f));
            }
            Outcome::NoCheckpoints => {
                tally[4] += 1;
                println!("no-checkpoints {}", s.name);
            }
        }
    }
    println!(
        "streams {} equal {} explained {} truncated {} unexplained {} no_checkpoints {}",
        chosen.len(),
        tally[0],
        tally[1],
        tally[2],
        tally[3],
        tally[4]
    );
    Ok(())
}

fn pin(name: &str) -> Result<crate::fetch::Pin, String> {
    let text =
        std::fs::read_to_string(Path::new(ROOT).join("pins.toml")).map_err(|e| e.to_string())?;
    parse_pins(&text)?
        .into_iter()
        .find(|p| p.name == name)
        .ok_or_else(|| format!("no pin named {name}"))
}

fn scratch(tag: &str) -> Result<Scratch, String> {
    Scratch::create(&std::env::temp_dir(), tag)
}

fn cmd_esctest(a: &Args) -> Result<(), Fail> {
    if a.get("--subject").unwrap_or("oracle") != "oracle" {
        return Err(Fail::Usage(
            "only --subject oracle exists until the engine subject lands".into(),
        ));
    }
    let write = a.has("--write-baseline");
    let runs: usize = a.num("--runs", if write { 3 } else { 1 })?;
    if write && runs < 3 {
        return Err(Fail::Usage(
            "--write-baseline needs --runs 3 or more: a baseline must be stable".into(),
        ));
    }
    let pin = pin("esctest2")?;
    let tree = ensure(&pin, &cache_root()?, &Curl)?;
    let python = find_python().ok_or_else(|| "python3 is not on PATH".to_owned())?;
    let mut results = Vec::new();
    for i in 0..runs {
        let dir = scratch(&format!("esctest{i}"))?;
        let cfg = EsctestConfig {
            python: python.clone(),
            dir: esctest_dir(&tree, &pin.commit),
            scratch: dir.path().to_owned(),
            deadline: Duration::from_secs(900),
        };
        let mut subject = OracleSubject::new(
            Size::new(25, 80),
            &SubjectConfig {
                xt_checksum_extension: Some(23),
                ..SubjectConfig::default()
            },
        );
        let log = run_esctest::<_, NoSource>(&mut subject, None, &cfg)?;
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
    let passed = &results[0].passed;
    if write {
        let mut text = format!(
            "# The libghostty oracle's passing esctest2 tests at the pinned commit, from {runs} identical runs\n# (`conformance esctest --subject oracle --runs 3 --write-baseline`). Generated: do not edit.\ncommit = \"{}\"\npassed = [\n",
            pin.commit
        );
        for name in passed {
            text.push_str(&format!("  \"{name}\",\n"));
        }
        text.push_str("]\n");
        std::fs::write(Path::new(ROOT).join("esctest-baseline.toml"), text)
            .map_err(|e| e.to_string())?;
        println!("wrote esctest-baseline.toml ({} tests)", passed.len());
        return Ok(());
    }
    let baseline = BaselineFile::parse(
        &std::fs::read_to_string(Path::new(ROOT).join("esctest-baseline.toml"))
            .map_err(|e| e.to_string())?,
    )?;
    let known = KnownFile::parse(
        &std::fs::read_to_string(Path::new(ROOT).join("esctest-known.toml"))
            .map_err(|e| e.to_string())?,
    )?;
    let errors = check_gate(&baseline, &pin.commit, &results[0], &known);
    if errors.is_empty() {
        println!(
            "esctest: holds ({} passed, baseline {})",
            passed.len(),
            baseline.passed.len()
        );
        Ok(())
    } else {
        Err(Fail::Check(errors.join("\n")))
    }
}

/// Placeholder source type for runs that need no interceptor.
struct NoSource;

impl<S: crate::subject::Subject> crate::intercept::ChecksumSource<S> for NoSource {
    fn checksum(&mut self, _: &mut S, _: crate::intercept::RawRect, _: u8) -> u16 {
        0
    }
}

fn cmd_speed(a: &Args) -> Result<(), Fail> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = scratch("speed")?;
    let report = run_speed(&exe, dir.path(), a.num("--shape-len", 2_000_000)?);
    print!("{}", report.render());
    match report.verdict(a.has("--switch-gate")) {
        GateVerdict::Pass => Ok(()),
        GateVerdict::NotRun(_) => {
            println!("speed: not run here (no engine subject or no hardware counters); this is neither a pass nor a failure");
            Ok(())
        }
        GateVerdict::Fail(why) => Err(Fail::Check(why.join("\n"))),
    }
}

fn cmd_speed_child(a: &Args) -> Result<(), Fail> {
    let subject = a
        .get("--subject")
        .ok_or_else(|| Fail::Usage("--subject is required".into()))?;
    let input = a
        .get("--input")
        .ok_or_else(|| Fail::Usage("--input is required".into()))?;
    speed_child(
        subject,
        Path::new(input),
        a.num("--rows", 24)?,
        a.num("--cols", 80)?,
    )?;
    Ok(())
}

fn cmd_fetch(a: &Args) -> Result<(), Fail> {
    let text =
        std::fs::read_to_string(Path::new(ROOT).join("pins.toml")).map_err(|e| e.to_string())?;
    for p in parse_pins(&text)?
        .into_iter()
        .filter(|p| a.words.first().is_none_or(|n| *n == p.name))
    {
        let tree = ensure(&p, &cache_root()?, &Curl)?;
        println!("{}: verified, extracted to {}", p.name, tree.display());
    }
    Ok(())
}

fn cmd_minimise(a: &Args) -> Result<(), Fail> {
    let name = a.get("--mutant").ok_or_else(|| {
        Fail::Usage("--mutant NAME is required (the engine subject does not exist yet)".into())
    })?;
    let mutant =
        Mutant::parse(name).ok_or_else(|| Fail::Usage(format!("unknown mutant {name}")))?;
    let file = a
        .words
        .first()
        .ok_or_else(|| Fail::Usage("a stream FILE is required".into()))?;
    let bytes = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
    let size = Size::new(a.num("--rows", 24)?, a.num("--cols", 80)?);
    let cfg = SubjectConfig::default();
    let mut div = DivergenceFile::default();
    let out = compare(
        &mut || {
            (
                OracleSubject::new(size, &cfg),
                MutantSubject::new(size, &cfg, mutant),
            )
        },
        &bytes,
        &mut div,
        &CompareOpts::default(),
    );
    match out {
        Outcome::Unexplained(f) => {
            println!("{}", render_failure("input", size, &f));
            Err(Fail::Check("the streams differ".into()))
        }
        other => {
            println!("no unexplained difference: {other:?}");
            Ok(())
        }
    }
}
