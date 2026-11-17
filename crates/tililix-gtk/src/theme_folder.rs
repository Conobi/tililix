//! The themes folder (`$XDG_CONFIG_HOME/tililix/themes`): reading it into a
//! [`ThemeLibrary`] and watching it. Theme files are untrusted: each is opened with the shader
//! loader's rules (`O_PATH`, `fstat`, and only a regular file is reopened for reading, at most
//! `MAX_THEME_BYTES + 1` bytes), so a FIFO or a device is never read and never blocks. Names
//! and contents are judged by `tililix_core::theme_library`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::Duration;

use tililix_core::theme_library::{
    parse_theme_file, theme_slug_of, MAX_THEME_BYTES, MAX_THEME_FILES,
};
use tililix_core::{ColorScheme, ConfigWarning, ThemeLibrary};

use crate::shader_loader::{open_stamped, read_prefix_of, FileOps, LoadError, SystemFileOps};
use tililix_i18n::Lang;

/// The folder's name inside the config folder, and the section its warnings show under.
const THEMES_DIR: &str = "themes";

/// `$XDG_CONFIG_HOME/tililix/themes`. Never created here: a missing folder is what tells the
/// first copy at launch to fill it.
pub(crate) fn themes_dir() -> PathBuf {
    crate::config_watcher::config_dir().join(THEMES_DIR)
}

/// A themes-folder warning, shown like a config warning: `[themes] <key>: <message>`.
fn warning(key: &str, message: impl Into<String>) -> ConfigWarning {
    ConfigWarning::InvalidValue {
        section: THEMES_DIR.to_owned(),
        key: key.to_owned(),
        message: message.into(),
    }
}

/// Reads `dir` with the shader loader's fd rules (symlinks to regular files allowed); a slug
/// whose file fails to read or parse keeps its entry from `previous` (last good), so a
/// half-saved file never flashes panes to another theme. A missing folder is an empty
/// library; an unreadable one keeps `previous`. Never writes.
pub(crate) fn read_folder(
    dir: &Path,
    previous: &ThemeLibrary,
) -> (ThemeLibrary, Vec<ConfigWarning>) {
    read_folder_with(&SystemFileOps, dir, previous)
}

/// [`read_folder`] through `ops`, which tests replace to count reads.
fn read_folder_with(
    ops: &dyn FileOps,
    dir: &Path,
    previous: &ThemeLibrary,
) -> (ThemeLibrary, Vec<ConfigWarning>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (ThemeLibrary::default(), Vec::new())
        }
        Err(error) => {
            return (
                previous.clone(),
                vec![warning(
                    "folder",
                    format!("cannot read it ({error}); the themes already loaded stay"),
                )],
            )
        }
    };
    let mut slugs: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(theme_slug_of)
                .map(str::to_owned)
        })
        .collect();
    slugs.sort_unstable();
    let mut warnings = Vec::new();
    if slugs.len() > MAX_THEME_FILES {
        warnings.push(warning(
            "folder",
            format!(
                "holds {} theme files; only the first {MAX_THEME_FILES} by name are read",
                slugs.len()
            ),
        ));
        slugs.truncate(MAX_THEME_FILES);
    }
    let mut schemes = Vec::with_capacity(slugs.len());
    for slug in &slugs {
        match read_theme(ops, dir, slug) {
            Read::Theme(scheme) => schemes.push(scheme),
            Read::Absent => {}
            Read::Failed(problem) => {
                warnings.push(problem);
                if let Some(last_good) = previous.get(slug) {
                    schemes.push(last_good.clone());
                }
            }
        }
    }
    (ThemeLibrary::from_schemes(schemes), warnings)
}

/// What reading one theme file gave.
enum Read {
    Theme(ColorScheme),
    /// Not a regular file (FIFO, device, folder, socket, a symlink to one) or gone meanwhile:
    /// not a theme, skipped silently.
    Absent,
    Failed(ConfigWarning),
}

/// Opens `<dir>/<slug>.toml` with the loader's rules and parses at most
/// `MAX_THEME_BYTES + 1` bytes of it; only a regular file is ever read. A failure is a
/// warning in English: theme warnings only reach the log and `tililix check`.
fn read_theme(ops: &dyn FileOps, dir: &Path, slug: &str) -> Read {
    let file_name = format!("{slug}.toml");
    let fd = match open_stamped(ops, &dir.join(&file_name)) {
        Ok((fd, _)) => fd,
        Err(LoadError::NotFound | LoadError::NotRegular(_)) => return Read::Absent,
        Err(error) => {
            return Read::Failed(warning(&file_name, error.message(Lang::English)));
        }
    };
    match read_prefix_of(ops, &fd, MAX_THEME_BYTES + 1) {
        Ok(bytes) => parse_theme_file(slug, &bytes).map_or_else(Read::Failed, Read::Theme),
        Err(error) => Read::Failed(warning(&file_name, error.message(Lang::English))),
    }
}

/// How long a burst of file events is gathered into one reload, as for `config.toml`.
const DEBOUNCE: Duration = Duration::from_millis(100);

/// Source of watcher ids, so a callback outlives no watcher.
static NEXT_WATCHER: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// Live watchers' callbacks by id, on the thread that started them; the debounce thread
    /// only ever sends an id.
    static CALLBACKS: RefCell<HashMap<u64, Rc<dyn Fn()>>> = RefCell::default();
}

/// Watches the config folder for `themes/` appearing or vanishing and `themes/` itself for
/// files changing; a burst of events becomes one `on_change`, run on the thread that called
/// `start`. Reads raise no reload (access events are ignored). Dropping it ends both watches,
/// the debounce thread and the callback.
pub(crate) struct ThemeWatcher {
    id: u64,
    /// The only strong reference: the debounce thread holds a weak one, so dropping this ends
    /// the notify watcher, its channel and then the thread.
    _watcher: Arc<Mutex<notify::RecommendedWatcher>>,
}

impl ThemeWatcher {
    /// Watches the config folder, which must exist (the application creates it first);
    /// `None` when it cannot be watched, and the app then lives without theme hot reload.
    pub(crate) fn start(on_change: impl Fn() + 'static) -> Option<Self> {
        Self::start_in(&crate::config_watcher::config_dir(), on_change)
    }

    /// [`Self::start`] for any config folder; `on_change` runs on this thread's default
    /// main context.
    fn start_in(config_dir: &Path, on_change: impl Fn() + 'static) -> Option<Self> {
        use notify::{RecursiveMode, Watcher};
        let themes = config_dir.join(THEMES_DIR);
        let (tx, rx) = mpsc::channel::<()>();
        let ours = themes.clone();
        let mut watcher =
            notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
                let Ok(event) = res else { return };
                let changes = matches!(
                    event.kind,
                    notify::EventKind::Any
                        | notify::EventKind::Create(_)
                        | notify::EventKind::Modify(_)
                        | notify::EventKind::Remove(_)
                );
                let in_themes = event
                    .paths
                    .iter()
                    .any(|p| *p == ours || p.parent() == Some(ours.as_path()));
                if changes && in_themes {
                    let _ = tx.send(());
                }
            })
            .map_err(|e| log::warn!("cannot watch the themes folder: {e}"))
            .ok()?;
        if let Err(e) = watcher.watch(config_dir, RecursiveMode::NonRecursive) {
            log::warn!(
                "cannot watch {} for the themes folder: {e}",
                config_dir.display()
            );
            return None;
        }
        arm(&mut watcher, &themes);
        let watcher = Arc::new(Mutex::new(watcher));
        let id = NEXT_WATCHER.fetch_add(1, Ordering::Relaxed);
        let ctx = glib::MainContext::ref_thread_default();
        let weak = Arc::downgrade(&watcher);
        let rearmed = themes.clone();
        let spawned = std::thread::Builder::new()
            .name("themes-debounce".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    std::thread::sleep(DEBOUNCE);
                    while rx.try_recv().is_ok() {}
                    // A folder that just appeared is watched before the reload reads it, so a
                    // file written after that read still raises an event.
                    if let Some(watcher) = weak.upgrade() {
                        arm(
                            &mut watcher.lock().unwrap_or_else(PoisonError::into_inner),
                            &rearmed,
                        );
                    }
                    post(&ctx, id);
                }
            });
        if let Err(e) = spawned {
            log::warn!("no themes watcher thread: {e}");
            return None;
        }
        CALLBACKS.with(|callbacks| callbacks.borrow_mut().insert(id, Rc::new(on_change)));
        log::info!("watching themes at {}", themes.display());
        Some(Self {
            id,
            _watcher: watcher,
        })
    }
}

impl Drop for ThemeWatcher {
    /// Forgets the callback; the watcher dropped with `self` ends the debounce thread.
    fn drop(&mut self) {
        let id = self.id;
        let _ = CALLBACKS.try_with(|callbacks| callbacks.borrow_mut().remove(&id));
    }
}

/// Watches `themes` when it is a folder now. Watching it again is harmless (inotify merges
/// the watch); a folder that vanished drops its watch by itself.
fn arm(watcher: &mut notify::RecommendedWatcher, themes: &Path) {
    use notify::Watcher;
    if themes.is_dir() {
        if let Err(e) = watcher.watch(themes, notify::RecursiveMode::NonRecursive) {
            log::warn!("cannot watch {}: {e}", themes.display());
        }
    }
}

/// Runs watcher `id`'s callback from `ctx`'s loop, never inline; a dropped watcher's
/// callback is gone, so nothing runs.
fn post(ctx: &glib::MainContext, id: u64) {
    let source = glib::idle_source_new(None, glib::Priority::DEFAULT, move || {
        let callback = CALLBACKS.with(|callbacks| callbacks.borrow().get(&id).cloned());
        if let Some(callback) = callback {
            callback();
        }
        glib::ControlFlow::Break
    });
    source.attach(Some(ctx));
}

/// Every bundled theme, as a folder holding all the copies would give.
#[cfg(test)]
pub(crate) fn bundled_library() -> ThemeLibrary {
    ThemeLibrary::from_schemes(
        tililix_core::color_scheme::bundled_color_schemes()
            .values()
            .cloned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::AtomicUsize;

    use tililix_core::theme_library::MAX_THEME_FILES;

    const NORD: &str = include_str!("../../../data/themes/nord.toml");

    /// A fresh scratch directory for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tililix-theme-folder-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    /// The real syscalls, counting read reopens.
    #[derive(Default)]
    struct CountingOps {
        reopened: AtomicUsize,
    }

    impl FileOps for CountingOps {
        /// Opens for real (`O_PATH`, never a read).
        fn open_path(&self, path: &Path) -> io::Result<std::os::fd::OwnedFd> {
            SystemFileOps.open_path(path)
        }
        /// The real `fstat`.
        fn kind(&self, fd: &std::os::fd::OwnedFd) -> io::Result<crate::shader_loader::FileKind> {
            SystemFileOps.kind(fd)
        }
        /// Counts, then reopens for real.
        fn reopen_read(&self, fd: &std::os::fd::OwnedFd) -> io::Result<std::fs::File> {
            self.reopened
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            SystemFileOps.reopen_read(fd)
        }
    }

    /// Adversary: only regular `*.toml` files (or symlinks to one) are read. A FIFO, a device
    /// symlink, a folder symlink, a subfolder and a non-UTF-8 name are skipped silently,
    /// never read, and nothing blocks; a bad file warns by name; reading never creates the
    /// folder.
    #[test]
    fn theme_folder_adversary_only_regular_toml_files_are_read() {
        let root = scratch("kinds");
        let dir = root.join("themes");
        assert_eq!(
            read_folder(&dir, &ThemeLibrary::default()),
            (ThemeLibrary::default(), Vec::new())
        );
        assert!(!dir.exists(), "a missing folder stays missing");
        std::fs::create_dir(&dir).expect("themes/");
        std::fs::write(dir.join("nord.toml"), NORD).expect("write");
        std::fs::write(root.join("real.toml"), NORD).expect("write");
        symlink(root.join("real.toml"), dir.join("linked.toml")).expect("symlink");
        let made = std::process::Command::new("mkfifo")
            .arg(dir.join("pipe.toml"))
            .status()
            .expect("run mkfifo");
        assert!(made.success(), "mkfifo failed");
        symlink("/dev/zero", dir.join("zero.toml")).expect("symlink");
        symlink(&root, dir.join("dirlink.toml")).expect("symlink");
        std::fs::create_dir(dir.join("sub.toml")).expect("subfolder");
        std::fs::write(dir.join(OsStr::from_bytes(b"\xffbad.toml")), NORD).expect("write");
        std::fs::write(dir.join("half.toml"), "foreground = \"#ffffff\"\n").expect("write");

        let ops = CountingOps::default();
        let start = std::time::Instant::now();
        let (lib, warnings) = read_folder_with(&ops, &dir, &ThemeLibrary::default());
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "nothing blocked"
        );
        assert_eq!(lib.len(), 2);
        assert!(lib.get("nord").is_some() && lib.get("linked").is_some());
        assert_eq!(
            ops.reopened.load(std::sync::atomic::Ordering::SeqCst),
            3,
            "nord, linked, half"
        );
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].to_string().starts_with("[themes] half.toml: "),
            "{}",
            warnings[0]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A half-saved theme keeps its last good version; a deleted one leaves the library.
    #[test]
    fn a_half_saved_theme_keeps_its_last_good_version() {
        let dir = scratch("half");
        std::fs::write(dir.join("nord.toml"), NORD).expect("write");
        let (good, _) = read_folder(&dir, &ThemeLibrary::default());
        std::fs::write(dir.join("nord.toml"), &NORD[..NORD.len() / 2]).expect("truncate");
        let (kept, warnings) = read_folder(&dir, &good);
        assert_eq!(
            (kept == good, warnings.len()),
            (true, 1),
            "the last good nord stays"
        );
        std::fs::remove_file(dir.join("nord.toml")).expect("delete");
        assert!(
            read_folder(&dir, &kept).0.is_empty(),
            "deletion is not a failed read"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The folder appearing, a file in it, the folder vanishing and coming back each raise
    /// one debounced call on the starting thread's context; dropping the watcher stops them.
    #[test]
    fn the_watcher_follows_themes_appearing_changing_and_vanishing() {
        use std::cell::Cell;
        use std::rc::Rc;
        use std::time::{Duration, Instant};
        let config = scratch("watch");
        let themes = config.join("themes");
        let ctx = glib::MainContext::new();
        ctx.with_thread_default(|| {
            let calls = Rc::new(Cell::new(0_usize));
            let watcher = ThemeWatcher::start_in(&config, {
                let calls = Rc::clone(&calls);
                move || calls.set(calls.get() + 1)
            })
            .expect("the config folder is watched");
            // Iterates the context until a call arrives after `step` (5 s at most).
            let called_after = |step: &dyn Fn()| {
                let seen = calls.get();
                step();
                let deadline = Instant::now() + Duration::from_secs(5);
                while calls.get() == seen && Instant::now() < deadline {
                    ctx.iteration(false);
                    std::thread::sleep(Duration::from_millis(5));
                }
                calls.get() > seen
            };
            assert!(
                called_after(&|| std::fs::create_dir(&themes).expect("themes/")),
                "appearing"
            );
            assert!(
                called_after(&|| std::fs::write(themes.join("nord.toml"), NORD).expect("write")),
                "a file in a folder created after the start"
            );
            assert!(
                called_after(&|| std::fs::remove_dir_all(&themes).expect("rm")),
                "vanishing"
            );
            assert!(
                called_after(&|| std::fs::create_dir(&themes).expect("again")),
                "coming back"
            );
            let id = watcher.id;
            drop(watcher);
            // `post` runs a callback only while its id is registered, so a forgotten id
            // cannot be called, however late an event arrives.
            assert!(
                CALLBACKS.with(|callbacks| !callbacks.borrow().contains_key(&id)),
                "the dropped watcher's callback is forgotten"
            );
            // And the events that follow still reach nothing: a window of four debounce
            // periods instead of the 5 s the positive steps above are allowed.
            let seen = calls.get();
            std::fs::write(themes.join("x.toml"), NORD).expect("write");
            let end = Instant::now() + DEBOUNCE * 4;
            while Instant::now() < end {
                ctx.iteration(false);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(calls.get(), seen, "nothing after the drop");
        })
        .expect("a thread-default context");
        let _ = std::fs::remove_dir_all(&config);
    }

    /// Adversary: 1001 theme files → the first 1000 by name are read, one warning.
    #[test]
    fn theme_folder_adversary_1001_files_read_1000_with_one_warning() {
        let dir = scratch("many");
        for i in 0..=MAX_THEME_FILES {
            std::fs::write(dir.join(format!("t{i:04}.toml")), NORD).expect("write");
        }
        let (lib, warnings) = read_folder(&dir, &ThemeLibrary::default());
        assert_eq!(lib.len(), MAX_THEME_FILES);
        assert!(lib.get("t1000").is_none());
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
