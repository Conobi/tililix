//! Named-placeholder substitution for translated templates.
//!
//! The template is scanned once, left to right; argument values are copied
//! into the output and never scanned, so a value holding `{name}` or `{{`
//! stays literal text (a translated string can never re-expand user data).

use std::collections::BTreeSet;
use std::fmt::Write;
use std::sync::{Mutex, PoisonError};

/// Named placeholder values; each name appears at most once.
pub type Args<'a> = &'a [(&'a str, &'a dyn std::fmt::Display)];

/// A template/args mismatch: the output is still produced, verbatim where it applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Problem {
    /// `{name}` in the template, `name` not in the args (kept verbatim).
    MissingName(String),
    /// The same name twice in the args (the first value wins).
    DuplicateName(String),
}

/// `template` with each `{name}` replaced by its value's `Display` and `{{`/`}}`
/// unescaped; any other brace text (`{}`, `{0}`, `{n:>3}`, a lone `{` or `}`)
/// is kept verbatim. Unused args are ignored.
///
/// Debug builds panic on a name missing from `args` or given twice: both are
/// programming errors in Tililix's own text, which the `check.py` lint should
/// have caught. Release builds keep the text verbatim / the first value. Give
/// it trusted templates only: the `_f` lookups check a translation's
/// placeholders first ([`fill_translated`]).
pub fn fill(template: &str, args: Args) -> String {
    let (out, problem) = substitute(template, args);
    debug_assert!(problem.is_none(), "fill: {problem:?} in {template:?}");
    out
}

/// `translated` filled with `args`, unless its placeholders break the
/// translation validator's rule for `msgid` (and `msgid_plural`, for a plural
/// form): then `english`, the English text for the same count, filled
/// instead, in every build, with a warning logged once per msgid.
///
/// Translations are untrusted: a `.po` writing `{nom}` for `{name}` must
/// neither show a raw placeholder nor trip [`fill`]'s debug assertion inside
/// a GTK callback. The assertion still guards the English text.
pub(crate) fn fill_translated(
    translated: &str,
    english: &str,
    msgid: &str,
    msgid_plural: Option<&str>,
    args: Args,
) -> String {
    if translated != english && !placeholders_fit(translated, msgid, msgid_plural) {
        warn_once(msgid);
        return fill(english, args);
    }
    fill(translated, args)
}

/// The validator's rule: `form` uses only the msgids' names, and all of them,
/// except `n`, which a plural form may leave out ("one file").
fn placeholders_fit(form: &str, msgid: &str, msgid_plural: Option<&str>) -> bool {
    let allowed: BTreeSet<&str> = names(msgid)
        .into_iter()
        .chain(msgid_plural.map(names).unwrap_or_default())
        .collect();
    let used: BTreeSet<&str> = names(form).into_iter().collect();
    used.is_subset(&allowed)
        && allowed
            .iter()
            .all(|name| used.contains(name) || (msgid_plural.is_some() && *name == "n"))
}

/// The `{name}` placeholders of `template`, read as [`substitute`] reads them.
fn names(template: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        let tail = &rest[at..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            rest = &tail[2..];
        } else if let Some((name, len)) = placeholder(tail) {
            found.push(name);
            rest = &tail[len..];
        } else {
            rest = &tail[1..];
        }
    }
    found
}

/// Logs that `msgid`'s translation was replaced by English, the first time
/// only; true when it logged. The translation itself is never logged.
pub(crate) fn warn_once(msgid: &str) -> bool {
    static WARNED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let first = WARNED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(msgid.to_owned());
    if first {
        log::warn!(
            "i18n: the translation of {msgid:?} has other placeholders than the English text; \
             showing English"
        );
    }
    first
}

/// [`fill`] without the debug assertion, reporting the first problem met.
pub(crate) fn substitute(template: &str, args: Args) -> (String, Option<Problem>) {
    let mut problem = duplicate_name(args).map(Problem::DuplicateName);
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
            continue;
        }
        if let Some((name, len)) = placeholder(tail) {
            match value_of(args, name) {
                // Writing into a String only fails if `value`'s Display does;
                // its partial output is kept.
                Some(value) => {
                    let _ = write!(out, "{value}");
                }
                None => {
                    problem.get_or_insert_with(|| Problem::MissingName(name.to_owned()));
                    out.push_str(&tail[..len]);
                }
            }
            rest = &tail[len..];
            continue;
        }
        out.push_str(&tail[..1]);
        rest = &tail[1..];
    }
    out.push_str(rest);
    (out, problem)
}

/// The name and byte length of a `{name}` token at the start of `tail`.
fn placeholder(tail: &str) -> Option<(&str, usize)> {
    let body = tail.strip_prefix('{')?;
    let end = body.find('}')?;
    let name = &body[..end];
    is_name(name).then_some((name, end + 2))
}

/// `[A-Za-z_][A-Za-z0-9_]*`.
fn is_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// The first value named `name`.
fn value_of<'a>(args: Args<'a>, name: &str) -> Option<&'a dyn std::fmt::Display> {
    args.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
}

/// The first name that appears twice in `args`.
fn duplicate_name(args: Args) -> Option<String> {
    args.iter()
        .enumerate()
        .find(|(i, (name, _))| args[..*i].iter().any(|(earlier, _)| earlier == name))
        .map(|(_, (name, _))| (*name).to_owned())
}

/// `value` between FSI (U+2068) and PDI (U+2069): user data (a file, profile
/// or tab name) keeps its own direction inside right-to-left text. Callers
/// apply it only under an RTL default direction, so English output and
/// accessible names are unchanged in LTR.
///
/// The embeddings, overrides and isolates (U+202A–U+202E, U+2066–U+2069) are
/// dropped from `value` first: a PDI in it would end the isolation early, and
/// an unclosed override would reorder the translated text after it. Other
/// controls are the caller's to drop (`display_safe` in the GUI).
pub fn isolate(value: &str) -> String {
    let inner: String = value.chars().filter(|&c| !is_bidi_control(c)).collect();
    format!("\u{2068}{inner}\u{2069}")
}

/// An explicit bidi embedding, override or isolate character.
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests;
