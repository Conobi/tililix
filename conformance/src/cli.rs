//! The `conformance` commands. Hand-parsed on purpose: five commands do not justify a parser crate.

use std::path::Path;

use crate::compare::{compare, render_failure, CompareOpts, Outcome};
use crate::corpus::streams;
use crate::differential::Tier;
use crate::divergence::DivergenceFile;
use crate::engine::EngineSubject;
use crate::esctest_runs::{self, judge, run_many, Which};
use crate::fetch::{cache_root, ensure, parse_pins, Curl};
use crate::gate::{run_gate, Check, Verdict};
use crate::mutant::{Mutant, MutantSubject};
use crate::oracle::OracleSubject;
use crate::scratch::Scratch;
use crate::speed::{run_speed, speed_child, GateVerdict};
use crate::subject::SubjectNew;
use crate::types::{Size, SubjectConfig};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

const USAGE: &str = "usage: conformance <command>
  run --self [--tier smoke|full] [--corpus GLOB]   compare the oracle with itself over the corpora
  run --engine [--tier smoke|full] [--corpus GLOB] compare the oracle with the engine over the corpora
  esctest --subject oracle|engine [--runs N] [--write-baseline]
  speed [--switch-gate]                            instruction counts per shape (needs perf counters)
  speed-child --subject S --input FILE [--rows R --cols C]
  fetch [NAME]                                     download and verify the pinned archives
  minimise --mutant NAME FILE [--rows R --cols C]  shrink a mismatch to a pasteable case
  gate [--smoke|--full|--nightly] [--first-run] [--only a,b,..] [--grammar-streams N]
                                                   the switch gate: five checks, PASS only when all hold
exit status: 0 ok, 1 a check failed, 2 usage";

/// Parsed `--flag value` pairs and bare words.
struct Args {
    flags: Vec<(String, Option<String>)>,
    words: Vec<String>,
}

const VALUE_FLAGS: [&str; 12] = [
    "--only",
    "--grammar-streams",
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
const BOOL_FLAGS: [&str; 8] = [
    "--self",
    "--engine",
    "--write-baseline",
    "--switch-gate",
    "--smoke",
    "--full",
    "--nightly",
    "--first-run",
];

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
    if args.get(1).is_some_and(|a| a == "--help" || a == "-h") {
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
        "gate" => cmd_gate(&parsed),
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
                OracleSubject::new(s.size, &s.config()),
                OracleSubject::new(s.size, &s.config()),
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
                OracleSubject::new(s.size, &s.config()),
                EngineSubject::new(s.size, &s.config()),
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

fn scratch(tag: &str) -> Result<Scratch, String> {
    Scratch::create(&std::env::temp_dir(), tag)
}

fn cmd_esctest(a: &Args) -> Result<(), Fail> {
    let which = match a.get("--subject").unwrap_or("oracle") {
        "oracle" => Which::Oracle,
        "engine" => Which::Engine,
        other => return Err(Fail::Usage(format!("--subject {other}: oracle or engine"))),
    };
    let write = a.has("--write-baseline");
    if write && which == Which::Engine {
        return Err(Fail::Usage(
            "--write-baseline records the oracle's passing set: use --subject oracle".into(),
        ));
    }
    let runs: usize = a.num("--runs", if write { 3 } else { 1 })?;
    if write && runs < 3 {
        return Err(Fail::Usage(
            "--write-baseline needs --runs 3 or more: a baseline must be stable".into(),
        ));
    }
    let root = Path::new(ROOT);
    let results = run_many(root, which, runs)?;
    let passed = &results[0].passed;
    if write {
        let pin = esctest_runs::pin(root, "esctest2")?;
        let mut text = format!(
            "# The libghostty oracle's passing esctest2 tests at the pinned commit, from {runs} identical runs\n# (`conformance esctest --subject oracle --runs 3 --write-baseline`). Generated: do not edit.\ncommit = \"{}\"\npassed = [\n",
            pin.commit
        );
        for name in passed {
            text.push_str(&format!("  \"{name}\",\n"));
        }
        text.push_str("]\n");
        std::fs::write(root.join("esctest-baseline.toml"), text).map_err(|e| e.to_string())?;
        println!("wrote esctest-baseline.toml ({} tests)", passed.len());
        return Ok(());
    }
    let verdict = judge(root, &results[0])?;
    println!("esctest: holds ({verdict})");
    Ok(())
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

fn cmd_gate(a: &Args) -> Result<(), Fail> {
    let tier = match (a.has("--smoke"), a.has("--full"), a.has("--nightly")) {
        (false, false, false) | (false, true, false) => Tier::Full,
        (true, false, false) => Tier::Smoke,
        (false, false, true) => Tier::Nightly,
        _ => {
            return Err(Fail::Usage(
                "--smoke, --full and --nightly are exclusive".into(),
            ))
        }
    };
    let only = match a.get("--only") {
        None => None,
        Some(list) => {
            let mut checks = Vec::new();
            for l in list.split(',') {
                let mut chars = l.chars();
                match (chars.next().and_then(Check::from_letter), chars.next()) {
                    (Some(c), None) => checks.push(c),
                    _ => {
                        return Err(Fail::Usage(format!(
                            "--only {list}: letters a to e, comma separated"
                        )))
                    }
                }
            }
            Some(checks)
        }
    };
    let grammar: Option<usize> = match a.get("--grammar-streams") {
        None => None,
        Some(v) => Some(
            v.parse()
                .map_err(|_| Fail::Usage(format!("--grammar-streams {v:?} is not a number")))?,
        ),
    };
    let first_run = a.has("--first-run");
    let root = Path::new(ROOT);
    let repo = root.parent().unwrap_or(root);
    let mut eval = |c: Check| match c {
        Check::A => gate_a(root),
        Check::B => crate::differential::gate_b(root, tier, grammar, first_run),
        Check::C => crate::gate::run_suites(repo, &crate::gate::shuttle_target(repo)),
        Check::D => crate::differential::gate_d(root, tier, grammar),
        Check::E => crate::gate::run_speed(repo),
    };
    let report = run_gate(&mut eval, only.as_deref());
    print!("{}", report.render());
    if report.pass() {
        Ok(())
    } else {
        Err(Fail::Check("the gate does not hold".into()))
    }
}

fn gate_a(root: &Path) -> Verdict {
    match run_many(root, Which::Engine, 1) {
        Ok(runs) => match judge(root, &runs[0]) {
            Ok(detail) => Verdict::Pass(detail),
            Err(why) => Verdict::Fail(why.replace('\n', "; ")),
        },
        Err(why) => Verdict::Fail(why),
    }
}
