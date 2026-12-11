//! Starting the host agent from inside a Flatpak sandbox.
//!
//! The app runs `flatpak-spawn --host --watch-bus --forward-fd=3 <app-path>/libexec/tililix-agent --socket-fd=3`.
//! `<app-path>` is the host-visible directory of the app's files, the `app-path`
//! key in the `[Instance]` section of `/.flatpak-info`. fd 3 is one end of a
//! socketpair: nothing else can reach the agent.

use std::ffi::OsString;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Present in every Flatpak sandbox, absent everywhere else.
pub const FLATPAK_INFO: &str = "/.flatpak-info";

/// The `app-path` of the `[Instance]` section of a `.flatpak-info` text; `None`
/// when absent, empty or not an absolute path.
pub fn app_path_from_info(info: &str) -> Option<PathBuf> {
    let mut in_instance = false;
    for line in info.lines() {
        let line = line.trim();
        if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_instance = section == "Instance";
        } else if in_instance {
            if let Some(value) = line.strip_prefix("app-path=") {
                let path = Path::new(value);
                return (path.is_absolute() && !value.contains('\0')).then(|| path.to_path_buf());
            }
        }
    }
    None
}

/// Something that can produce the socket of a freshly started agent.
pub trait Launcher: Send + Sync {
    /// Starts an agent and returns the UI's end of its socket. The agent may
    /// still fail to start: the handshake tells.
    ///
    /// # Errors
    ///
    /// The I/O error that kept the process from being created.
    fn launch(&self) -> std::io::Result<UnixStream>;
}

/// The Flatpak launcher: `flatpak-spawn --host` running the agent shipped in `libexec`.
pub struct AgentLauncher {
    flatpak_spawn: OsString,
    agent: PathBuf,
}

impl AgentLauncher {
    /// A launcher for the given `flatpak-spawn` program and agent path (tests use stand-ins).
    pub fn new(flatpak_spawn: OsString, agent: PathBuf) -> Self {
        Self {
            flatpak_spawn,
            agent,
        }
    }

    /// The launcher for the sandbox described by `info` (the text of `/.flatpak-info`).
    pub fn for_info(info: &str) -> Option<Self> {
        let app_path = app_path_from_info(info)?;
        Some(Self::new(
            "flatpak-spawn".into(),
            app_path.join("libexec").join("tililix-agent"),
        ))
    }

    /// The host path of the agent binary.
    pub fn agent(&self) -> &Path {
        &self.agent
    }

    /// The command line. `sh` gives `flatpak-spawn` the socket as its fd 3 (stdin
    /// of the wrapper is the socket) without any `unsafe` descriptor juggling.
    pub fn argv(&self) -> Vec<OsString> {
        vec![
            "sh".into(),
            "-c".into(),
            "exec \"$@\" 3<&0 0</dev/null".into(),
            "sh".into(),
            self.flatpak_spawn.clone(),
            "--host".into(),
            "--watch-bus".into(),
            "--forward-fd=3".into(),
            self.agent.clone().into_os_string(),
            "--socket-fd=3".into(),
        ]
    }
}

impl Launcher for AgentLauncher {
    fn launch(&self) -> std::io::Result<UnixStream> {
        let (mine, theirs) = UnixStream::pair()?;
        let argv = self.argv();
        let mut child = Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(Stdio::from(OwnedFd::from(theirs)))
            .stdout(Stdio::null())
            .spawn()?;
        // Reap it whenever it ends: it lives as long as the agent does.
        std::thread::Builder::new()
            .name("tililix-agent-wait".into())
            .spawn(move || {
                let _ = child.wait();
            })?;
        Ok(mine)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = "[Application]\nname=bi.cono.tililix.Tililix\nruntime=runtime/org.gnome.Platform/x86_64/51\n\n[Instance]\ninstance-id=123\napp-path=/var/lib/flatpak/app/bi.cono.tililix.Tililix/x86_64/stable/abc/files\nruntime-path=/usr\n\n[Context]\nshared=ipc;\n";

    #[test]
    fn the_app_path_comes_from_the_instance_section() {
        assert_eq!(
            app_path_from_info(INFO),
            Some(PathBuf::from(
                "/var/lib/flatpak/app/bi.cono.tililix.Tililix/x86_64/stable/abc/files"
            ))
        );
    }

    #[test]
    fn other_sections_and_bad_values_are_ignored() {
        assert_eq!(app_path_from_info("[Application]\napp-path=/wrong\n"), None);
        assert_eq!(
            app_path_from_info("[Instance]\napp-path=relative/path\n"),
            None
        );
        assert_eq!(app_path_from_info("[Instance]\napp-path=\n"), None);
        assert_eq!(app_path_from_info("[Instance]\nruntime-path=/usr\n"), None);
        assert_eq!(app_path_from_info(""), None);
    }

    #[test]
    fn the_agent_lives_in_libexec_of_the_app_path() {
        let launcher = AgentLauncher::for_info(INFO).expect("a launcher");
        assert!(launcher
            .agent()
            .ends_with("stable/abc/files/libexec/tililix-agent"));
    }

    #[test]
    fn the_command_line_is_exactly_what_flatpak_needs() {
        let launcher = AgentLauncher::new(
            "flatpak-spawn".into(),
            "/app/x/libexec/tililix-agent".into(),
        );
        let argv: Vec<String> = launcher
            .argv()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            argv,
            [
                "sh",
                "-c",
                "exec \"$@\" 3<&0 0</dev/null",
                "sh",
                "flatpak-spawn",
                "--host",
                "--watch-bus",
                "--forward-fd=3",
                "/app/x/libexec/tililix-agent",
                "--socket-fd=3",
            ]
        );
    }
}
