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
    /// The bound catalogue dir; `None`: no candidate held a `tililix.mo` (English).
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

/// Sets the locale from the environment and binds the catalogue dir found
/// among `<exe dir>/../share/locale`, the build prefix and `dev` (the
/// binary's build-time `$OUT_DIR/locale`, `TILILIX_DEV_LOCALEDIR`).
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
        let catalog_dir = find_catalog_dir(candidates);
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

/// The first candidate holding some `<lang>/LC_MESSAGES/tililix.mo`: one
/// `read_dir` per candidate, one `stat` per entry, stopping at the first hit.
fn find_catalog_dir(candidates: &[PathBuf]) -> Option<PathBuf> {
    let catalogue = format!("{DOMAIN}.mo");
    candidates
        .iter()
        .find(|dir| {
            std::fs::read_dir(dir).is_ok_and(|entries| {
                entries
                    .flatten()
                    .any(|entry| entry.path().join("LC_MESSAGES").join(&catalogue).is_file())
            })
        })
        .cloned()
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
