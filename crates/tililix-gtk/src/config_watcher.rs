//! Config file watching, loading, and hot-reload dispatch.
//!
//! Owns a `notify::RecommendedWatcher` on the config directory and a
//! debounce thread. On file change, pokes the GTK main thread via
//! `glib::idle_add_once()` to trigger `Application::reload_config()`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gio::prelude::*;
use tililix_core::{Config, ConfigWarning};

/// Returns the config directory path (`$XDG_CONFIG_HOME/tililix`).
pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string()))
                .join(".config")
        })
        .join("tililix")
}

/// Returns the config file path (`config_dir()/config.toml`).
pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

/// Load config from a file path.
///
/// Returns `Some((config, warnings))` when the file exists and is readable.
/// Returns `None` when the file does not exist — callers use this to
/// distinguish "no file" (keep current config on hot-reload) from "file
/// exists but has errors" (fall back to defaults).
/// Non-UTF-8 files and other I/O errors return `Some` with all defaults.
pub fn load_config_file(path: &std::path::Path) -> Option<(Config, Vec<ConfigWarning>)> {
    match std::fs::read_to_string(path) {
        Ok(contents) => {
            let (config, warnings) = Config::from_toml(&contents);
            for w in &warnings {
                log::warn!("config: {w:?}");
            }
            Some((config, warnings))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            log::info!("no config file at {}, using defaults", path.display());
            None
        }
        Err(e) => {
            log::warn!(
                "failed to read config file {}: {e}, using defaults",
                path.display()
            );
            Some((Config::default(), Vec::new()))
        }
    }
}

/// Computes a u64 hash of the given string content.
fn content_hash(content: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    hasher.finish()
}

/// Watches the config file for changes and signals the GTK main thread.
///
/// The `notify` watcher fires events on a background thread. A debounce
/// thread coalesces rapid writes (100ms), then forwards a single reload
/// signal to the GTK main thread via `glib::idle_add_once()`.
///
/// The actual config reload logic lives in `Application::reload_config()` —
/// this struct only handles the file-system watching and debounce.
///
/// `last_written_hash` records the content hash of the most recent
/// UI-initiated write (via `mark_self_write()`). When the debounce thread
/// sees a file-system event, it compares the file's current content hash
/// against this value: a match means the change is our own write echoing
/// back through `notify`, so the reload is skipped to avoid a write→watch→
/// reload loop.
pub struct ConfigWatcher {
    _watcher: notify::RecommendedWatcher,
    _debounce_thread: std::thread::JoinHandle<()>,
    last_written_hash: Arc<Mutex<Option<u64>>>,
}

impl ConfigWatcher {
    /// Records the hash of a UI-initiated config write.
    ///
    /// The next watcher event whose file content matches this hash
    /// will skip reload, preventing a write→watch→reload loop.
    pub fn mark_self_write(&self, content: &str) {
        *self.last_written_hash.lock().expect("hash lock poisoned") = Some(content_hash(content));
    }

    /// Start watching the config file for changes.
    ///
    /// Returns `None` if the parent directory cannot be watched (e.g.,
    /// it doesn't exist and can't be resolved). The application still
    /// works — it just won't hot-reload.
    pub fn start() -> Option<Self> {
        use notify::{RecursiveMode, Watcher};

        let path = config_path();

        // Resolve symlinks so we watch the real parent directory.
        let resolved = path.canonicalize().unwrap_or_else(|_| path.clone());
        let watch_dir = resolved.parent()?.to_path_buf();
        let filename = resolved.file_name()?.to_os_string();

        let (tx, rx) = mpsc::channel::<()>();

        let mut watcher =
            notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
                let Ok(event) = res else { return };
                // Only events that can change the file's contents count:
                // reading it (an editor opening it, a tool polling it)
                // raises inotify access events, and reloading on those
                // would replace unsaved in-memory profile edits with the
                // stale file before the debounced write-back lands.
                let changes_contents = matches!(
                    event.kind,
                    notify::EventKind::Any
                        | notify::EventKind::Create(_)
                        | notify::EventKind::Modify(_)
                        | notify::EventKind::Remove(_)
                );
                let dominated = event
                    .paths
                    .iter()
                    .any(|p| p.file_name().is_some_and(|n| n == filename));
                if changes_contents && dominated {
                    let _ = tx.send(());
                }
            })
            .ok()?;

        if let Err(e) = watcher.watch(&watch_dir, RecursiveMode::NonRecursive) {
            log::warn!(
                "failed to watch config directory {}: {e}",
                watch_dir.display()
            );
            return None;
        }

        log::info!("watching config at {}", resolved.display());

        let last_written_hash: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
        let last_written_hash_thread = Arc::clone(&last_written_hash);

        // Debounce thread: waits for the first event, then drains
        // additional events within 100ms before signaling the main thread.
        let debounce_thread = std::thread::Builder::new()
            .name("config-debounce".to_string())
            .spawn(move || {
                while rx.recv().is_ok() {
                    std::thread::sleep(Duration::from_millis(100));
                    while rx.try_recv().is_ok() {}

                    // If this change matches a UI-initiated write we
                    // recorded via `mark_self_write()`, it's our own write
                    // echoing back through `notify` — skip the reload to
                    // avoid a write→watch→reload loop.
                    if let Ok(contents) = std::fs::read_to_string(&resolved) {
                        let hash = content_hash(&contents);
                        let mut last = last_written_hash_thread.lock().expect("hash lock poisoned");
                        if *last == Some(hash) {
                            *last = None;
                            continue;
                        }
                    }

                    glib::idle_add_once(|| {
                        if let Some(app) = gio::Application::default() {
                            if let Ok(app) = app.downcast::<crate::application::Application>() {
                                app.reload_config();
                            }
                        }
                    });
                }
            })
            .expect("failed to spawn config debounce thread");

        Some(ConfigWatcher {
            _watcher: watcher,
            _debounce_thread: debounce_thread,
            last_written_hash,
        })
    }
}
