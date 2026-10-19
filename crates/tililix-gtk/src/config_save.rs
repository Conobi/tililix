//! Why a save of `config.toml` failed, in words the user can act on.
//!
//! Every failure leaves the file as it was; the message says what is wrong
//! and where, without Rust debug output.

use tililix_i18n::{gettext_f, gettext_noop};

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

/// Title of the save failure toast. A msgid: `gettext` it where shown.
// Translators: [toast] Settings save failure notification › Title. A change made in Preferences could not be written to the config file. Max 50 chars.
pub(crate) const HEADLINE: &str = gettext_noop("Settings couldn't be saved");

impl SaveFailure {
    /// What went wrong and where, as a lowercase fragment: the banner shows
    /// it after the headline, the toast as its whole body. I/O errors are named by
    /// their kind (English, from Rust), which drops the OS error number the
    /// user cannot use.
    pub(crate) fn reason(&self) -> String {
        match self {
            Self::Read(e) => gettext_f(
                // Translators: [error] Preferences › Save failure banner; terminal window › Save failure toast. Follows “Settings couldn't be saved: ” in the banner, and is the whole body of the toast titled “Settings couldn't be saved”: a sentence fragment starting in lowercase. The existing config file could not be read, so nothing was saved; keep "config.toml" as written. {detail}: the kind of I/O error, in English, e.g. `permission denied`.
                "config.toml couldn't be read ({detail})",
                &[("detail", &e.kind())],
            ),
            Self::Edit(e) => e.plain_reason(),
            Self::CreateDir(e) => gettext_f(
                // Translators: [error] Preferences › Save failure banner; terminal window › Save failure toast. Follows “Settings couldn't be saved: ” in the banner, and is the whole body of the toast titled “Settings couldn't be saved”: a sentence fragment starting in lowercase. The folder that holds the config file could not be created. {detail}: the kind of I/O error, in English, e.g. `permission denied`.
                "the config folder couldn't be created ({detail})",
                &[("detail", &e.kind())],
            ),
            Self::Write(e) => gettext_f(
                // Translators: [error] Preferences › Save failure banner; terminal window › Save failure toast. Follows “Settings couldn't be saved: ” in the banner, and is the whole body of the toast titled “Settings couldn't be saved”: a sentence fragment starting in lowercase. The config file could not be written; keep "config.toml" as written. {detail}: the kind of I/O error, in English, e.g. `permission denied`.
                "config.toml couldn't be written ({detail})",
                &[("detail", &e.kind())],
            ),
        }
    }

    /// The one-line message of the Preferences banner: the headline and
    /// [`Self::reason`] as one sentence.
    pub(crate) fn message(&self) -> String {
        gettext_f(
            // Translators: [banner] Preferences › Save failure banner. A change could not be written to the config file. {reason}: what went wrong, e.g. `config.toml couldn't be written (permission denied)`.
            "Settings couldn't be saved: {reason}",
            &[("reason", &self.reason())],
        )
    }
}

impl std::fmt::Display for SaveFailure {
    /// The log line: the full error, for a bug report.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // i18n-ignore: log line only
            Self::Read(e) => write!(f, "failed to read the config file: {e}"),
            Self::Edit(e) => write!(f, "{e}"),
            // i18n-ignore: log line only
            Self::CreateDir(e) => write!(f, "failed to create the config directory: {e}"),
            // i18n-ignore: log line only
            Self::Write(e) => write!(f, "failed to write the config file: {e}"),
        }
    }
}

/// Symlink hops followed before giving up, as Linux's `MAXSYMLINKS`.
const MAX_SYMLINK_HOPS: usize = 40;

/// Replaces the file at `path` with `contents` so that a crash leaves either
/// the old file or the new one, never a truncated one: an empty config
/// loads as the defaults, and the next save would then erase every profile.
///
/// The new contents go to a temporary file in the same directory, are
/// synced, then renamed over the target. A symlink at `path` is followed
/// and the file it points to is replaced, so the link stays. The existing
/// file's permissions are kept; a new file gets the usual ones (umask).
pub(crate) fn write_atomically(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let target = resolve_symlinks(path)?;
    let dir = match target.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => std::path::Path::new("."),
    };
    let name = target.file_name().ok_or_else(|| {
        // i18n-ignore: I/O error text, logged only (the GUI names the error's kind)
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name to write")
    })?;
    let existing = match std::fs::metadata(&target) {
        Ok(meta) => Some(meta.permissions()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let mut temp_name = std::ffi::OsString::from(".");
    temp_name.push(name);
    temp_name.push(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let temp = dir.join(temp_name);

    let written = (|| {
        // Private until it has the final permissions.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if existing.is_some() { 0o600 } else { 0o666 })
            .open(&temp)?;
        file.write_all(contents.as_bytes())?;
        if let Some(permissions) = existing {
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        std::fs::rename(&temp, &target)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
        return written;
    }
    // Makes the rename itself durable. Best effort: the data is safe either
    // way, at worst the old file comes back after a power cut.
    if let Ok(dir) = std::fs::File::open(dir) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// `path` with every symlink at its end followed; a dangling link gives the
/// path it points to. Symlinked parent directories are left to the OS.
fn resolve_symlinks(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let mut current = path.to_path_buf();
    for _ in 0..MAX_SYMLINK_HOPS {
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let link = std::fs::read_link(&current)?;
                current = match current.parent() {
                    Some(parent) => parent.join(link),
                    None => link,
                };
            }
            Ok(_) => return Ok(current),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(current),
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        // i18n-ignore: I/O error text, logged only (the GUI names the error's kind)
        "too many levels of symbolic links",
    ))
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

    mod atomic_write {
        use super::super::write_atomically;
        use crate::event_sound::test_files::TempDir;
        use std::os::unix::fs::{symlink, PermissionsExt};

        fn files_in(dir: &std::path::Path) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .expect("read dir")
                .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }

        #[test]
        fn it_creates_then_replaces_the_file_and_leaves_no_temp_file() {
            let dir = TempDir::new();
            let path = dir.path().join("config.toml");
            write_atomically(&path, "a = 1\n").expect("create");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "a = 1\n");
            write_atomically(&path, "b = 2\n").expect("replace");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "b = 2\n");
            assert_eq!(files_in(dir.path()), ["config.toml"]);
        }

        #[test]
        fn it_keeps_the_permissions_of_the_existing_file() {
            let dir = TempDir::new();
            let path = dir.write("config.toml", b"old");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
            write_atomically(&path, "new").expect("write");
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o640);
        }

        #[test]
        fn a_symlink_stays_and_its_target_is_replaced() {
            let dir = TempDir::new();
            let real = dir.write("dotfiles/tililix.toml", b"old");
            std::fs::create_dir(dir.path().join("config")).unwrap();
            let link = dir.path().join("config/config.toml");
            symlink("../dotfiles/tililix.toml", &link).unwrap();
            write_atomically(&link, "new").expect("write");
            let meta = std::fs::symlink_metadata(&link).unwrap();
            assert!(meta.file_type().is_symlink(), "the link is kept");
            assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
            assert_eq!(files_in(&dir.path().join("dotfiles")), ["tililix.toml"]);
            assert_eq!(files_in(&dir.path().join("config")), ["config.toml"]);
        }

        #[test]
        fn a_dangling_symlink_gets_its_target_created() {
            let dir = TempDir::new();
            let link = dir.path().join("config.toml");
            symlink("real.toml", &link).unwrap();
            write_atomically(&link, "new").expect("write");
            assert!(std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink());
            assert_eq!(
                std::fs::read_to_string(dir.path().join("real.toml")).unwrap(),
                "new"
            );
        }

        #[test]
        fn a_symlink_loop_is_an_error_and_writes_nothing() {
            let dir = TempDir::new();
            let (a, b) = (dir.path().join("a"), dir.path().join("b"));
            symlink("b", &a).unwrap();
            symlink("a", &b).unwrap();
            assert!(write_atomically(&a, "x").is_err());
            assert_eq!(files_in(dir.path()), ["a", "b"]);
        }

        #[test]
        fn a_failed_rename_leaves_no_temp_file() {
            let dir = TempDir::new();
            // A directory in the way: the rename fails after the write.
            std::fs::create_dir(dir.path().join("config.toml")).unwrap();
            let err = write_atomically(&dir.path().join("config.toml"), "new");
            assert!(err.is_err());
            assert_eq!(files_in(dir.path()), ["config.toml"]);
        }
    }
}
