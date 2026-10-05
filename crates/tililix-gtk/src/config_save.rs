//! Why a save of `config.toml` failed, in words the user can act on.
//!
//! Every failure leaves the file as it was; the message says what is wrong
//! and where, without Rust debug output.

/// One failed save. The file on disk is untouched in every case.
#[derive(Debug)]
pub(crate) enum SaveFailure {
    /// The existing file could not be read, so nothing it holds can be kept.
    Read(std::io::Error),
    /// A writer refused to edit the file's contents.
    Edit(tililix_core::ConfigWriteError),
    /// The config directory could not be created.
    CreateDir(std::io::Error),
    Write(std::io::Error),
}

/// What every save failure message starts with.
pub(crate) const HEADLINE: &str = "Settings couldn't be saved";

impl SaveFailure {
    /// What went wrong and where, as one sentence. I/O errors are named by
    /// their kind, which drops the OS error number the user cannot use.
    pub(crate) fn reason(&self) -> String {
        match self {
            Self::Read(e) => format!("config.toml couldn't be read ({})", e.kind()),
            Self::Edit(e) => e.plain_reason(),
            Self::CreateDir(e) => {
                format!("the config folder couldn't be created ({})", e.kind())
            }
            Self::Write(e) => format!("config.toml couldn't be written ({})", e.kind()),
        }
    }

    /// The one-line message of the Preferences banner: [`HEADLINE`] and
    /// [`Self::reason`].
    pub(crate) fn message(&self) -> String {
        format!("{HEADLINE}: {}", self.reason())
    }
}

impl std::fmt::Display for SaveFailure {
    /// The log line: the full error, for a bug report.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(e) => write!(f, "failed to read the config file: {e}"),
            Self::Edit(e) => write!(f, "{e}"),
            Self::CreateDir(e) => write!(f, "failed to create the config directory: {e}"),
            Self::Write(e) => write!(f, "failed to write the config file: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SaveFailure;
    use std::io::{Error, ErrorKind};
    use tililix_core::ConfigWriteError;

    #[test]
    fn a_refused_edit_names_the_key() {
        let failure = SaveFailure::Edit(ConfigWriteError::NotATable(
            "profiles.\"my dev\".notifications.bell".into(),
        ));
        assert_eq!(
            failure.message(),
            "Settings couldn't be saved: config.toml has an unexpected value for \
             profiles.\"my dev\".notifications.bell (a table was expected)"
        );
    }

    #[test]
    fn an_io_error_is_named_by_its_kind_not_its_debug_output() {
        let denied = || Error::from_raw_os_error(13);
        assert_eq!(denied().kind(), ErrorKind::PermissionDenied);
        for (failure, expected) in [
            (
                SaveFailure::Read(denied()),
                "config.toml couldn't be read (permission denied)",
            ),
            (
                SaveFailure::CreateDir(denied()),
                "the config folder couldn't be created (permission denied)",
            ),
            (
                SaveFailure::Write(denied()),
                "config.toml couldn't be written (permission denied)",
            ),
        ] {
            let message = failure.message();
            assert_eq!(message, format!("Settings couldn't be saved: {expected}"));
            assert!(!message.contains("os error"), "{message}");
        }
    }
}
