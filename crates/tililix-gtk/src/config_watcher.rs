//! Config file watching, loading, and hot-reload dispatch.
//!
//! Owns a `notify::RecommendedWatcher` on the config directory and a
//! debounce thread. On file change, pokes the GTK main thread via
//! `glib::idle_add_once()` to trigger `Application::reload_config()`.

// Functions are public API for upcoming watcher and reload tasks.
#![allow(dead_code)]

use std::path::PathBuf;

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

/// Load config from a file path, returning defaults on any I/O error.
///
/// Missing files produce all defaults with no warnings. Non-UTF-8 files
/// produce a warning and all defaults.
pub fn load_config_file(path: &std::path::Path) -> (Config, Vec<ConfigWarning>) {
    match std::fs::read_to_string(path) {
        Ok(contents) => {
            let (config, warnings) = Config::from_toml(&contents);
            for w in &warnings {
                log::warn!("config: {w:?}");
            }
            (config, warnings)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            log::info!("no config file at {}, using defaults", path.display());
            (Config::default(), Vec::new())
        }
        Err(e) => {
            log::warn!(
                "failed to read config file {}: {e}, using defaults",
                path.display()
            );
            (Config::default(), Vec::new())
        }
    }
}
