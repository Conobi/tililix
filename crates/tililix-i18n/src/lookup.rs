//! Catalogue lookups in the `tililix` domain, and the extraction markers.
//!
//! Every function here returns the msgid (filled, for `_f`) when there is no
//! translation: no [`init`](crate::init), the `C` locale, no catalogue, an
//! untranslated or fuzzy entry, a msgid or context holding a NUL byte, or a
//! catalogue result that is not UTF-8; `_f` also when the translation's
//! placeholders differ from the msgid's. None of them panics in release
//! builds, nor on a bad translation in debug builds.

use crate::ffi;
use crate::fill::{fill, fill_translated, Args};

/// The gettext domain: catalogues are `<dir>/<lang>/LC_MESSAGES/tililix.mo`.
pub const DOMAIN: &str = "tililix";

/// Which rendering a shared message gets: the session language, or the msgid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    /// The session language (GUI widgets).
    Ui,
    /// The msgid itself, whatever the locale: logs, CLI output, D-Bus replies.
    English,
}

/// `msgid` in the session language.
pub fn gettext(msgid: &str) -> String {
    lookup(None, msgid)
}

/// `msgid` in the session language, from the entry with context `msgctxt` only.
///
/// Unlike gettext-rs's `pgettext`, an absent context entry gives the msgid,
/// never the context-less translation of the same msgid (glibc's answer is
/// compared by pointer with the key it was given).
pub fn pgettext(msgctxt: &str, msgid: &str) -> String {
    lookup(Some(msgctxt), msgid)
}

/// The form of `msgid`/`msgid_plural` the session language uses for `n`;
/// without a translation, English's rule (`n == 1` → `msgid`).
pub fn ngettext(msgid: &str, msgid_plural: &str, n: u32) -> String {
    lookup_plural(None, msgid, msgid_plural, n)
}

/// [`ngettext`] restricted to the entries with context `msgctxt`.
pub fn npgettext(msgctxt: &str, msgid: &str, msgid_plural: &str, n: u32) -> String {
    lookup_plural(Some(msgctxt), msgid, msgid_plural, n)
}

/// [`gettext`], then [`fill`] with `args`; the msgid instead of a translation
/// whose placeholders differ from the msgid's (a warning is logged once).
pub fn gettext_f(msgid: &str, args: Args) -> String {
    fill_translated(&gettext(msgid), msgid, msgid, None, args)
}

/// [`pgettext`], then [`fill`] with `args`; placeholders checked as in [`gettext_f`].
pub fn pgettext_f(msgctxt: &str, msgid: &str, args: Args) -> String {
    fill_translated(&pgettext(msgctxt, msgid), msgid, msgid, None, args)
}

/// [`ngettext`], then [`fill`] with `args`; `n` is not added to `args`. A form
/// using names the msgids lack, or leaving out one other than `{n}`, gives
/// English's form instead (a warning is logged once).
pub fn ngettext_f(msgid: &str, msgid_plural: &str, n: u32, args: Args) -> String {
    let english = english_form(msgid, msgid_plural, n);
    let form = ngettext(msgid, msgid_plural, n);
    fill_translated(&form, english, msgid, Some(msgid_plural), args)
}

/// [`npgettext`], then [`fill`] with `args`; `n` is not added to `args`;
/// placeholders checked as in [`ngettext_f`].
pub fn npgettext_f(msgctxt: &str, msgid: &str, msgid_plural: &str, n: u32, args: Args) -> String {
    let english = english_form(msgid, msgid_plural, n);
    let form = npgettext(msgctxt, msgid, msgid_plural, n);
    fill_translated(&form, english, msgid, Some(msgid_plural), args)
}

/// `msgid` translated for `Lang::Ui`; for `Lang::English` the msgid itself,
/// without any catalogue access (pure).
pub fn gettext_in(lang: Lang, msgid: &str) -> String {
    match lang {
        Lang::Ui => gettext(msgid),
        Lang::English => msgid.to_owned(),
    }
}

/// [`gettext_f`] for `Lang::Ui`; for `Lang::English` the msgid filled,
/// without any catalogue access (pure).
pub fn gettext_in_f(lang: Lang, msgid: &str, args: Args) -> String {
    match lang {
        Lang::Ui => gettext_f(msgid, args),
        Lang::English => fill(msgid, args),
    }
}

/// [`ngettext_f`] for `Lang::Ui`; for `Lang::English` English's rule
/// (`n == 1` → `msgid`) without any catalogue access (pure).
pub fn ngettext_in_f(lang: Lang, msgid: &str, msgid_plural: &str, n: u32, args: Args) -> String {
    match lang {
        Lang::Ui => ngettext_f(msgid, msgid_plural, n, args),
        Lang::English => fill(english_form(msgid, msgid_plural, n), args),
    }
}

/// Marks `msgid` for extraction where no lookup can run (a `const`, a table);
/// translate it at the use site with [`gettext`].
pub const fn gettext_noop(msgid: &'static str) -> &'static str {
    msgid
}

/// Marks a context/msgid pair for extraction; [`Msg::tr`] translates it.
pub const fn pgettext_noop(msgctxt: &'static str, msgid: &'static str) -> Msg {
    Msg {
        ctxt: msgctxt,
        id: msgid,
    }
}

/// A msgid with its context, marked by [`pgettext_noop`] and translated later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Msg {
    pub ctxt: &'static str,
    pub id: &'static str,
}

impl Msg {
    /// In the session language ([`pgettext`]).
    pub fn tr(self) -> String {
        pgettext(self.ctxt, self.id)
    }

    /// The msgid, for logs, the CLI and D-Bus.
    pub fn english(self) -> &'static str {
        self.id
    }
}

/// English's plural rule.
fn english_form<'a>(msgid: &'a str, msgid_plural: &'a str, n: u32) -> &'a str {
    if n == 1 {
        msgid
    } else {
        msgid_plural
    }
}

/// The catalogue key of a context entry: `ctxt EOT msgid`, as xgettext writes it.
fn context_key(msgctxt: &str, msgid: &str) -> String {
    format!("{msgctxt}\u{4}{msgid}")
}

/// The shared body of `gettext`/`pgettext`: the translation of `msgid` keyed
/// under `msgctxt` when given, else `msgid` itself. An empty msgid gives `""`
/// (and trips a debug assertion) rather than the catalogue header.
fn lookup(msgctxt: Option<&str>, msgid: &str) -> String {
    if msgid.is_empty() {
        // An empty msgid would return the catalogue's header.
        debug_assert!(false, "gettext called with an empty msgid");
        return String::new();
    }
    let key = match msgctxt {
        Some(ctxt) => context_key(ctxt, msgid),
        None => msgid.to_owned(),
    };
    ffi::translate(&key).unwrap_or_else(|| msgid.to_owned())
}

/// The shared body of `ngettext`/`npgettext`: the catalogue's form for `n`,
/// else English's rule on the msgids. Empty `msgid` handled as in [`lookup`].
fn lookup_plural(msgctxt: Option<&str>, msgid: &str, msgid_plural: &str, n: u32) -> String {
    if msgid.is_empty() {
        debug_assert!(false, "ngettext called with an empty msgid");
        return String::new();
    }
    let key = match msgctxt {
        Some(ctxt) => context_key(ctxt, msgid),
        None => msgid.to_owned(),
    };
    // No entry, a NUL byte or a non-UTF-8 form: English's rule on the msgids.
    ffi::translate_plural(&key, msgid_plural, n)
        .unwrap_or_else(|| english_form(msgid, msgid_plural, n).to_owned())
}

#[cfg(test)]
mod tests;
