//! The full differential behind check (b): every stream through the oracle and the engine,
//! tallied against the reviewed divergence file.

use std::collections::BTreeMap;
use std::path::Path;

use crate::compare::{compare, render_failure, CompareOpts, Outcome};
use crate::corpus::{streams, Stream};
use crate::divergence::DivergenceFile;
use crate::engine::EngineSubject;
use crate::gate::Verdict;
use crate::oracle::OracleSubject;
use crate::subject::SubjectNew;

/// How much of each corpus a gate run covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// Short shapes and 2,000 grammar streams: minutes, in CI.
    Smoke,
    /// Long shapes and 20,000 grammar streams.
    Full,
    /// As full, with a million grammar streams unless told otherwise.
    Nightly,
}

impl Tier {
    /// Bytes of each seeded shape.
    pub fn shape_len(self) -> usize {
        match self {
            Tier::Smoke => 20_000,
            Tier::Full | Tier::Nightly => 200_000,
        }
    }

    /// Generated grammar streams.
    pub fn grammar_streams(self) -> usize {
        match self {
            Tier::Smoke => 2_000,
            Tier::Full => 20_000,
            Tier::Nightly => 1_000_000,
        }
    }
}

/// What a run of streams found.
#[derive(Clone, Debug, Default)]
pub struct Tally {
    pub streams: usize,
    pub equal: usize,
    pub explained: usize,
    pub truncated: usize,
    pub unexplained: usize,
    pub no_checkpoints: usize,
    /// Rendered unexplained differences, in stream order.
    pub failures: Vec<String>,
    /// Streams cut short, per entry id.
    pub truncated_by: BTreeMap<String, usize>,
    /// Per stream: its name, and the entry ids that explained it (empty when it was equal).
    pub explained_by: Vec<(String, Vec<String>)>,
}

impl Tally {
    /// One line: counts, then the truncations per entry.
    pub fn summary(&self) -> String {
        let mut s = format!(
            "{} streams: {} equal, {} explained, {} truncated, {} unexplained, {} without checkpoints",
            self.streams, self.equal, self.explained, self.truncated, self.unexplained, self.no_checkpoints
        );
        for (id, n) in &self.truncated_by {
            s.push_str(&format!("; truncated by {id}: {n}"));
        }
        s
    }
}

/// Compares every stream, marking fired entries in `div`.
pub fn run_streams(all: &[Stream], div: &mut DivergenceFile) -> Tally {
    let opts = CompareOpts::default();
    let mut t = Tally::default();
    for s in all {
        t.streams += 1;
        let make = || {
            (
                OracleSubject::new(s.size, &s.config()),
                EngineSubject::new(s.size, &s.config()),
            )
        };
        match compare(&mut { make }, &s.bytes, div, &opts) {
            Outcome::Equal { .. } => t.equal += 1,
            Outcome::Explained { ids, .. } => {
                t.explained += 1;
                t.explained_by.push((s.name.clone(), ids));
            }
            Outcome::Truncated { id, .. } => {
                t.truncated += 1;
                t.explained_by.push((s.name.clone(), vec![id.clone()]));
                *t.truncated_by.entry(id).or_default() += 1;
            }
            Outcome::Unexplained(f) => {
                t.unexplained += 1;
                t.failures.push(render_failure(&s.name, s.size, &f));
            }
            Outcome::NoCheckpoints => t.no_checkpoints += 1,
        }
    }
    t
}

/// The tally rules of check (b): nothing unexplained, nothing `todo`, and, on a full run, no stale
/// entry. Returns the reasons it does not hold.
pub fn judge_tally(t: &Tally, div: &DivergenceFile, check_stale: bool) -> Vec<String> {
    let mut why = Vec::new();
    if t.streams == t.no_checkpoints {
        why.push("no stream was compared at a checkpoint".to_owned());
    }
    if t.unexplained > 0 {
        why.push(format!("{} streams are unexplained", t.unexplained));
    }
    let todos: Vec<String> = div
        .entries()
        .iter()
        .filter(|e| e.is_todo())
        .map(|e| e.id.clone())
        .collect();
    if !todos.is_empty() {
        why.push(format!("open todo entries: {}", todos.join(", ")));
    }
    if check_stale {
        let stale = div.stale();
        if !stale.is_empty() {
            why.push(format!("stale entries: {}", stale.join(", ")));
        }
    }
    why
}

/// Check (b): the committed cases, the seeded shapes and the generated grammar streams, through
/// both subjects, against the reviewed divergence file.
pub fn gate_b(root: &Path, tier: Tier, grammar: Option<usize>, first_run: bool) -> Verdict {
    let text = match std::fs::read_to_string(root.join("divergences.toml")) {
        Ok(t) => t,
        Err(e) => return Verdict::NotRun(format!("divergences.toml: {e}")),
    };
    let mut div = match DivergenceFile::parse(&text) {
        Ok(d) => d,
        Err(e) => return Verdict::Fail(format!("divergences.toml: {e}")),
    };
    let mut all = match streams(&root.join("cases"), tier.shape_len()) {
        Ok(s) => s,
        Err(e) => return Verdict::NotRun(e),
    };
    let count = grammar.unwrap_or_else(|| tier.grammar_streams());
    all.extend(crate::grammar::streams(
        crate::grammar::SEED,
        count,
        crate::grammar::Options::default(),
    ));
    let tally = run_streams(&all, &mut div);
    if first_run {
        for f in &tally.failures {
            println!("{f}");
        }
    }
    // The matrix runs first: the resize entries fire only there, and the stale check reads `fired`.
    let resize = crate::resize_matrix::run(&mut div);
    let mut why = judge_tally(&tally, &div, true);
    if first_run {
        for f in &resize.failures {
            println!("{f}");
        }
    }
    if resize.unexplained > 0 {
        why.push(format!(
            "{} resize runs are unexplained",
            resize.unexplained
        ));
    }
    let summary = format!("{}; resize matrix: {}", tally.summary(), resize.summary());
    if why.is_empty() {
        Verdict::Pass(summary)
    } else {
        Verdict::Fail(format!("{}; {summary}", why.join("; ")))
    }
}

/// Check (d): every supported row has a committed case, and the grammar reaches each in at least
/// 50 streams of its first 2,000.
pub fn gate_d(root: &Path, _tier: Tier, _grammar: Option<usize>) -> Verdict {
    let cases = match crate::corpus::load_cases(&root.join("cases")) {
        Ok(c) => c,
        Err(e) => return Verdict::NotRun(e),
    };
    let mut pairs = Vec::new();
    for c in &cases {
        match c.bytes() {
            Ok(b) => pairs.push((b, c.covers.clone())),
            Err(e) => return Verdict::Fail(e),
        }
    }
    let missing = crate::coverage::uncovered(&pairs);
    let thin: Vec<String> = crate::grammar::row_counts(
        crate::grammar::SEED,
        2000,
        crate::grammar::Options::default(),
    )
    .into_iter()
    .filter(|(_, n)| *n < 50)
    .map(|(id, n)| format!("{id}={n}"))
    .collect();
    let mut why = Vec::new();
    if !missing.is_empty() {
        why.push(format!("rows without a case: {}", missing.join(", ")));
    }
    if !thin.is_empty() {
        why.push(format!(
            "rows in fewer than 50 grammar streams: {}",
            thin.join(", ")
        ));
    }
    if why.is_empty() {
        Verdict::Pass(format!(
            "{} supported rows, each with a case and at least 50 grammar streams",
            crate::coverage::supported_ids().len()
        ))
    } else {
        Verdict::Fail(why.join("; "))
    }
}
