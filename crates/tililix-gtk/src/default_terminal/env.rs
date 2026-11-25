//! The process facts the default-terminal code reads, gathered once so a test can hand in its
//! own: nothing here is read again later, and nothing calls `std::env::set_var`.

use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use gio::prelude::*;
use tililix_core::default_terminal::{desktop_tokens, valid_app_id};

use super::run::RUN_TIMEOUT;

/// Where to read and write, which programs to find, and who Tililix is.
#[derive(Debug, Clone)]
pub(crate) struct Env {
    pub(crate) config_home: PathBuf,
    /// Where `xdg-terminal-exec` also reads list files, after `config_home`, highest priority
    /// first; only read, never written.
    pub(crate) other_list_dirs: Vec<PathBuf>,
    pub(crate) state_home: PathBuf,
    /// `PATH` as given; only absolute entries are searched.
    pub(crate) path: OsString,
    /// `$XDG_CURRENT_DESKTOP`, unvalidated; see [`Env::tokens`].
    pub(crate) current_desktop: String,
    pub(crate) app_id: String,
    /// The program of the installed desktop entry, `None` when there is none.
    pub(crate) exe: Option<PathBuf>,
    pub(crate) run_timeout: Duration,
    /// `/.flatpak-info`, which exists only inside a Flatpak sandbox.
    pub(crate) flatpak_info: PathBuf,
    /// Whether GSettings backends may read and write the user's real settings. Tests leave it
    /// off, so no test ever reaches dconf.
    pub(crate) system_settings: bool,
}

/// The installed desktop entry with this id (`gio::DesktopAppInfo` lives in a separate crate
/// that this project does not depend on).
pub(super) fn find_app_info(desktop_id: &str) -> Option<gio::AppInfo> {
    gio::AppInfo::all()
        .into_iter()
        .find(|info| info.id().is_some_and(|id| id == desktop_id))
}

/// `$XDG_CONFIG_DIRS`, then `xdg-terminal-exec/` under `$XDG_DATA_HOME` and `$XDG_DATA_DIRS`:
/// the list-file search path of `xdg-terminal-exec` after the user's config directory.
fn other_list_dirs() -> Vec<PathBuf> {
    let data = std::iter::once(glib::user_data_dir()).chain(glib::system_data_dirs());
    glib::system_config_dirs()
        .into_iter()
        .chain(data.map(|dir| dir.join("xdg-terminal-exec")))
        .collect()
}

impl Env {
    /// Reads the real environment and resolves `<app id>.desktop` through GIO.
    pub(crate) fn from_process() -> Env {
        let app_id = crate::application::app_id();
        let exe = valid_app_id(&app_id)
            .then(|| find_app_info(&format!("{app_id}.desktop")))
            .flatten()
            .map(|info| info.executable())
            .filter(|exe| !exe.as_os_str().is_empty());
        Env {
            config_home: glib::user_config_dir(),
            other_list_dirs: other_list_dirs(),
            state_home: glib::user_state_dir(),
            path: std::env::var_os("PATH").unwrap_or_default(),
            current_desktop: std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
            app_id,
            exe,
            run_timeout: RUN_TIMEOUT,
            flatpak_info: PathBuf::from("/.flatpak-info"),
            system_settings: true,
        }
    }

    /// Whether Tililix has a valid identity and an installed desktop entry, and is not
    /// sandboxed; otherwise no backend is available. Flatpak exports the entry under the same
    /// id, yet no backend can reach the host's settings from inside the sandbox.
    pub(crate) fn usable(&self) -> bool {
        valid_app_id(&self.app_id) && self.exe.is_some() && !self.flatpak_info.exists()
    }

    /// The desktop-entry id the lists and probes use.
    pub(crate) fn desktop_id(&self) -> String {
        format!("{}.desktop", self.app_id)
    }

    /// The validated `$XDG_CURRENT_DESKTOP` tokens.
    pub(crate) fn tokens(&self) -> Vec<String> {
        desktop_tokens(&self.current_desktop)
    }

    /// The first executable regular file called `name` in an absolute `PATH` entry. `name` must
    /// be a bare file name.
    pub(crate) fn find_program(&self, name: &str) -> Option<PathBuf> {
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return None;
        }
        std::env::split_paths(OsStr::new(&self.path))
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(name))
            .find(|candidate| {
                std::fs::metadata(candidate)
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::Sandbox;

    #[test]
    fn find_program_takes_the_first_executable_file_on_an_absolute_entry() {
        let sandbox = Sandbox::new("env-find", "");
        assert_eq!(sandbox.env.find_program("xdg-terminal-exec"), None);
        sandbox.install("exit 0");
        assert_eq!(
            sandbox.env.find_program("xdg-terminal-exec"),
            Some(sandbox.root.join("bin/xdg-terminal-exec"))
        );
    }

    #[test]
    fn find_program_ignores_relative_entries_plain_files_and_path_like_names() {
        use std::os::unix::fs::PermissionsExt;
        let mut sandbox = Sandbox::new("env-adversary", "");
        sandbox.install("exit 0");
        let bin = sandbox.root.join("bin");
        sandbox.env.path = "bin:./bin:".into();
        assert_eq!(
            sandbox.env.find_program("xdg-terminal-exec"),
            None,
            "relative entries"
        );
        sandbox.env.path = bin.clone().into_os_string();
        let file = bin.join("plain");
        std::fs::write(&file, "x").expect("write");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        assert_eq!(sandbox.env.find_program("plain"), None, "not executable");
        for name in ["", ".", "..", "../bin/xdg-terminal-exec", "a/b"] {
            assert_eq!(sandbox.env.find_program(name), None, "{name:?}");
        }
    }

    #[test]
    fn an_identity_needs_a_valid_id_and_an_installed_entry() {
        let mut sandbox = Sandbox::new("env-usable", "ubuntu:GNOME");
        assert!(sandbox.env.usable());
        assert_eq!(sandbox.env.desktop_id(), "bi.cono.tililix.Test.desktop");
        assert_eq!(sandbox.env.tokens(), ["ubuntu", "GNOME"]);
        sandbox.env.exe = None;
        assert!(!sandbox.env.usable());
        sandbox.env.exe = Some("/usr/bin/tililix".into());
        sandbox.env.app_id = "bad id\n".into();
        assert!(!sandbox.env.usable());
    }
}
