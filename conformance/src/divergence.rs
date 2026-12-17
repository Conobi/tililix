//! The reviewed list of intended differences between the oracle and the engine.

use serde::Deserialize;

use crate::diff::{covers, FieldDiff};
use crate::scanner::{scan, Kind, Seq};
use crate::types::Size;

/// Why a difference exists.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Class {
    Intended,
    OracleBug,
    Undefined,
    Todo,
}

#[derive(Clone, Debug, Deserialize)]
struct RawTrigger {
    seq: OneOrMany,
    #[serde(default)]
    when: Option<String>,
    #[serde(default)]
    after_seq: Vec<String>,
    /// The entry explains only the resize matrix: a stream that never resized has no such cause.
    #[serde(default)]
    resize: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Clone, Debug, Deserialize)]
struct RawEntry {
    id: String,
    class: Class,
    trigger: RawTrigger,
    fields: Vec<String>,
    after: String,
    #[serde(default)]
    theirs: Option<String>,
    #[serde(default)]
    ours: Option<String>,
    /// Field path to the exact text the oracle shows there; a difference elsewhere is not explained.
    #[serde(default)]
    theirs_is: std::collections::BTreeMap<String, String>,
    /// Field path to the exact text the engine shows there.
    #[serde(default)]
    ours_is: std::collections::BTreeMap<String, String>,
    authority: String,
    decided: String,
}

#[derive(Deserialize)]
struct RawFile {
    #[serde(default)]
    divergence: Vec<RawEntry>,
}

/// One parsed sequence pattern, e.g. `CSI ? Pm h`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pattern {
    kind: Kind,
    intro: u8,
    /// `None` is a wildcard, `Some(n)` must equal the parameter.
    params: Vec<Option<u32>>,
    inter: Vec<u8>,
    final_byte: u8,
    /// The pattern ends in `;` before its final: only a sequence whose last parameter is empty.
    trailing_empty: bool,
    /// The pattern has an `empty` token: only a sequence with an empty parameter at any position.
    empty: bool,
    /// The pattern has a `:` token: only a sequence with a colon sub-parameter group.
    colon: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Operand {
    Number(u64),
    Pn,
    Rows,
    Cols,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Gt,
    Ge,
    Lt,
    Le,
    Eq,
    Ne,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct When {
    left: Vec<Operand>,
    op: Op,
    right: Vec<Operand>,
}

/// What an entry does after it fires.
#[derive(Clone, Debug, PartialEq, Eq)]
enum After {
    Stop,
    Mask(Vec<String>),
}

/// A parsed entry.
#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub class: Class,
    pub fields: Vec<String>,
    pub theirs: Option<String>,
    pub ours: Option<String>,
    theirs_is: std::collections::BTreeMap<String, String>,
    ours_is: std::collections::BTreeMap<String, String>,
    pub authority: String,
    pub decided: String,
    patterns: Vec<Pattern>,
    when: Option<When>,
    after_seq: Vec<Pattern>,
    resize_only: bool,
    after: After,
    fired: bool,
}

/// What the runner knows about the stream so far: the sequences before the checkpoint and the size.
pub struct Context {
    seqs: Vec<Seq>,
    size: Size,
    resized: bool,
}

impl Context {
    /// Scans `prefix` (the bytes fed up to the checkpoint).
    pub fn new(prefix: &[u8], size: Size) -> Self {
        Self {
            seqs: scan(prefix).seqs,
            size,
            resized: false,
        }
    }

    /// As [`Context::new`], for a grid that was resized to `size` after `prefix`: the only context
    /// in which an entry marked `resize = true` applies.
    pub fn after_resize(prefix: &[u8], size: Size) -> Self {
        Self {
            resized: true,
            ..Self::new(prefix, size)
        }
    }
}

/// The classification of one checkpoint's differences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Equal,
    /// Explained by this entry; compare on.
    Explained(String),
    /// Explained by this entry, which also ends the stream.
    Truncated(String),
    Unexplained,
}

/// The parsed `divergences.toml`.
#[derive(Clone, Debug, Default)]
pub struct DivergenceFile {
    entries: Vec<Entry>,
}

fn parse_pattern(text: &str) -> Result<Pattern, String> {
    let mut tokens = text.split_whitespace();
    let kind = match tokens.next() {
        Some("CSI") => Kind::Csi,
        Some("ESC") => Kind::Esc,
        Some("OSC") => Kind::Osc,
        Some("DCS") => Kind::Dcs,
        Some("APC") => Kind::Apc,
        _ => {
            return Err(format!(
                "trigger {text:?}: the pattern starts with CSI, ESC, OSC, DCS or APC"
            ))
        }
    };
    let rest: Vec<&str> = tokens.collect();
    let mut p = Pattern {
        kind,
        intro: 0,
        params: Vec::new(),
        inter: Vec::new(),
        final_byte: 0,
        trailing_empty: false,
        empty: false,
        colon: false,
    };
    match kind {
        Kind::Osc | Kind::Dcs | Kind::Apc => {
            for t in rest {
                p.params.push(t.parse().ok());
            }
            return Ok(p);
        }
        Kind::Esc => {
            let last = rest
                .last()
                .ok_or_else(|| format!("trigger {text:?}: ESC needs a final"))?;
            let bytes = last.as_bytes();
            let (fin, inter) = bytes
                .split_last()
                .ok_or_else(|| format!("trigger {text:?}: empty final"))?;
            p.final_byte = *fin;
            p.inter = inter.to_vec();
            return Ok(p);
        }
        _ => {}
    }
    let (last, middle) = rest
        .split_last()
        .ok_or_else(|| format!("trigger {text:?}: CSI needs a final"))?;
    if last.len() != 1 {
        return Err(format!("trigger {text:?}: the final byte is one character"));
    }
    p.final_byte = last.as_bytes()[0];
    p.trailing_empty = middle.last() == Some(&";");
    p.colon = middle.contains(&":");
    p.empty = middle.contains(&"empty");
    for t in middle {
        match *t {
            "?" | ">" | "=" | "<" if p.params.is_empty() => p.intro = t.as_bytes()[0],
            ";" | ":" | "empty" => {}
            t if t.chars().all(|c| c.is_ascii_digit()) => p.params.push(Some(
                t.parse().map_err(|_| format!("bad number in {text:?}"))?,
            )),
            t if t.starts_with('P') && t[1..].chars().all(|c| c.is_ascii_alphabetic()) => {
                p.params.push(None)
            }
            t if t.len() == 1 && (0x20..=0x2f).contains(&t.as_bytes()[0]) => {
                p.inter.push(t.as_bytes()[0])
            }
            other => return Err(format!("trigger {text:?}: unknown token {other:?}")),
        }
    }
    Ok(p)
}

fn parse_operand(t: &str) -> Result<Operand, String> {
    match t.trim() {
        "Pn" => Ok(Operand::Pn),
        "rows" => Ok(Operand::Rows),
        "cols" => Ok(Operand::Cols),
        n => n
            .parse()
            .map(Operand::Number)
            .map_err(|_| format!("when: unknown operand {n:?}")),
    }
}

fn parse_product(text: &str) -> Result<Vec<Operand>, String> {
    text.split('*').map(parse_operand).collect()
}

fn parse_when(text: &str) -> Result<When, String> {
    for (token, op) in [
        (">=", Op::Ge),
        ("<=", Op::Le),
        ("==", Op::Eq),
        ("!=", Op::Ne),
        (">", Op::Gt),
        ("<", Op::Lt),
    ] {
        if let Some((l, r)) = text.split_once(token) {
            return Ok(When {
                left: parse_product(l)?,
                op,
                right: parse_product(r)?,
            });
        }
    }
    Err(format!(
        "when {text:?}: expected `<expr> <op> <expr>` with > >= < <= == !="
    ))
}

fn parse_after(text: &str, fields: &[String]) -> Result<After, String> {
    if text == "stop" {
        return Ok(After::Stop);
    }
    let inner = text
        .strip_prefix("mask(")
        .and_then(|t| t.strip_suffix(')'))
        .ok_or_else(|| format!("after {text:?}: expected `stop` or `mask(field, ...)`"))?;
    let mut masked: Vec<String> = inner
        .split(',')
        .map(|f| f.trim().to_owned())
        .filter(|f| !f.is_empty())
        .collect();
    check_fields(&masked)?;
    masked.extend(fields.iter().cloned());
    Ok(After::Mask(masked))
}

fn check_fields(fields: &[String]) -> Result<(), String> {
    if fields.is_empty() || fields.iter().any(|f| f.is_empty() || f == "*") {
        return Err("fields: a non-empty list of dump field paths, never `*`".to_owned());
    }
    Ok(())
}

impl DivergenceFile {
    /// Parses the file text.
    ///
    /// # Errors
    ///
    /// A message naming the entry when a class, trigger, `when`, `after` or `fields` is invalid, or
    /// when only one of `theirs` and `ours` is given.
    pub fn parse(text: &str) -> Result<Self, String> {
        let raw: RawFile = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut entries = Vec::new();
        for e in raw.divergence {
            let wrap = |m: String| format!("entry {}: {m}", e.id);
            check_fields(&e.fields).map_err(wrap)?;
            if e.theirs.is_some() != e.ours.is_some() {
                return Err(wrap("give theirs and ours together or neither".to_owned()));
            }
            let seqs = match &e.trigger.seq {
                OneOrMany::One(s) => vec![s.clone()],
                OneOrMany::Many(v) => v.clone(),
            };
            let patterns = seqs
                .iter()
                .map(|s| parse_pattern(s))
                .collect::<Result<Vec<_>, _>>()
                .map_err(wrap)?;
            let after_seq = e
                .trigger
                .after_seq
                .iter()
                .map(|s| parse_pattern(s))
                .collect::<Result<Vec<_>, _>>()
                .map_err(wrap)?;
            let when = e
                .trigger
                .when
                .as_deref()
                .map(parse_when)
                .transpose()
                .map_err(wrap)?;
            let after = parse_after(&e.after, &e.fields).map_err(wrap)?;
            entries.push(Entry {
                id: e.id.clone(),
                class: e.class,
                fields: e.fields.clone(),
                theirs: e.theirs.clone(),
                ours: e.ours.clone(),
                theirs_is: e.theirs_is.clone(),
                ours_is: e.ours_is.clone(),
                authority: e.authority.clone(),
                decided: e.decided.clone(),
                patterns,
                when,
                after_seq,
                resize_only: e.trigger.resize,
                after,
                fired: false,
            });
        }
        Ok(Self { entries })
    }

    /// The parsed entries.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Whether the entry `id` ends the stream when it fires.
    pub fn truncates(&self, id: &str) -> bool {
        self.entries
            .iter()
            .any(|e| e.id == id && e.after == After::Stop)
    }

    /// Entries that explained nothing so far.
    pub fn stale(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| !e.fired)
            .map(|e| e.id.clone())
            .collect()
    }

    /// Fired entries of class `todo`, which fail the switch gate.
    pub fn open_todos(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| e.fired && e.class == Class::Todo)
            .map(|e| e.id.clone())
            .collect()
    }

    /// Classifies one checkpoint's differences. An entry explains a difference when its trigger
    /// occurred in `ctx` and the difference's path is covered by its fields (or by its mask); all
    /// differences must be explained, else the result is `Unexplained`. Every entry that
    /// explained at least one difference is marked as fired.
    pub fn classify(&mut self, diffs: &[FieldDiff], ctx: &Context) -> Verdict {
        if diffs.is_empty() {
            return Verdict::Equal;
        }
        let triggered: Vec<bool> = self.entries.iter().map(|e| e.triggered(ctx)).collect();
        let mut used: Vec<usize> = Vec::new();
        for d in diffs {
            let found = self
                .entries
                .iter()
                .enumerate()
                .find(|(i, e)| triggered[*i] && e.explains(d));
            match found {
                Some((i, _)) => {
                    if !used.contains(&i) {
                        used.push(i);
                    }
                }
                None => return Verdict::Unexplained,
            }
        }
        for &i in &used {
            self.entries[i].fired = true;
        }
        let first = &self.entries[used[0]];
        let stop = used.iter().find(|&&i| self.entries[i].after == After::Stop);
        match stop {
            Some(&i) => Verdict::Truncated(self.entries[i].id.clone()),
            None => Verdict::Explained(first.id.clone()),
        }
    }
}

fn matches(p: &Pattern, s: &Seq) -> bool {
    if p.kind != s.kind {
        return false;
    }
    match p.kind {
        Kind::Csi => {
            p.intro == s.intro
                && (!p.trailing_empty || s.trailing_empty)
                && (!p.colon || s.colon)
                && (!p.empty || s.empty_param)
                && p.final_byte == s.final_byte
                && p.inter == s.inter
                && p.params
                    .iter()
                    .enumerate()
                    .all(|(i, want)| want.is_none_or(|n| s.params.get(i).copied() == Some(n)))
        }
        Kind::Esc => p.final_byte == s.final_byte && p.inter == s.inter,
        _ => {
            let lead: Option<u32> = std::str::from_utf8(&s.payload)
                .ok()
                .and_then(|t| t.split(|c: char| !c.is_ascii_digit()).next())
                .and_then(|n| n.parse().ok());
            p.params
                .first()
                .is_none_or(|want| want.is_none_or(|n| lead == Some(n)))
        }
    }
}

fn eval(operands: &[Operand], pn: u64, size: Size) -> u64 {
    operands
        .iter()
        .map(|o| match o {
            Operand::Number(n) => *n,
            Operand::Pn => pn,
            Operand::Rows => u64::from(size.rows),
            Operand::Cols => u64::from(size.cols),
        })
        .fold(1u64, u64::saturating_mul)
}

impl Entry {
    fn triggered(&self, ctx: &Context) -> bool {
        if self.resize_only && !ctx.resized {
            return false;
        }
        let mut hit = false;
        for (index, seq) in ctx.seqs.iter().enumerate() {
            if !self.patterns.iter().any(|p| matches(p, seq)) {
                continue;
            }
            if let Some(w) = &self.when {
                let pn = u64::from(seq.raw(0));
                let (l, r) = (eval(&w.left, pn, ctx.size), eval(&w.right, pn, ctx.size));
                let ok = match w.op {
                    Op::Gt => l > r,
                    Op::Ge => l >= r,
                    Op::Lt => l < r,
                    Op::Le => l <= r,
                    Op::Eq => l == r,
                    Op::Ne => l != r,
                };
                if !ok {
                    continue;
                }
            }
            if !self.after_seq.is_empty()
                && !ctx.seqs[..index]
                    .iter()
                    .any(|s| self.after_seq.iter().any(|p| matches(p, s)))
            {
                continue;
            }
            hit = true;
            break;
        }
        hit
    }

    /// Whether the entry is a `todo`, which fails the switch gate whether or not it fires.
    pub fn is_todo(&self) -> bool {
        self.class == Class::Todo
    }

    /// Whether the entry covers this difference: the field is listed, and where the entry states
    /// the oracle's or the engine's text for that field, the difference shows exactly that text.
    fn explains(&self, d: &FieldDiff) -> bool {
        let list = match &self.after {
            After::Stop => &self.fields,
            After::Mask(masked) => masked,
        };
        let states = |is: &std::collections::BTreeMap<String, String>, text: &str| {
            is.iter()
                .filter(|(field, _)| covers(field, &d.path))
                .all(|(_, want)| want == text)
        };
        list.iter().any(|f| covers(f, &d.path))
            && states(&self.theirs_is, &d.theirs)
            && states(&self.ours_is, &d.ours)
    }
}
