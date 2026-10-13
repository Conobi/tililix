//! What a pane's child runs, resolved before its terminal widget exists.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use tililix_core::cli::request::{check_argv, CliError};
use tililix_core::cli::SpawnOpts;
use tililix_core::{Config, Profile};
use tililix_pty::{Launch, PtyError};

/// This process's working directory, or `/` if it was deleted.
pub(crate) fn process_cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

/// The profile's shell, or `$SHELL`/`/bin/sh` when the profile leaves it empty.
pub(crate) fn shell_of(profile: &Profile) -> OsString {
    match profile.shell.as_str() {
        "" => tililix_pty::default_shell(),
        shell => OsString::from(shell),
    }
}

/// The login shell for a pane opened from the UI: the profile's shell, in
/// `inherited` (the directory of the pane it was opened from), else the
/// profile's directory, else this process's cwd, else `/`.
///
/// Never fails, because a pane opened from the UI must get a shell. A missing
/// directory only moves the pane to the next one in that order; only a shell
/// that cannot be found is replaced, by `/bin/sh`.
pub(crate) fn for_profile(profile: &Profile, inherited: Option<&Path>) -> Launch {
    let profile_dir =
        (!profile.working_directory.is_empty()).then(|| Path::new(&profile.working_directory));
    let process_cwd = std::env::current_dir().ok();
    let cwd = tililix_core::spawn_dir::resolve(
        None,
        inherited,
        profile_dir,
        process_cwd.as_deref(),
        Path::is_dir,
    );
    let sh = OsStr::new("/bin/sh");
    Launch::login_shell(&shell_of(profile), &cwd)
        .or_else(|e| {
            log::warn!("pane shell: {e}; falling back to /bin/sh");
            Launch::login_shell(sh, &cwd)
        })
        .or_else(|_| Launch::login_shell(sh, Path::new("/")))
        .expect("/bin/sh in / is always launchable")
}

/// Resolves a CLI request's program and directory before anything is created.
///
/// Directory: `opts.cwd` > the profile's `working_directory` > `caller_cwd` >
/// this process's cwd; it must be absolute and exist. Unlike [`for_profile`],
/// nothing falls back: a bad request is an error for the caller.
///
/// # Errors
///
/// `BadCwd`, `CommandNotFound`, `InvalidArgs` (argv limits).
pub(crate) fn for_request(
    config: &Config,
    profile: Option<&str>,
    opts: &SpawnOpts,
    caller_cwd: Option<&Path>,
) -> Result<Launch, CliError> {
    let (p, _) = tililix_core::resolve_profile(profile, &config.default_profile, &config.profiles);
    let cwd = opts
        .cwd
        .clone()
        .or_else(|| (!p.working_directory.is_empty()).then(|| PathBuf::from(&p.working_directory)))
        .or_else(|| caller_cwd.map(Path::to_path_buf))
        .unwrap_or_else(process_cwd);
    if !cwd.is_absolute() {
        return Err(CliError::BadCwd(cwd));
    }
    let launch = match &opts.argv {
        Some(argv) => {
            check_argv(argv)?;
            Launch::command(argv, &cwd)
        }
        None => Launch::login_shell(&shell_of(p), &cwd),
    };
    launch.map_err(|e| match e {
        PtyError::BadCwd(dir) => CliError::BadCwd(dir),
        PtyError::CommandNotFound(cmd) => CliError::CommandNotFound(cmd),
        other => CliError::Refused(other.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_profile_shell_falls_back_to_bin_sh() {
        let profile = Profile {
            shell: "tililix-no-such-shell".into(),
            ..Profile::default()
        };
        assert_eq!(for_profile(&profile, None).program(), Path::new("/bin/sh"));
    }

    #[test]
    fn the_source_panes_directory_beats_the_profiles() {
        let profile = Profile {
            shell: "/bin/sh".into(),
            working_directory: "/tmp".into(),
            ..Profile::default()
        };
        let launch = for_profile(&profile, Some(Path::new("/")));
        assert_eq!(launch.cwd(), Path::new("/"));
    }

    /// `/usr/bin/env` stands in for a user's shell, distinguishable from the
    /// `/bin/sh` fallback.
    #[test]
    fn a_missing_directory_never_costs_the_profile_shell() {
        let profile = |dir: &str| Profile {
            shell: "/usr/bin/env".into(),
            working_directory: dir.into(),
            ..Profile::default()
        };
        for inherited in ["/nonexistent/tililix-gone", "relative/dir"] {
            let launch = for_profile(&profile("/tmp"), Some(Path::new(inherited)));
            assert_eq!(launch.cwd(), Path::new("/tmp"), "{inherited}");
            assert_eq!(launch.program(), Path::new("/usr/bin/env"), "{inherited}");
        }
        let launch = for_profile(&profile("/nonexistent/tililix-gone"), None);
        assert!(launch.cwd().is_dir());
        assert_eq!(launch.program(), Path::new("/usr/bin/env"));
    }

    #[test]
    fn the_profile_shell_runs_as_a_login_shell_in_the_profile_directory() {
        let profile = Profile {
            shell: "/bin/sh".into(),
            working_directory: "/tmp".into(),
            ..Profile::default()
        };
        let launch = for_profile(&profile, None);
        assert_eq!(launch.cwd(), Path::new("/tmp"));
        assert_eq!(launch.argv().to_vec(), vec![OsString::from("-sh")]);
    }

    fn request(argv: Option<&[&str]>, cwd: Option<&str>) -> SpawnOpts {
        SpawnOpts {
            argv: argv.map(|a| a.iter().map(OsString::from).collect()),
            cwd: cwd.map(PathBuf::from),
            ..SpawnOpts::default()
        }
    }

    #[test]
    fn cli_cwd_beats_the_callers_directory() {
        let launch = for_request(
            &Config::default(),
            Some("default"),
            &request(None, Some("/tmp")),
            Some(Path::new("/")),
        )
        .expect("valid");
        assert_eq!(launch.cwd(), Path::new("/tmp"));
        let launch = for_request(
            &Config::default(),
            Some("default"),
            &request(None, None),
            Some(Path::new("/")),
        )
        .expect("valid");
        assert_eq!(launch.cwd(), Path::new("/"));
    }

    #[test]
    fn cli_requests_fail_instead_of_falling_back() {
        let relative = for_request(
            &Config::default(),
            Some("default"),
            &request(None, Some("tmp")),
            None,
        );
        assert!(matches!(relative, Err(CliError::BadCwd(_))));
        let missing = for_request(
            &Config::default(),
            Some("default"),
            &request(None, Some("/nonexistent/x")),
            None,
        );
        assert!(matches!(missing, Err(CliError::BadCwd(_))));
        let unknown = for_request(
            &Config::default(),
            Some("default"),
            &request(Some(&["tililix-no-such"]), Some("/")),
            None,
        );
        assert!(matches!(unknown, Err(CliError::CommandNotFound(_))));
    }
}
