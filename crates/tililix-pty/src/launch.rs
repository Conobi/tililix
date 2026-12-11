//! Programs resolved before `fork`.
//!
//! A [`Launch`] only exists for an executable that was found and a directory
//! that exists, so "command not found" and a bad directory are errors the
//! caller sees, never a pane that dies with status 127 and never a `chdir`
//! failure silently ignored in the child.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::PtyError;

/// Search path when the process has no `PATH`, as glibc's `execvp` assumes.
const DEFAULT_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

/// What a pane runs: an executable `program`, the `argv` it receives
/// (`argv[0]` included), and the directory it starts in.
///
/// Invariant: when built, `program` was an executable regular file and `cwd`
/// a directory. The filesystem can still change before the fork; the child
/// then reports the failure on the PTY (see `ffi::fork_pty_execve`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    program: PathBuf,
    argv: Vec<OsString>,
    cwd: PathBuf,
    login_shell: bool,
}

impl Launch {
    /// Runs `argv` verbatim in `cwd`. `argv[0]` is looked up like a shell
    /// would: containing a `/` it resolves against `cwd`, otherwise on this
    /// process's `PATH` (relative `PATH` entries are skipped).
    ///
    /// # Errors
    ///
    /// [`PtyError::BadCwd`] if `cwd` is not a directory; [`PtyError::CommandNotFound`]
    /// if `argv` is empty or `argv[0]` is not an executable file.
    pub fn command(argv: &[OsString], cwd: &Path) -> Result<Self, PtyError> {
        let path = std::env::var_os("PATH");
        Self::command_with_path(argv, cwd, path.as_deref())
    }

    /// [`Launch::command`] searching `search_path` (`None` meaning the default
    /// path) instead of this process's `PATH`: the host agent resolves against
    /// the environment its child will get.
    ///
    /// # Errors
    ///
    /// As [`Launch::command`].
    pub fn command_with_path(
        argv: &[OsString],
        cwd: &Path,
        search_path: Option<&OsStr>,
    ) -> Result<Self, PtyError> {
        check_dir(cwd)?;
        let name = argv
            .first()
            .ok_or_else(|| PtyError::CommandNotFound(OsString::new()))?;
        Ok(Self {
            program: resolve(name, cwd, search_path)?,
            argv: argv.to_vec(),
            cwd: cwd.to_path_buf(),
            login_shell: false,
        })
    }

    /// Runs `shell` as a login shell (`argv[0]` is `-` plus its file name) in `cwd`.
    ///
    /// # Errors
    ///
    /// As [`Launch::command`].
    pub fn login_shell(shell: &OsStr, cwd: &Path) -> Result<Self, PtyError> {
        let path = std::env::var_os("PATH");
        Self::login_shell_with_path(shell, cwd, path.as_deref())
    }

    /// [`Launch::login_shell`] searching `search_path`; see [`Launch::command_with_path`].
    ///
    /// # Errors
    ///
    /// As [`Launch::command`].
    pub fn login_shell_with_path(
        shell: &OsStr,
        cwd: &Path,
        search_path: Option<&OsStr>,
    ) -> Result<Self, PtyError> {
        check_dir(cwd)?;
        let program = resolve(shell, cwd, search_path)?;
        let mut argv0 = OsString::from("-");
        argv0.push(program.file_name().unwrap_or(shell));
        Ok(Self {
            program,
            argv: vec![argv0],
            cwd: cwd.to_path_buf(),
            login_shell: true,
        })
    }

    /// The resolved executable passed to `execve`.
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// The argument vector, `argv[0]` included, exactly as the child sees it.
    pub fn argv(&self) -> &[OsString] {
        &self.argv
    }

    /// The directory the child starts in.
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// The pane title to show until the child sets one: the file name of a
    /// command's `argv[0]` (`/usr/bin/btop` gives `btop`), as Ghostty does for
    /// `-e`. `None` for a login shell, which sets its own title. Control
    /// characters are dropped.
    pub fn title(&self) -> Option<String> {
        if self.login_shell {
            return None;
        }
        let argv0 = Path::new(self.argv.first()?);
        let name = argv0.file_name().unwrap_or(argv0.as_os_str());
        let title: String = name
            .to_string_lossy()
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        (!title.is_empty()).then_some(title)
    }
}

/// `$SHELL` when set and non-empty, else `/bin/sh`.
pub fn default_shell() -> OsString {
    std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| OsString::from("/bin/sh"))
}

/// Refuses a `cwd` that is not an existing directory.
fn check_dir(cwd: &Path) -> Result<(), PtyError> {
    if cwd.is_dir() {
        Ok(())
    } else {
        Err(PtyError::BadCwd(cwd.to_path_buf()))
    }
}

/// Finds `program`: against `cwd` if it contains a `/`, else on `PATH`.
fn resolve(program: &OsStr, cwd: &Path, search_path: Option<&OsStr>) -> Result<PathBuf, PtyError> {
    let not_found = || PtyError::CommandNotFound(program.to_os_string());
    if program.is_empty() {
        return Err(not_found());
    }
    if program.as_bytes().contains(&b'/') {
        let path = cwd.join(program);
        return if is_executable(&path) {
            Ok(path)
        } else {
            Err(not_found())
        };
    }
    let search = search_path.map_or_else(|| OsString::from(DEFAULT_PATH), OsStr::to_os_string);
    std::env::split_paths(&search)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(program))
        .find(|path| is_executable(path))
        .ok_or_else(not_found)
}

/// A regular file (after symlinks) with at least one execute bit.
pub(crate) fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_given_path_decides_where_a_bare_name_resolves() {
        let dir = std::env::temp_dir().join(format!("tililix-path-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let exe = dir.join("tililix-only-here");
        std::fs::write(&exe, "#!/bin/sh\n").expect("write");
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let path = std::ffi::OsString::from(dir.as_os_str());
        let found = Launch::command_with_path(
            &["tililix-only-here".into()],
            Path::new("/"),
            Some(path.as_os_str()),
        )
        .expect("found on the given path");
        let missing =
            Launch::command_with_path(&["tililix-only-here".into()], Path::new("/"), None);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(found.program(), exe);
        assert!(matches!(missing, Err(PtyError::CommandNotFound(_))));
    }

    #[test]
    fn a_login_shell_resolves_on_the_given_path_too() {
        let path = std::ffi::OsString::from("/bin");
        let launch =
            Launch::login_shell_with_path(OsStr::new("sh"), Path::new("/"), Some(path.as_os_str()))
                .expect("sh in /bin");
        assert_eq!(launch.program(), Path::new("/bin/sh"));
        assert_eq!(launch.argv().to_vec(), vec![OsString::from("-sh")]);
    }

    #[test]
    fn a_bare_name_resolves_on_path_and_keeps_argv_verbatim() {
        let launch =
            Launch::command(&["sh".into(), "-c".into()], Path::new("/")).expect("sh is on PATH");
        assert!(launch.program().is_absolute());
        assert!(launch.program().ends_with("sh"));
        assert_eq!(
            launch.argv().to_vec(),
            vec![OsString::from("sh"), OsString::from("-c")]
        );
    }

    #[test]
    fn a_name_with_a_slash_resolves_against_the_cwd() {
        let launch = Launch::command(&["bin/sh".into()], Path::new("/")).expect("/bin/sh exists");
        assert_eq!(launch.program(), Path::new("/bin/sh"));
    }

    #[test]
    fn an_unknown_command_fails_before_fork() {
        let err = Launch::command(&["tililix-no-such-command".into()], Path::new("/"))
            .expect_err("no such command");
        assert!(matches!(err, PtyError::CommandNotFound(ref c) if c == "tililix-no-such-command"));
    }

    #[test]
    fn a_missing_directory_is_refused() {
        let err = Launch::command(&["sh".into()], Path::new("/nonexistent/tililix"))
            .expect_err("bad cwd");
        assert!(matches!(err, PtyError::BadCwd(_)));
    }

    #[test]
    fn a_login_shell_gets_a_dash_prefixed_argv0() {
        let launch =
            Launch::login_shell(OsStr::new("/bin/sh"), Path::new("/")).expect("/bin/sh exists");
        assert_eq!(launch.argv().to_vec(), vec![OsString::from("-sh")]);
    }

    #[test]
    fn a_command_is_titled_after_its_argv0_file_name() {
        let launch = Launch::command(&["/bin/sh".into(), "-c".into()], Path::new("/"))
            .expect("/bin/sh exists");
        assert_eq!(launch.title().as_deref(), Some("sh"));
    }

    #[test]
    fn a_login_shell_has_no_title() {
        let launch =
            Launch::login_shell(OsStr::new("/bin/sh"), Path::new("/")).expect("/bin/sh exists");
        assert_eq!(launch.title(), None);
    }

    #[test]
    fn a_title_drops_control_characters() {
        let dir = std::env::temp_dir().join(format!("tililix-title-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let exe = dir.join("evil\x1b]0;x\x07name");
        std::fs::write(&exe, "#!/bin/sh\n").expect("write script");
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let launch = Launch::command(&[exe.clone().into_os_string()], &dir).expect("exe exists");
        let title = launch.title();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(title.as_deref(), Some("evil]0;xname"));
    }
}
