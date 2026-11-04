//! Process locale setup and catalogue binding, done once by the GUI's `launch`.
//!
//! The environment is never written: `setlocale` only reads it, so child
//! shells inherit `LANG`, `LC_*` and `LANGUAGE` exactly as the user set them.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::ffi;
use crate::lookup::DOMAIN;

/// The build-time install prefix's locale dir (`TILILIX_LOCALEDIR`, absolute).
const PREFIX_LOCALEDIR: &str = match option_env!("TILILIX_LOCALEDIR") {
    Some(dir) => dir,
    None => "/usr/share/locale",
};
const _: () = assert!(
    matches!(PREFIX_LOCALEDIR.as_bytes().first(), Some(b'/')),
    "TILILIX_LOCALEDIR must be an absolute path"
);

static REPORT: OnceLock<InitReport> = OnceLock::new();

/// What [`init_with`] did; logged once by the GUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitReport {
    pub locale: LocaleOutcome,
    /// The bound catalogue dir: the first candidate with the session's
    /// language, else the first with any `tililix.mo`; `None`: no candidate
    /// held one (English).
    pub catalog_dir: Option<PathBuf>,
    /// Why binding `catalog_dir` failed, if it did (lookups then return msgids).
    pub bind_error: Option<String>,
}

/// How far `setlocale` got with the environment's locale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocaleOutcome {
    /// `setlocale(LC_ALL, "")` succeeded.
    Set,
    /// `LC_ALL` failed; these categories also failed alone and stay `C`.
    Partial { failed: Vec<&'static str> },
    /// Every category failed: `C` locale, English text.
    Failed,
    /// Another thread existed (or `/proc/self/status` was unreadable:
    /// `threads: None`), so `setlocale` was not called; GTK sets the locale later.
    Refused { threads: Option<u32> },
}

impl InitReport {
    /// One English line for the log when the locale or the binding went wrong.
    pub fn warning(&self) -> Option<String> {
        let locale = match &self.locale {
            LocaleOutcome::Set => None,
            LocaleOutcome::Partial { failed } => Some(format!(
                "locale categories {} are not available, they stay \"C\"",
                failed.join(", ")
            )),
            LocaleOutcome::Failed => Some(
                "the locale from the environment is not available, using \"C\" (English)"
                    .to_owned(),
            ),
            LocaleOutcome::Refused { threads: Some(n) } => Some(format!(
                "locale not set before GTK: {n} threads were already running"
            )),
            LocaleOutcome::Refused { threads: None } => Some(
                "locale not set before GTK: /proc/self/status gives no thread count".to_owned(),
            ),
        };
        let bind = self
            .bind_error
            .as_ref()
            .map(|e| format!("translations disabled: {e}"));
        match (locale, bind) {
            (None, None) => None,
            (Some(one), None) | (None, Some(one)) => Some(format!("i18n: {one}")),
            (Some(l), Some(b)) => Some(format!("i18n: {l}; {b}")),
        }
    }
}

/// Sets the locale from the environment and binds the catalogue dir chosen
/// for the session's language among `<exe dir>/../share/locale`, the build
/// prefix and `dev` (a debug build's `$OUT_DIR/locale`; release builds pass
/// `None`, see [`default_candidates`]).
///
/// Must run while the process has a single thread: first thing in `launch`.
/// Later calls return the first report.
pub fn init(dev: Option<&Path>) -> &'static InitReport {
    let exe = std::env::current_exe().ok();
    init_with(&default_candidates(exe.as_deref(), dev))
}

/// [`init`] with explicit candidate dirs, tried in order. Tests only.
#[doc(hidden)]
pub fn init_with(candidates: &[PathBuf]) -> &'static InitReport {
    REPORT.get_or_init(|| {
        let locale = ffi::set_locale_from_env();
        let languages = message_languages(|name| std::env::var(name).ok());
        let catalog_dir = find_catalog_dir(candidates, &languages);
        let bind_error = catalog_dir
            .as_deref()
            .and_then(|dir| ffi::bind_domain(dir).err());
        InitReport {
            locale,
            catalog_dir,
            bind_error,
        }
    })
}

/// `<exe dir>/../share/locale`, the build-time prefix, then `dev`. Pure.
///
/// The first is the relocatable install (`<prefix>/bin/tililix` next to
/// `<prefix>/share/locale`): it trusts the install location, as whoever can
/// write there can replace the binary too. `dev` is a path baked in at build
/// time, which on another machine may name a directory anyone can create:
/// only debug builds pass it.
pub fn default_candidates(exe: Option<&Path>, dev: Option<&Path>) -> Vec<PathBuf> {
    let installed = exe
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(|prefix| prefix.join("share/locale"));
    installed
        .into_iter()
        .chain([PathBuf::from(PREFIX_LOCALEDIR)])
        .chain(dev.map(Path::to_path_buf))
        .collect()
}

/// The dir to bind for `languages` (in gettext's order): for the first
/// language some candidate has a catalogue for, the first such candidate, so
/// a partial install early in the list never shadows a complete one. When no
/// candidate has any of them (or the locale is `C`), the first candidate
/// holding any `tililix.mo`: the text is English either way, and a broken
/// install still shows up as a bind error.
fn find_catalog_dir(candidates: &[PathBuf], languages: &[String]) -> Option<PathBuf> {
    let catalogue = format!("{DOMAIN}.mo");
    let holds = |lang_dir: &Path| lang_dir.join("LC_MESSAGES").join(&catalogue).is_file();
    let for_language = languages.iter().find_map(|language| {
        let variants = language_dirs(language);
        candidates
            .iter()
            .find(|dir| variants.iter().any(|lang| holds(&dir.join(lang))))
    });
    let any = || {
        candidates.iter().find(|dir| {
            std::fs::read_dir(dir)
                .is_ok_and(|entries| entries.flatten().any(|entry| holds(&entry.path())))
        })
    };
    for_language.or_else(any).cloned()
}

/// The languages gettext tries for messages, in order, read through `var` as
/// glibc reads the environment: none in the `C`/`POSIX` locale (which ignores
/// `LANGUAGE`), else `LANGUAGE`'s `:`-list, else the first non-empty of
/// `LC_ALL`, `LC_MESSAGES` and `LANG`.
pub(crate) fn message_languages(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let set = |name: &str| var(name).filter(|value| !value.is_empty());
    let Some(locale) = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(set) else {
        return Vec::new();
    };
    if locale == "C" || locale == "POSIX" || locale.starts_with("C.") {
        return Vec::new();
    }
    match set("LANGUAGE") {
        Some(list) => list
            .split(':')
            .filter(|entry| !entry.is_empty())
            .map(str::to_owned)
            .collect(),
        None => vec![locale],
    }
}

/// The catalogue subdirectories glibc tries for `language`
/// (`ll[_CC][.codeset][@modifier]`), most specific first, the codeset also
/// normalised (`UTF-8` → `utf8`). None for a name holding `/` or without a
/// language (`..`): it comes from the environment and must not become a path.
pub(crate) fn language_dirs(language: &str) -> Vec<String> {
    let (rest, modifier) = split_off(language, '@');
    let (rest, codeset) = split_off(rest, '.');
    let (lang, territory) = split_off(rest, '_');
    if lang.is_empty() || language.contains('/') {
        return Vec::new();
    }
    let codesets = [
        codeset.map(str::to_owned),
        codeset.map(normalised_codeset),
        None,
    ];
    let mut dirs: Vec<String> = Vec::new();
    for modifier in [modifier, None] {
        for territory in [territory, None] {
            for codeset in &codesets {
                let mut dir = lang.to_owned();
                if let Some(territory) = territory {
                    dir.push('_');
                    dir.push_str(territory);
                }
                if let Some(codeset) = codeset {
                    dir.push('.');
                    dir.push_str(codeset);
                }
                if let Some(modifier) = modifier {
                    dir.push('@');
                    dir.push_str(modifier);
                }
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
    }
    dirs
}

/// `text` before the first `separator`, and what follows it unless empty.
fn split_off(text: &str, separator: char) -> (&str, Option<&str>) {
    match text.split_once(separator) {
        Some((before, after)) => (before, Some(after).filter(|part| !part.is_empty())),
        None => (text, None),
    }
}

/// glibc's `_nl_normalize_codeset`: letters and digits only, lowercase, with
/// `iso` before an all-digit name.
fn normalised_codeset(codeset: &str) -> String {
    let kept: String = codeset
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if !kept.is_empty() && kept.chars().all(|c| c.is_ascii_digit()) {
        format!("iso{kept}")
    } else {
        kept
    }
}

/// The `Threads:` count of a `/proc/<pid>/status` text.
pub(crate) fn parse_threads(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|line| line.strip_prefix("Threads:"))
        .and_then(|count| count.trim().parse().ok())
}

/// This process's thread count; `None` when `/proc` cannot tell.
pub(crate) fn thread_count() -> Option<u32> {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .as_deref()
        .and_then(parse_threads)
}

#[cfg(test)]
mod tests;
