//! Named-placeholder substitution for translated templates.
//!
//! The template is scanned once, left to right; argument values are copied
//! into the output and never scanned, so a value holding `{name}` or `{{`
//! stays literal text (a translated string can never re-expand user data).

use std::fmt::Write;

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
/// programming errors the `check.py` lint and the translation validator
/// should have caught. Release builds keep the text verbatim / the first value.
pub fn fill(template: &str, args: Args) -> String {
    let (out, problem) = substitute(template, args);
    debug_assert!(problem.is_none(), "fill: {problem:?} in {template:?}");
    out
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
