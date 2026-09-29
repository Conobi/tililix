//! Tililix — a tiling terminal emulator for Linux.
//!
//! GTK4/libadwaita application entry point. Initialises logging,
//! creates the [`Application`], and hands control to the GLib main loop.

mod application;
mod cli_client;
mod cli_ops;
mod cli_server;
mod config_watcher;
mod context_menu;
mod dnd;
pub mod input;
mod keybinds;
mod logging;
mod pane_launch;
mod preferences;
mod profile_picker;
mod reconcile;
pub mod renderer;
mod runtime;
mod session;
mod shortcuts_window;
mod tab_bar;
mod terminal_widget;
#[cfg(test)]
mod test_display;
pub mod url_detector;
mod window;
use gio::prelude::*;

/// Entry point for the Tililix terminal emulator.
///
/// Installs the unified logger, constructs the application, and runs
/// the GLib main loop. CLI arguments are forwarded to GApplication
/// for standard handling (e.g. `--help`, remote activation).
fn main() -> glib::ExitCode {
    logging::init();
    log::info!("starting Tililix");

    // Register bundled SVG icons (compiled into the binary by build.rs).
    gio::resources_register_include!("tililix.gresource")
        .expect("failed to register bundled resources");

    let app = application::Application::new(gio::ApplicationFlags::FLAGS_NONE);
    app.run()
}
