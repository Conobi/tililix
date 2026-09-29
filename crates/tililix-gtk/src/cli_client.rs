//! The client half of `Cli1`: calls a running instance over the session bus.
//!
//! No GTK here: a verb never initialises GTK or starts the GUI.

use std::path::Path;

use glib::prelude::*;
use tililix_core::cli::SpawnOpts;

/// The object path GApplication exports for `app_id`: dots become slashes, dashes underscores.
pub(crate) fn object_path(app_id: &str) -> String {
    format!("/{}", app_id.replace('.', "/").replace('-', "_"))
}

/// Encodes spawn options as `Cli1`'s `a{sv}`. `caller_cwd` rides along so the
/// instance can fall back to it after the profile's directory.
pub(crate) fn encode_opts(opts: &SpawnOpts, caller_cwd: Option<&Path>) -> glib::Variant {
    let dict = glib::VariantDict::new(None);
    if let Some(argv) = &opts.argv {
        dict.insert_value("argv", &argv.to_variant());
    }
    if let Some(cwd) = &opts.cwd {
        dict.insert_value("cwd", &cwd.as_os_str().to_variant());
    }
    if let Some(cwd) = caller_cwd {
        dict.insert_value("caller_cwd", &cwd.as_os_str().to_variant());
    }
    if let Some(profile) = &opts.profile {
        dict.insert_value("profile", &profile.to_variant());
    }
    if let Some(title) = &opts.title {
        dict.insert_value("title", &title.to_variant());
    }
    dict.end()
}
