//! Scratch environments for the default-terminal tests: temp dirs, an `Env` pointing at them,
//! fake `xdg-terminal-exec` programs, and a private main context so futures run without a
//! display.

use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use super::Env;

/// The app id every sandbox uses.
pub(crate) const TEST_ID: &str = "bi.cono.tililix.Test";

static SERIAL: Mutex<()> = Mutex::new(());

/// Held for the whole test: fake programs are written and executed right away, and a fork in
/// a parallel test while the script is still open for writing makes `exec` fail with
/// `ETXTBSY`.
pub(crate) fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Runs `future` on a fresh main context made the thread default, so `gio` subprocess and
/// timeout sources attach to it. Needs no display.
pub(crate) fn block_on<T>(future: impl Future<Output = T>) -> T {
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| context.block_on(future))
        .expect("a fresh main context is free")
}

/// A temp tree `config/`, `state/`, `bin/` and an [`Env`] over it; removed on drop. Every path
/// of its `Env` is inside the tree, never the real home.
pub(crate) struct Sandbox {
    pub(crate) root: PathBuf,
    pub(crate) env: Env,
}

impl Sandbox {
    /// A sandbox for the test `name` under the given `$XDG_CURRENT_DESKTOP`.
    pub(crate) fn new(name: &str, desktop: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!("tililix-dt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["config", "state", "bin"] {
            std::fs::create_dir_all(root.join(dir)).expect("scratch dir");
        }
        let env = Env {
            config_home: root.join("config"),
            state_home: root.join("state"),
            path: root.join("bin").into_os_string(),
            current_desktop: desktop.to_owned(),
            app_id: TEST_ID.to_owned(),
            exe: Some(PathBuf::from("/usr/bin/tililix")),
            run_timeout: Duration::from_secs(5),
        };
        assert!(
            [&env.config_home, &env.state_home]
                .iter()
                .all(|dir| dir.starts_with(std::env::temp_dir())),
            "a sandbox never points at the real home"
        );
        Sandbox { root, env }
    }

    /// `config/<name>`.
    pub(crate) fn config(&self, name: &str) -> PathBuf {
        self.root.join("config").join(name)
    }

    pub(crate) fn write_config(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.config(name), bytes).expect("write config file");
    }

    /// The bytes of `config/<name>`, `None` when it does not exist.
    pub(crate) fn read_config(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.config(name)).ok()
    }

    /// Installs `bin/xdg-terminal-exec` as a `/bin/sh` script with this body.
    pub(crate) fn install(&self, body: &str) {
        let bin = self.root.join("bin");
        let temp = bin.join(".fake.tmp");
        std::fs::write(&temp, format!("#!/bin/sh\n{body}\n")).expect("write fake");
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::fs::rename(&temp, bin.join("xdg-terminal-exec")).expect("install fake");
    }

    /// A fake answering `--print-id` like the real tool for one list: the first line of
    /// `config/xdg-terminals.list` that is neither a comment, blank nor a `-` exclusion.
    pub(crate) fn install_list_reader(&self) {
        let list = self.config("xdg-terminals.list");
        self.install(&format!(
            r#"[ "$1" = --print-id ] || exit 2
sed -e 's/\r$//' -e '/^[[:space:]]*#/d' -e '/^[[:space:]]*$/d' -e '/^-/d' -e 's/^+//' '{list}' 2>/dev/null | head -n 1
exit 0"#,
            list = list.display()
        ));
    }

    /// A fake that always reports `id`, whatever the lists say.
    pub(crate) fn install_fixed(&self, id: &str) {
        self.install(&format!(
            "[ \"$1\" = --print-id ] || exit 2\necho '{id}'\nexit 0"
        ));
    }

    /// A fake that never answers.
    pub(crate) fn install_sleeper(&self) {
        self.install("exec sleep 30");
    }

    /// A fake that reports another terminal and, on its second call only, makes `config/`
    /// read-only first (the call that verifies a write), so the rollback that follows fails.
    pub(crate) fn install_locker(&self) {
        let (root, config) = (self.root.display(), self.root.join("config"));
        self.install(&format!(
            r#"[ "$1" = --print-id ] || exit 2
if [ -e '{root}/calls' ] && [ ! -e '{root}/locked' ]; then
    : > '{root}/locked'
    chmod 555 '{config}'
fi
: > '{root}/calls'
echo org.example.Other.desktop
exit 0"#,
            config = config.display()
        ));
    }

    /// Whether a directory without write permission really refuses a new file here (false as root).
    pub(crate) fn read_only_is_enforced(&self) -> bool {
        let probe = self.root.join("probe");
        std::fs::create_dir(&probe).expect("probe dir");
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        let refused = std::fs::File::create(probe.join("x")).is_err();
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        refused
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(
            self.root.join("config"),
            std::fs::Permissions::from_mode(0o755),
        );
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
