//! Instance-side validation of CLI requests, and the typed errors they fail with.
//!
//! Requests arrive over D-Bus from any same-user peer, not only from our own
//! client, so every limit here is enforced by the instance.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use super::FocusDir;

/// Most entries a program argv may have.
pub const MAX_ARGV_ENTRIES: usize = 4096;
/// Most bytes a program argv may hold in total.
pub const MAX_ARGV_BYTES: usize = 128 * 1024;
/// Prefix of every error name `Cli1` returns. A protocol name: it does not
/// follow `TILILIX_APP_ID`.
pub const ERROR_PREFIX: &str = concat!(crate::app_id!(), ".Error.");

/// Why a request failed. `Display` is the text the client prints after `error: `.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CliError {
    #[error("no pane {0}")]
    NoSuchPane(u32),
    #[error("no profile named '{0}'")]
    NoSuchProfile(String),
    #[error("no tab {0} in this window")]
    NoSuchTab(u32),
    #[error("no pane {} {pane}", .dir.phrase())]
    NoNeighbour { pane: u32, dir: FocusDir },
    #[error("not a directory: {}", .0.display())]
    BadCwd(PathBuf),
    #[error("command not found: {}", .0.to_string_lossy())]
    CommandNotFound(OsString),
    /// A confirmation the user declined (none exists yet).
    #[error("cancelled")]
    Cancelled,
    /// The model refused the operation; carries its reason.
    #[error("{0}")]
    Refused(String),
    #[error("invalid arguments: {0}")]
    InvalidArgs(String),
}

impl CliError {
    /// The D-Bus error name, [`ERROR_PREFIX`] followed by the variant name.
    pub fn dbus_name(&self) -> String {
        let variant = match self {
            CliError::NoSuchPane(_) => "NoSuchPane",
            CliError::NoSuchProfile(_) => "NoSuchProfile",
            CliError::NoSuchTab(_) => "NoSuchTab",
            CliError::NoNeighbour { .. } => "NoNeighbour",
            CliError::BadCwd(_) => "BadCwd",
            CliError::CommandNotFound(_) => "CommandNotFound",
            CliError::Cancelled => "Cancelled",
            CliError::Refused(_) => "Refused",
            CliError::InvalidArgs(_) => "InvalidArgs",
        };
        format!("{ERROR_PREFIX}{variant}")
    }
}

/// Checks a program argv: non-empty, at most [`MAX_ARGV_ENTRIES`] entries and
/// [`MAX_ARGV_BYTES`] bytes, no NUL byte (C strings would truncate it silently).
pub fn check_argv(argv: &[OsString]) -> Result<(), CliError> {
    let invalid = |why: &str| Err(CliError::InvalidArgs(why.to_owned()));
    if argv.is_empty() {
        return invalid("argv is empty");
    }
    if argv.len() > MAX_ARGV_ENTRIES {
        return invalid("argv has more than 4096 entries");
    }
    if argv.iter().map(|a| a.len()).sum::<usize>() > MAX_ARGV_BYTES {
        return invalid("argv is larger than 128 KiB");
    }
    if argv.iter().any(|a| a.as_bytes().contains(&0)) {
        return invalid("argv contains a NUL byte");
    }
    Ok(())
}

/// The tab at 1-based position `n` of a window's tabs, in strip order.
pub fn tab_at<T: Copy>(tabs: &[T], n: u32) -> Result<T, CliError> {
    let index = usize::try_from(n)
        .ok()
        .and_then(|n| n.checked_sub(1))
        .ok_or_else(|| CliError::InvalidArgs("tab numbers start at 1".into()))?;
    tabs.get(index).copied().ok_or(CliError::NoSuchTab(n))
}

/// A caller's tab title under [`crate::tab::check_title`]'s rules; `None`
/// (blank) clears the title.
pub fn checked_title(title: &str) -> Result<Option<String>, CliError> {
    crate::tab::check_title(title).map_err(|e| CliError::InvalidArgs(e.to_string()))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::FocusDir;

    #[test]
    fn messages_and_dbus_names() {
        let e = CliError::NoNeighbour {
            pane: 7,
            dir: FocusDir::Left,
        };
        assert_eq!(e.to_string(), "no pane to the left of 7");
        assert_eq!(e.dbus_name(), "bi.cono.tililix.Tililix.Error.NoNeighbour");
        assert_eq!(CliError::NoSuchPane(7).to_string(), "no pane 7");
        assert_eq!(
            CliError::NoSuchProfile("X".into()).to_string(),
            "no profile named 'X'"
        );
    }

    #[test]
    fn tabs_are_counted_from_one() {
        let tabs = ['a', 'b'];
        assert_eq!(tab_at(&tabs, 1), Ok('a'));
        assert_eq!(tab_at(&tabs, 2), Ok('b'));
        assert_eq!(tab_at(&tabs, 3), Err(CliError::NoSuchTab(3)));
        assert!(matches!(tab_at(&tabs, 0), Err(CliError::InvalidArgs(_))));
        assert_eq!(
            CliError::NoSuchTab(9).to_string(),
            "no tab 9 in this window"
        );
        assert_eq!(
            CliError::NoSuchTab(9).dbus_name(),
            "bi.cono.tililix.Tililix.Error.NoSuchTab"
        );
    }

    #[test]
    fn argv_limits() {
        assert!(check_argv(&["vim".into()]).is_ok());
        assert!(check_argv(&[]).is_err());
        assert!(check_argv(&vec![OsString::from("a"); MAX_ARGV_ENTRIES + 1]).is_err());
        assert!(check_argv(&[OsString::from("x".repeat(MAX_ARGV_BYTES + 1))]).is_err());
        assert!(check_argv(&["a\0b".into()]).is_err());
    }

    #[test]
    fn titles_follow_the_tab_title_rules() {
        assert_eq!(checked_title(" logs "), Ok(Some("logs".into())));
        assert_eq!(checked_title("  "), Ok(None));
        assert_eq!(
            checked_title("lo\x1bgs"),
            Err(CliError::InvalidArgs(
                "the title contains control characters".into()
            ))
        );
    }
}
