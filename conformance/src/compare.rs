//! Runs one stream through two subjects, dump by dump, and classifies every difference.

use std::time::Duration;

use crate::ddmin::ddmin;
use crate::diff::{diff, FieldDiff};
use crate::divergence::{Context, DivergenceFile, Verdict};
use crate::scanner::scan;
use crate::subject::Subject;
use crate::types::{to_hex, Level, Size};

/// Limits of one comparison.
#[derive(Clone, Debug)]
pub struct CompareOpts {
    /// L0/L1 checkpoints per stream, evenly spread, the end of the stream included.
    pub max_checkpoints: usize,
    /// Of those, how many (evenly spread, the last included) are also read at L2.
    pub l2_checkpoints: usize,
    /// Time the minimiser may take.
    pub minimise_budget: Duration,
}

impl Default for CompareOpts {
    fn default() -> Self {
        Self {
            max_checkpoints: 1000,
            l2_checkpoints: 8,
            minimise_budget: Duration::from_secs(60),
        }
    }
}

/// An unexplained mismatch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// Byte offset of the checkpoint.
    pub at: usize,
    pub level: Level,
    pub diffs: Vec<FieldDiff>,
    /// The smallest failing prefix found, or the prefix itself when minimising was off or timed out.
    pub minimised: Vec<u8>,
    pub timed_out: bool,
}

/// How a stream compared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Equal {
        checkpoints: usize,
    },
    /// Every difference was explained by these entries.
    Explained {
        ids: Vec<String>,
        checkpoints: usize,
    },
    /// An entry with `after = "stop"` fired at this offset; the rest of the stream was not compared.
    Truncated {
        id: String,
        at: usize,
    },
    Unexplained(Box<Failure>),
    /// No checkpoint was compared (a zero cap): nothing was measured, so this is never a pass.
    NoCheckpoints,
}

fn spread(n: usize, k: usize) -> Vec<usize> {
    if n <= k {
        return (0..n).collect();
    }
    (0..k)
        .map(|i| if k == 1 { n - 1 } else { i * (n - 1) / (k - 1) })
        .collect()
}

/// `(offset, level)` checkpoints for `input`: only ground offsets get L2.
fn checkpoints(input: &[u8], opts: &CompareOpts) -> Vec<(usize, Level)> {
    let ground = scan(input).ground;
    let mut candidates: Vec<usize> = ground.iter().copied().filter(|&g| g > 0).collect();
    if candidates.last() != Some(&input.len()) {
        candidates.push(input.len());
    }
    let ground_end = ground.last() == Some(&input.len());
    let picks: Vec<usize> = spread(candidates.len(), opts.max_checkpoints)
        .into_iter()
        .map(|i| candidates[i])
        .collect();
    let l2: Vec<usize> = spread(picks.len(), opts.l2_checkpoints)
        .into_iter()
        .map(|i| picks[i])
        .collect();
    picks
        .into_iter()
        .map(|at| {
            let is_ground = ground.binary_search(&at).is_ok() && (at != input.len() || ground_end);
            (
                at,
                if is_ground && l2.contains(&at) {
                    Level::L2
                } else {
                    Level::L1
                },
            )
        })
        .collect()
}

fn compare_once<A: Subject, B: Subject>(
    make: &mut dyn FnMut() -> (A, B),
    input: &[u8],
    div: &mut DivergenceFile,
    opts: &CompareOpts,
) -> Outcome {
    let (mut theirs, mut ours) = make();
    let (mut fed, mut ids, mut count) = (0usize, Vec::<String>::new(), 0usize);
    for (at, level) in checkpoints(input, opts) {
        theirs.feed(&input[fed..at]);
        ours.feed(&input[fed..at]);
        fed = at;
        let diffs = diff(&theirs.dump(level), &ours.dump(level));
        count += 1;
        let ctx = Context::new(&input[..at], theirs.size());
        match div.classify(&diffs, &ctx) {
            Verdict::Equal => {}
            Verdict::Explained(id) => {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            Verdict::Truncated(id) => return Outcome::Truncated { id, at },
            Verdict::Unexplained => {
                let failure = Failure {
                    at,
                    level,
                    diffs,
                    minimised: input[..at].to_vec(),
                    timed_out: false,
                };
                return Outcome::Unexplained(Box::new(failure));
            }
        }
    }
    if count == 0 {
        Outcome::NoCheckpoints
    } else if ids.is_empty() {
        Outcome::Equal { checkpoints: count }
    } else {
        Outcome::Explained {
            ids,
            checkpoints: count,
        }
    }
}

/// Compares `input` on a pair built by `make`; an unexplained mismatch is minimised by running
/// the same comparison on fresh pairs (with a copy of `div`) until `opts.minimise_budget`.
pub fn compare<A: Subject, B: Subject>(
    make: &mut dyn FnMut() -> (A, B),
    input: &[u8],
    div: &mut DivergenceFile,
    opts: &CompareOpts,
) -> Outcome {
    let template = div.clone();
    let outcome = compare_once(make, input, div, opts);
    let Outcome::Unexplained(mut failure) = outcome else {
        return outcome;
    };
    let prefix = failure.minimised.clone();
    let small = ddmin(&prefix, opts.minimise_budget, &mut |bytes| {
        let mut copy = template.clone();
        matches!(
            compare_once(make, bytes, &mut copy, opts),
            Outcome::Unexplained(_)
        )
    });
    failure.minimised = small.bytes;
    failure.timed_out = small.timed_out;
    Outcome::Unexplained(failure)
}

/// A TOML string literal for `bytes`: a basic string when printable UTF-8, else `None`.
fn toml_basic(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    Some(out)
}

/// A ready-to-paste `[[case]]` for `conformance/cases/*.toml`.
pub fn render_case(name: &str, size: Size, bytes: &[u8], note: &str) -> String {
    let input = match toml_basic(bytes) {
        Some(s) => format!("input = {s}"),
        None => format!("input_hex = \"{}\"", to_hex(bytes)),
    };
    format!(
        "[[case]]\nname = \"{name}\"\nrows = {}\ncols = {}\n{input}\nnote = {}\n",
        size.rows,
        size.cols,
        toml_basic(note.as_bytes()).unwrap_or_else(|| "\"\"".to_owned())
    )
}

/// The human report of an unexplained mismatch, ending with the case to paste.
pub fn render_failure(name: &str, size: Size, f: &Failure) -> String {
    let mut out = format!(
        "UNEXPLAINED MISMATCH in {name} at byte {} (level {:?})\n",
        f.at, f.level
    );
    for d in f.diffs.iter().take(12) {
        out.push_str(&format!(
            "  {} {}: oracle {} engine {}\n",
            d.path, d.at, d.theirs, d.ours
        ));
    }
    if f.diffs.len() > 12 {
        out.push_str(&format!("  ... and {} more\n", f.diffs.len() - 12));
    }
    out.push_str(&format!(
        "\nMinimised to {} bytes{}. Paste into conformance/cases/*.toml, or explain it in divergences.toml:\n\n",
        f.minimised.len(),
        if f.timed_out { " (budget ran out; not minimal)" } else { "" }
    ));
    out.push_str(&render_case(
        &format!("min-{name}"),
        size,
        &f.minimised,
        &format!("minimised from {name}"),
    ));
    out
}
