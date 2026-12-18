//! The resize matrix: one grid size to another, with the cursor, the content, the history policy,
//! autowrap and the screen varied, compared after the resize and after the first full redraw.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::diff::diff;
use crate::divergence::{Context, DivergenceFile, Verdict};
use crate::engine::EngineSubject;
use crate::oracle::OracleSubject;
use crate::subject::{Subject, SubjectNew};
use crate::types::{Level, Size, SubjectConfig};

const START: Size = Size { rows: 6, cols: 12 };
const TARGETS: [(&str, Size); 8] = [
    ("grow-rows", Size { rows: 10, cols: 12 }),
    ("shrink-rows", Size { rows: 3, cols: 12 }),
    ("grow-cols", Size { rows: 6, cols: 20 }),
    ("shrink-cols", Size { rows: 6, cols: 7 }),
    ("grow-both", Size { rows: 9, cols: 18 }),
    ("shrink-both", Size { rows: 4, cols: 8 }),
    ("one-column", Size { rows: 6, cols: 1 }),
    ("one-row", Size { rows: 1, cols: 12 }),
];
const CURSORS: [(&str, &str); 4] = [
    ("top", "\x1b[1;1H"),
    ("middle", "\x1b[3;5H"),
    ("bottom", "\x1b[6;12H"),
    ("margins", "\x1b[2;5r\x1b[3;3H"),
];
const CONTENTS: [(&str, &str); 5] = [
    ("empty", ""),
    ("short-lines", "ab\r\ncd\r\nef\r\ngh\r\nij\r\nkl\r\nmn\r\nop\r\n"),
    ("wrapped-lines", "abcdefghijklmnopqrstuvwxyz0123456789\r\nABCDEFGHIJKLMNOPQRSTUVWXYZ\r\n"),
    ("wide-at-the-edge", "abcdefghij\u{4e2d}\u{4e2d}\u{4e2d}\r\n12345678901\u{4e2d}\u{4e2d}\r\n"),
    ("prompt-sgr", "\x1b[1;32muser@host\x1b[0m:\x1b[34m~/src\x1b[0m$ ls\r\nfile one  file two\r\n\x1b[1;32muser@host\x1b[0m:\x1b[34m~/src\x1b[0m$ "),
];

/// One run of the matrix.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Run {
    /// Names the axes, for failures.
    pub name: String,
    /// What is fed before the resize.
    pub setup: Vec<u8>,
    /// The size resized to.
    pub to: Size,
    /// Whether growing pulls history into view.
    pub pull: bool,
}

/// Every distinct run: duplicates (an empty grid ignores the cursor, autowrap and screen) are folded.
pub fn runs() -> Vec<Run> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (tname, to) in TARGETS {
        for (cname, cursor) in CURSORS {
            for (kname, content) in CONTENTS {
                for pull in [true, false] {
                    for wrap in [true, false] {
                        for alt in [false, true] {
                            let mut setup = String::new();
                            if alt {
                                setup.push_str("\x1b[?1049h");
                            }
                            setup.push_str(if wrap { "\x1b[?7h" } else { "\x1b[?7l" });
                            setup.push_str(content);
                            setup.push_str(cursor);
                            let run = Run {
                                name: format!(
                                    "resize:{tname}:{cname}:{kname}:{}:{}:{}",
                                    if pull { "pull" } else { "keep" },
                                    if wrap { "wrap" } else { "nowrap" },
                                    if alt { "alt" } else { "primary" }
                                ),
                                setup: setup.into_bytes(),
                                to,
                                pull,
                            };
                            if seen.insert((run.setup.clone(), run.to, run.pull)) {
                                out.push(run);
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

/// The blank a wide scalar leaves at a right margin, narrowed past it: with pen attributes, a link or a prompt
/// mark it is empty, and with a background it is the reviewed difference (that run erases the wide scalar's row,
/// so only the blank's own row differs).
fn margin_blank_runs() -> Vec<Run> {
    let pens = [
        ("reverse", "\x1b[7m", ""),
        ("underline", "\x1b[4m", ""),
        ("link", "\x1b]8;;http://a/\x07", ""),
        ("prompt", "\x1b]133;A;redraw=0\x07", ""),
        ("background", "\x1b[41m", "\x1b[2K"),
    ];
    pens.iter()
        .map(|(name, pen, then)| Run {
            name: format!("resize:margin-blank:{name}"),
            setup: format!(
                "\x1b[?69h\x1b[1;5s\x1b[5G{pen}\u{4e16}\x1b[0m\x1b]8;;\x07\x1b[?69l{then}\x1b[1d\x1b[1G"
            )
            .into_bytes(),
            to: Size { rows: 6, cols: 4 },
            pull: true,
        })
        .collect()
}

/// A redraw: home, then every row rewritten from its first column.
fn redraw(size: Size) -> Vec<u8> {
    let mut s = String::from("\x1b[H\x1b[0m");
    for r in 1..=size.rows {
        let _ = write!(s, "\x1b[{r};1H\x1b[2K");
        for c in 0..size.cols.min(30) {
            s.push(char::from(
                b'a' + u8::try_from((u32::from(r) + u32::from(c)) % 26).unwrap_or(0),
            ));
        }
    }
    s.into_bytes()
}

/// What a matrix run found.
#[derive(Clone, Debug, Default)]
pub struct Tally {
    pub runs: usize,
    pub equal: usize,
    pub explained: usize,
    pub unexplained: usize,
    pub failures: Vec<String>,
}

impl Tally {
    /// One line of counts.
    pub fn summary(&self) -> String {
        format!(
            "{} runs: {} equal, {} explained, {} unexplained",
            self.runs, self.equal, self.explained, self.unexplained
        )
    }
}

/// Differences outside the history: a pulled or kept line is the engine's reviewed policy, and a
/// line of history is read the same way in the stream comparisons.
fn live_diffs(a: &mut OracleSubject, b: &mut EngineSubject) -> Vec<crate::diff::FieldDiff> {
    diff(&a.dump(Level::L1), &b.dump(Level::L1))
        .into_iter()
        .filter(|d| !d.path.starts_with("history") && !d.path.starts_with("probes"))
        .collect()
}

/// Runs the whole matrix. `invert_pull` flips the engine's history policy, which must make the
/// matrix fail: it proves the comparison can see the policy.
pub fn run_matrix(div: &mut DivergenceFile, invert_pull: bool) -> Tally {
    let mut t = Tally::default();
    for run in runs().into_iter().chain(margin_blank_runs()) {
        t.runs += 1;
        let cfg = SubjectConfig::default();
        let engine_cfg = SubjectConfig {
            resize_pull_history: run.pull != invert_pull,
            ..cfg.clone()
        };
        let mut oracle = OracleSubject::new(START, &cfg);
        let mut engine = EngineSubject::new(START, &engine_cfg);
        oracle.feed(&run.setup);
        engine.feed(&run.setup);
        let _ = oracle.resize(run.to);
        let _ = engine.resize(run.to);
        let after_resize = live_diffs(&mut oracle, &mut engine);
        let ctx = Context::after_resize(&run.setup, run.to);
        let redraw = redraw(run.to);
        oracle.feed(&redraw);
        engine.feed(&redraw);
        let after_redraw = live_diffs(&mut oracle, &mut engine);
        // With the policy off the oracle has no counterpart, so only the redrawn grid is compared.
        let mut checks = vec![(after_redraw, "after the redraw")];
        if run.pull {
            checks.insert(0, (after_resize, "after the resize"));
        }
        let mut verdict = Verdict::Equal;
        let mut bad: Option<(String, &str)> = None;
        for (diffs, when) in checks {
            match div.classify(&diffs, &ctx) {
                Verdict::Equal => {}
                Verdict::Unexplained => {
                    let text = diffs
                        .iter()
                        .take(6)
                        .map(|d| {
                            format!(
                                "  {} {}: oracle {} engine {}",
                                d.path, d.at, d.theirs, d.ours
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    bad = Some((text, when));
                    break;
                }
                v => verdict = v,
            }
        }
        match (bad, verdict) {
            (Some((text, when)), _) => {
                t.unexplained += 1;
                t.failures
                    .push(format!("UNEXPLAINED {} {when}\n{text}", run.name));
            }
            (None, Verdict::Equal) => t.equal += 1,
            (None, _) => t.explained += 1,
        }
    }
    t
}

/// The matrix with the product's policy, for the gate.
pub fn run(div: &mut DivergenceFile) -> Tally {
    run_matrix(div, false)
}
