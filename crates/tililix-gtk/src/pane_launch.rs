//! What a pane's child runs, resolved before its terminal widget exists.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use tililix_core::cli::request::{check_argv, CliError};
use tililix_core::cli::SpawnOpts;
use tililix_core::{Config, Profile};
use tililix_pty::wire::{LaunchKind, LaunchSpec};
use tililix_pty::{Launch, PaneLaunch, PtyError};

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
pub(crate) fn local_for_profile(profile: &Profile, inherited: Option<&Path>) -> Launch {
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
/// this process's cwd; it must be absolute and exist. Unlike [`local_for_profile`],
/// nothing falls back: a bad request is an error for the caller.
///
/// # Errors
///
/// `BadCwd`, `CommandNotFound`, `InvalidArgs` (argv limits).
pub(crate) fn local_for_request(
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

/// The launch of a pane opened from the UI: a validated local one, or, when
/// panes run on the host agent, a spec the agent resolves on the host. Never
/// fails (see [`local_for_profile`]).
pub(crate) fn for_profile(profile: &Profile, inherited: Option<&Path>) -> PaneLaunch {
    match crate::host_mode::select() {
        Some(_) => PaneLaunch::Agent(agent_spec_for_profile(profile, inherited)),
        None => PaneLaunch::Local(local_for_profile(profile, inherited)),
    }
}

/// The agent-side equivalent of [`local_for_profile`]: nothing is checked here
/// (the sandbox cannot see host paths); the agent applies the same fallbacks.
/// Candidate directories, in order: the source pane's, the profile's.
pub(crate) fn agent_spec_for_profile(profile: &Profile, inherited: Option<&Path>) -> LaunchSpec {
    let cwds = inherited
        .map(Path::as_os_str)
        .into_iter()
        .chain(
            (!profile.working_directory.is_empty()).then(|| OsStr::new(&profile.working_directory)),
        )
        .map(OsStr::to_os_string)
        .collect();
    LaunchSpec {
        kind: LaunchKind::Shell {
            shell: (!profile.shell.is_empty()).then(|| OsString::from(&profile.shell)),
        },
        cwds,
        strict: false,
    }
}

/// A CLI request's launch. On the agent the directory and program are checked
/// on the host with two short round trips (500 ms each; a timeout lets the
/// request through unchecked), because the request answers a D-Bus call that
/// must report `BadCwd` / `CommandNotFound` synchronously.
///
/// # Errors
///
/// As [`local_for_request`].
pub(crate) fn for_request(
    config: &Config,
    profile: Option<&str>,
    opts: &SpawnOpts,
    caller_cwd: Option<&Path>,
) -> Result<PaneLaunch, CliError> {
    let Some(client) = crate::host_mode::select() else {
        return local_for_request(config, profile, opts, caller_cwd).map(PaneLaunch::Local);
    };
    let spec = agent_spec_for_request(config, profile, opts, caller_cwd)?;
    const PROBE: std::time::Duration = std::time::Duration::from_millis(500);
    let cwd = spec
        .cwds
        .first()
        .cloned()
        .unwrap_or_else(|| OsString::from("/"));
    match client.check_dir(&cwd, PROBE) {
        Ok(false) => return Err(CliError::BadCwd(PathBuf::from(cwd))),
        Ok(true) => {}
        Err(e) => log::warn!("directory check skipped: {e}"),
    }
    if let LaunchKind::Command { argv } = &spec.kind {
        if let Some(program) = argv.first() {
            match client.resolve(program, &cwd, PROBE) {
                Ok(None) => return Err(CliError::CommandNotFound(program.clone())),
                Ok(Some(_)) => {}
                Err(e) => log::warn!("program check skipped: {e}"),
            }
        }
    }
    Ok(PaneLaunch::Agent(spec))
}

/// The unchecked, strict spec of a CLI request; only argument limits and an
/// absolute directory are enforced here.
///
/// # Errors
///
/// `InvalidArgs` (argv limits), `BadCwd` (a relative directory).
pub(crate) fn agent_spec_for_request(
    config: &Config,
    profile: Option<&str>,
    opts: &SpawnOpts,
    caller_cwd: Option<&Path>,
) -> Result<LaunchSpec, CliError> {
    let (p, _) = tililix_core::resolve_profile(profile, &config.default_profile, &config.profiles);
    let cwd = opts
        .cwd
        .clone()
        .or_else(|| (!p.working_directory.is_empty()).then(|| PathBuf::from(&p.working_directory)))
        .or_else(|| caller_cwd.map(Path::to_path_buf));
    if let Some(cwd) = &cwd {
        if !cwd.is_absolute() {
            return Err(CliError::BadCwd(cwd.clone()));
        }
    }
    let kind = match &opts.argv {
        Some(argv) => {
            check_argv(argv)?;
            LaunchKind::Command { argv: argv.clone() }
        }
        None => LaunchKind::Shell {
            shell: (!p.shell.is_empty()).then(|| OsString::from(&p.shell)),
        },
    };
    Ok(LaunchSpec {
        kind,
        cwds: cwd.into_iter().map(PathBuf::into_os_string).collect(),
        strict: true,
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
        assert_eq!(
            local_for_profile(&profile, None).program(),
            Path::new("/bin/sh")
        );
    }

    #[test]
    fn the_source_panes_directory_beats_the_profiles() {
        let profile = Profile {
            shell: "/bin/sh".into(),
            working_directory: "/tmp".into(),
            ..Profile::default()
        };
        let launch = local_for_profile(&profile, Some(Path::new("/")));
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
            let launch = local_for_profile(&profile("/tmp"), Some(Path::new(inherited)));
            assert_eq!(launch.cwd(), Path::new("/tmp"), "{inherited}");
            assert_eq!(launch.program(), Path::new("/usr/bin/env"), "{inherited}");
        }
        let launch = local_for_profile(&profile("/nonexistent/tililix-gone"), None);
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
        let launch = local_for_profile(&profile, None);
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
        let launch = local_for_request(
            &Config::default(),
            Some("default"),
            &request(None, Some("/tmp")),
            Some(Path::new("/")),
        )
        .expect("valid");
        assert_eq!(launch.cwd(), Path::new("/tmp"));
        let launch = local_for_request(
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
        let relative = local_for_request(
            &Config::default(),
            Some("default"),
            &request(None, Some("tmp")),
            None,
        );
        assert!(matches!(relative, Err(CliError::BadCwd(_))));
        let missing = local_for_request(
            &Config::default(),
            Some("default"),
            &request(None, Some("/nonexistent/x")),
            None,
        );
        assert!(matches!(missing, Err(CliError::BadCwd(_))));
        let unknown = local_for_request(
            &Config::default(),
            Some("default"),
            &request(Some(&["tililix-no-such"]), Some("/")),
            None,
        );
        assert!(matches!(unknown, Err(CliError::CommandNotFound(_))));
    }

    #[test]
    fn outside_a_flatpak_a_pane_launch_is_the_validated_local_one() {
        let profile = Profile {
            shell: "/bin/sh".into(),
            ..Profile::default()
        };
        assert!(matches!(
            for_profile(&profile, Some(Path::new("/"))),
            PaneLaunch::Local(_)
        ));
    }

    #[test]
    fn an_agent_spec_for_a_profile_lists_the_candidate_directories_in_order() {
        let profile = Profile {
            shell: "zsh".into(),
            working_directory: "/srv/work".into(),
            ..Profile::default()
        };
        let spec = agent_spec_for_profile(&profile, Some(Path::new("/srv/src")));
        assert_eq!(
            spec.cwds,
            vec![OsString::from("/srv/src"), OsString::from("/srv/work")]
        );
        assert!(!spec.strict);
        assert!(matches!(&spec.kind, LaunchKind::Shell { shell: Some(s) } if s == "zsh"));

        let plain = Profile::default();
        let spec = agent_spec_for_profile(&plain, None);
        assert!(spec.cwds.is_empty());
        assert!(matches!(spec.kind, LaunchKind::Shell { shell: None }));
    }

    #[test]
    fn an_agent_spec_for_a_request_is_strict_and_keeps_the_callers_directory() {
        let opts = request(Some(&["ls", "-l"]), None);
        let spec = agent_spec_for_request(
            &Config::default(),
            Some("default"),
            &opts,
            Some(Path::new("/srv/caller")),
        )
        .expect("valid");
        assert!(spec.strict);
        assert_eq!(spec.cwds, vec![OsString::from("/srv/caller")]);
        assert!(matches!(&spec.kind, LaunchKind::Command { argv } if argv.len() == 2));
        let relative = request(None, Some("relative/dir"));
        assert!(matches!(
            agent_spec_for_request(&Config::default(), Some("default"), &relative, None),
            Err(CliError::BadCwd(_))
        ));
    }
}
