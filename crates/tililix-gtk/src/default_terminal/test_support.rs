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

/// A temp tree `config/`, `share/` (a system list directory), `state/`, `bin/` and an [`Env`] over it; removed on drop. Every path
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
        for dir in ["config", "share", "state", "bin"] {
            std::fs::create_dir_all(root.join(dir)).expect("scratch dir");
        }
        let env = Env {
            config_home: root.join("config"),
            other_list_dirs: vec![root.join("share")],
            state_home: root.join("state"),
            path: root.join("bin").into_os_string(),
            current_desktop: desktop.to_owned(),
            app_id: TEST_ID.to_owned(),
            exe: Some(PathBuf::from("/usr/bin/tililix")),
            run_timeout: Duration::from_secs(5),
            flatpak_info: root.join("flatpak-info"),
            system_settings: false,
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

    /// Where the fakes record that they were asked to launch a terminal.
    pub(crate) fn launch_marker(&self) -> PathBuf {
        self.root.join("launched")
    }

    /// Shell guard of the fakes modelling 0.14.x: only a `--print-id` query is answered; any
    /// other call would open a terminal, which is recorded in [`Sandbox::launch_marker`].
    fn print_id_only(&self) -> String {
        format!(
            "case \" $* \" in *' --print-id '*) ;; *) : > '{}'; exit 2;; esac\n",
            self.launch_marker().display()
        )
    }

    /// A fake modelling 0.12.3, which has no `--print-id`: it discards the option, prints the
    /// command with `--test`, and otherwise launches a terminal (recorded in the returned marker).
    pub(crate) fn install_without_print_id(&self) -> PathBuf {
        let marker = self.launch_marker();
        self.install(&format!(
            r#"test=false
for arg in "$@"; do [ "$arg" = --test ] && test=true; done
if [ "$test" = true ]; then
    printf '%s\n' 'Command and arguments:'
    printf '  >%s<\n' gnome-terminal
    exit 0
fi
: > '{marker}'
exit 0"#,
            marker = marker.display()
        ));
        marker
    }

    /// A fake answering `--print-id` like the real tool for one list: the first line of
    /// `config/xdg-terminals.list` that is neither a comment, blank nor a `-` exclusion; with
    /// none, an installed terminal picked as the fallback, as the real tool does.
    pub(crate) fn install_list_reader(&self) {
        let list = self.config("xdg-terminals.list");
        self.install(&format!(
            r#"{guard}sed -e 's/\r$//' -e '/^[[:space:]]*#/d' -e '/^[[:space:]]*$/d' -e '/^-/d' -e 's/^+//' '{list}' 2>/dev/null | head -n 1 | grep . && exit 0
echo org.example.Fallback.desktop
exit 0"#,
            guard = self.print_id_only(),
            list = list.display()
        ));
    }

    /// A fake that always reports `id`, whatever the lists say.
    pub(crate) fn install_fixed(&self, id: &str) {
        self.install(&format!("{}echo '{id}'\nexit 0", self.print_id_only()));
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
            r#"{guard}if [ -e '{root}/calls' ] && [ ! -e '{root}/locked' ]; then
    : > '{root}/locked'
    chmod 555 '{config}'
fi
: > '{root}/calls'
echo org.example.Other.desktop
exit 0"#,
            guard = self.print_id_only(),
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

/// How the fake `kwriteconfig6` behaves.
#[derive(Clone, Copy)]
pub(crate) enum KWrite {
    /// Stores and deletes keys.
    Normal,
    /// Exits 0 but silently ignores writes of this key (a verify-mismatch).
    IgnoreKey(&'static str),
    /// Exits 1 on every call.
    FailAll,
}

/// `true` when `path` exists (symlinks not followed).
pub(crate) fn exists(path: &std::path::Path) -> bool {
    path.symlink_metadata().is_ok()
}

impl Sandbox {
    /// A sandbox with fake `kreadconfig6`/`kwriteconfig6` keeping `kdeglobals` keys in the file
    /// `kdestore` (`key=value` lines). Hold [`serial`] for the whole test, as with every
    /// fake program.
    pub(crate) fn new_kde(name: &str, desktop: &str) -> Sandbox {
        let sandbox = Sandbox::new(name, desktop);
        std::fs::write(sandbox.root.join("kdestore"), "").expect("store");
        sandbox.install_kread();
        sandbox.set_kwrite(KWrite::Normal);
        sandbox
    }

    /// Removes the fake KDE tools (a desktop without `kreadconfig6`).
    pub(crate) fn remove_kde_tools(&self) {
        let _ = std::fs::remove_file(self.root.join("bin/kreadconfig6"));
        let _ = std::fs::remove_file(self.root.join("bin/kwriteconfig6"));
    }

    /// Installs `bin/<name>` as a `/bin/sh` script (written to a temp name, then renamed, like
    /// [`Sandbox::install`]).
    fn script(&self, name: &str, body: &str) {
        let bin = self.root.join("bin");
        let temp = bin.join(".fake.tmp");
        std::fs::write(&temp, format!("#!/bin/sh\n{body}")).expect("write fake");
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::fs::rename(&temp, bin.join(name)).expect("install fake");
    }

    fn store(&self) -> PathBuf {
        self.root.join("kdestore")
    }

    fn log_path(&self) -> PathBuf {
        self.root.join("calls.log")
    }

    fn install_kread(&self) {
        let store = self.store();
        self.script(
            "kreadconfig6",
            &format!(
                r#"key=; def=
while [ $# -gt 0 ]; do
  case "$1" in
    --key) key=$2; shift 2;;
    --default) def=$2; shift 2;;
    *) shift;;
  esac
done
line=$(grep "^$key=" "{store}" | head -n1)
if [ -n "$line" ]; then printf '%s\n' "${{line#*=}}"; else printf '%s\n' "$def"; fi
"#,
                store = store.display()
            ),
        );
    }

    /// Replaces the fake `kwriteconfig6` with the given behaviour; every call is logged.
    pub(crate) fn set_kwrite(&self, mode: KWrite) {
        let store = self.store();
        let log = self.log_path();
        let gate = match mode {
            KWrite::Normal => String::new(),
            KWrite::IgnoreKey(key) => format!("[ \"$key\" = \"{key}\" ] && exit 0\n"),
            KWrite::FailAll => "exit 1\n".to_owned(),
        };
        self.script(
            "kwriteconfig6",
            &format!(
                r#"echo "kwriteconfig6 $*" >> "{log}"
key=; del=0; val=
while [ $# -gt 0 ]; do
  case "$1" in
    --key) key=$2; shift 2;;
    --file|--group) shift 2;;
    --notify) shift;;
    --delete) del=1; shift;;
    --) shift; val=$1; [ $# -gt 0 ] && shift;;
    *) val=$1; shift;;
  esac
done
{gate}grep -v "^$key=" "{store}" > "{store}.tmp"; mv "{store}.tmp" "{store}"
[ "$del" = 0 ] && printf '%s=%s\n' "$key" "$val" >> "{store}"
exit 0
"#,
                store = store.display(),
                log = log.display(),
            ),
        );
    }

    /// Sets a KDE key in the fake store, replacing any earlier value.
    pub(crate) fn put(&self, key: &str, value: &str) {
        let prefix = format!("{key}=");
        let mut text: String = self
            .store_text()
            .lines()
            .filter(|line| !line.starts_with(&prefix))
            .map(|line| format!("{line}\n"))
            .collect();
        text.push_str(&format!("{key}={value}\n"));
        std::fs::write(self.store(), text).expect("store write");
    }

    /// A KDE key's current value, `None` when absent.
    pub(crate) fn get(&self, key: &str) -> Option<String> {
        self.store_text()
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{key}=")).map(str::to_owned))
    }

    fn store_text(&self) -> String {
        std::fs::read_to_string(self.store()).unwrap_or_default()
    }

    /// Every recorded `kwriteconfig6` call, one per line.
    pub(crate) fn calls(&self) -> String {
        std::fs::read_to_string(self.log_path()).unwrap_or_default()
    }

    /// Where the make-default sequence keeps its state file.
    pub(crate) fn state_file(&self) -> PathBuf {
        super::state_file::path(&self.env)
    }
}

/// A stand-in for GTK's accelerator parser, which needs a display: `<Primary>`, `<Control>` and
/// `<Ctrl>` are one modifier, the key is lowercased, and text without a key is `None`.
pub(crate) fn fake_parse(text: &str) -> Option<(u32, u32)> {
    let mut mods = 0;
    let mut rest = text.trim();
    while let Some(tail) = rest.strip_prefix('<') {
        let (name, after) = tail.split_once('>')?;
        mods |= match name.to_ascii_lowercase().as_str() {
            "primary" | "control" | "ctrl" => 0x4,
            "alt" => 0x8,
            "shift" => 0x1,
            "super" => 0x4000000,
            _ => return None,
        };
        rest = after;
    }
    let mut chars = rest.chars();
    let key = chars.next()?.to_ascii_lowercase();
    chars.next().is_none().then(|| (u32::from(key), mods))
}

thread_local! {
    static SHORTCUT_LINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this thread asked for the Ctrl+Alt+T line whatever the system says.
pub(crate) fn shortcut_line_forced() -> bool {
    SHORTCUT_LINE.with(std::cell::Cell::get)
}

/// Shows the Ctrl+Alt+T line on this thread until dropped, so a fit test measures the row at
/// its tallest.
pub(crate) struct ForcedShortcutLine;

impl ForcedShortcutLine {
    pub(crate) fn new() -> Self {
        SHORTCUT_LINE.with(|flag| flag.set(true));
        Self
    }
}

impl Drop for ForcedShortcutLine {
    fn drop(&mut self) {
        SHORTCUT_LINE.with(|flag| flag.set(false));
    }
}
