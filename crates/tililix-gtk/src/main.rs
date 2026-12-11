//! Tililix — a tiling terminal emulator for Linux.
//!
//! Entry point. A shell completion request (`COMPLETE=<shell>`) is answered
//! first. Then the command line is parsed before any GTK or D-Bus code runs:
//! help, version and usage errors exit at once, offline verbs read the config
//! file and print, and bare `tililix` forwards to a running instance or
//! becomes one.

#![deny(unsafe_code)]

mod about_dialog;
mod accent;
mod application;
mod atomic_file;
#[cfg(feature = "bench")]
mod bench;
mod bidi;
mod cli_client;
mod cli_ops;
mod cli_server;
mod close_confirm;
mod completion;
mod compositor_blur;
mod config_save;
mod config_watcher;
mod context_menu;
mod cycle_keys;
mod default_terminal;
mod desktop_notify;
mod desktop_sink;
mod dialog_preview;
mod dnd;
mod event_sound;
#[allow(unsafe_code)]
mod ffi;
mod find_card;
mod first_run;
mod font_catalog;
mod font_request;
mod gl_context;
mod host_mode;
pub mod input;
mod kbd;
mod keybinds;
mod launcher_env;
mod link_open;
mod logging;
mod menu_row;
mod notifications;
mod pane_launch;
mod pane_status;
mod pane_surface;
mod preferences;
mod presenter;
mod priority;
mod profile_picker;
mod reconcile;
mod scoped_css;
mod search_spinner;
mod shader_inputs;
mod shader_library;
mod shader_loader;
mod shaders;
mod shipped_files;
mod shortcuts_window;
mod sound_picker;
mod subscribers;
mod switcher_card;
#[cfg(test)]
#[path = "../symbolic_icons.rs"]
mod symbolic_icons;
mod tab;
mod tab_bar;
mod tab_rename;
mod terminal_widget;
#[cfg(test)]
mod test_display;
mod theme_folder;
mod theme_swatch;
mod toast;
pub mod url_detector;
mod window;

use std::process::ExitCode;

use gio::prelude::*;
use tililix_core::cli::offline::{self, ConfigSource};
use tililix_core::cli::{self, Invocation, SpawnOpts};

/// What `tililix --no-shaders` says when Tililix is already running (it only acts at startup).
const ALREADY_RUNNING: &str = "Tililix is already running; close every Tililix window, then run tililix --no-shaders to start without shaders.";

/// `--no-shaders` while an instance owns the app name on `bus`: refused, the running instance
/// is left alone.
fn no_shaders_refused(bus: &gio::DBusConnection, no_shaders: bool) -> bool {
    no_shaders && cli_client::instance_running(bus)
}

/// Prints the refusal on stderr; exit 1.
fn refuse_no_shaders() -> ExitCode {
    eprintln!("{}", cli_client::stderr_paint().error(ALREADY_RUNNING));
    ExitCode::from(1)
}

/// Answers a completion request, or parses argv and dispatches: usage,
/// offline verb, bare launch, or online verb.
fn main() -> ExitCode {
    completion::complete_if_asked();
    let pane = std::env::var_os(tililix_core::child_env::PANE_VAR);
    let invocation = match cli::parse(std::env::args_os().collect(), pane.as_deref()) {
        Ok(invocation) => invocation,
        Err(usage) => return print_usage(&usage),
    };
    match invocation {
        Invocation::Open { spawn, no_shaders } => launch(spawn, no_shaders),
        Invocation::Check => check(),
        Invocation::Completions { shell } => completion::print_registration(shell),
        Invocation::Man => {
            print!("{}", cli::man::render());
            ExitCode::SUCCESS
        }
        Invocation::List { what, json } => {
            // Only the scheme listing reads the themes folder.
            let themes = if what == cli::ListWhat::Schemes {
                offline_themes().0
            } else {
                tililix_core::ThemeLibrary::default()
            };
            match offline::list(
                &offline_config(),
                &themes,
                what,
                json,
                cli_client::stdout_paint(),
            ) {
                Some(out) => {
                    print!("{out}");
                    ExitCode::SUCCESS
                }
                None => online(Invocation::List { what, json }),
            }
        }
        other => online(other),
    }
}

/// Runs a verb that needs a running instance; none (or no session bus) → exit 3.
fn online(invocation: Invocation) -> ExitCode {
    cli_client::run(invocation)
}

/// Prints help or version on stdout (exit 0), or a usage error on stderr (exit 2).
fn print_usage(usage: &cli::Usage) -> ExitCode {
    if usage.code == 0 {
        print!("{}", usage.output(cli_client::stdout_paint()));
    } else {
        eprint!("{}", usage.output(cli_client::stderr_paint()));
    }
    ExitCode::from(usage.code)
}

/// Reads the config file for the offline verbs, without logging anything.
fn config_source() -> ConfigSource {
    match std::fs::read(config_watcher::config_path()) {
        Ok(bytes) => String::from_utf8(bytes).map_or_else(
            |_| ConfigSource::Unreadable("not valid UTF-8".into()),
            ConfigSource::Text,
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ConfigSource::Missing,
        Err(e) => ConfigSource::Unreadable(e.to_string()),
    }
}

/// The config as the instance would load it (defaults when absent or unreadable).
fn offline_config() -> tililix_core::Config {
    match config_source() {
        ConfigSource::Text(text) => tililix_core::Config::from_toml(&text).0,
        ConfigSource::Missing | ConfigSource::Unreadable(_) => tililix_core::Config::default(),
    }
}

/// The themes folder as the instance would read it, without logging; never creates it.
fn offline_themes() -> (tililix_core::ThemeLibrary, Vec<tililix_core::ConfigWarning>) {
    theme_folder::read_folder(
        &theme_folder::themes_dir(),
        &tililix_core::ThemeLibrary::default(),
    )
}

/// `tililix check`: the config file and the themes folder, both read only; problems on
/// stderr, then the verdict (stdout when everything passes, stderr when something fails);
/// exit 1 on any error.
fn check() -> ExitCode {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let path = offline::display_path(&config_watcher::config_path(), home.as_deref());
    let (themes, theme_warnings) = offline_themes();
    let report = offline::check(
        &path,
        config_source(),
        &themes,
        &theme_warnings,
        cli_client::stdout_paint(),
        cli_client::stderr_paint(),
    );
    for line in &report.problems {
        eprintln!("{line}");
    }
    if report.code == 0 {
        println!("{}", report.verdict);
    } else {
        eprintln!("{}", report.verdict);
    }
    ExitCode::from(report.code)
}

/// Bare `tililix`: forwards to a running instance, or becomes the instance.
///
/// A running instance (its name has an owner) gets the request over a plain
/// bus connection with `OpenWindow`; no `Application` is built for that. No
/// session bus → a standalone `NON_UNIQUE` instance (verbs then exit 3).
/// Otherwise `register()` picks one primary even when two start at once; the
/// loser forwards like any client. The primary validates
/// the request before any window exists (failure → exit 1), then runs with
/// only `argv[0]` so GOption never sees, or strips, our arguments.
///
/// The locale is set from the environment first, then desktop GL is asked of
/// GDK, while no thread exists yet: logging, the session bus (GDBus's worker
/// thread) and GTK all start after them. GTK's own `setlocale` is turned off
/// unless ours was refused, so the locale is set once.
///
/// `--no-shaders` starts this process without shaders; with an instance running it prints
/// one line and exits 1. Without a session bus the instance is always separate, so it simply
/// starts without shaders.
fn launch(mut opts: SpawnOpts, no_shaders: bool) -> ExitCode {
    let started = std::time::Instant::now();
    let i18n = tililix_i18n::init(dev_catalogues());
    let i18n_time = started.elapsed();
    if !matches!(i18n.locale, tililix_i18n::LocaleOutcome::Refused { .. }) {
        gtk4::disable_setlocale();
    }
    launcher_env::prefer_desktop_gl();
    tililix_vt::set_xtversion(Box::leak(
        tililix_core::version::xtversion().into_boxed_str(),
    ));
    logging::init();
    if let Some(line) = i18n.warning() {
        log::warn!("{line}");
    }
    log::debug!("i18n: {i18n:?} in {i18n_time:?}");
    gio::resources_register_include!("tililix.gresource")
        .expect("failed to register bundled resources");

    let bus = cli_client::session_bus().ok();
    if let Some(bus) = bus.as_ref() {
        if no_shaders_refused(bus, no_shaders) {
            return refuse_no_shaders();
        }
        if cli_client::instance_running(bus) {
            return cli_client::open_window(bus, opts);
        }
    }
    let flags = match bus {
        Some(_) => gio::ApplicationFlags::FLAGS_NONE,
        None => gio::ApplicationFlags::NON_UNIQUE,
    };
    let app = application::Application::new(flags);
    if let Err(e) = app.register(None::<&gio::Cancellable>) {
        let message = format!("cannot start Tililix: {e}");
        eprintln!("{}", cli_client::stderr_paint().error(message));
        return ExitCode::from(1);
    }
    if let (true, Some(bus)) = (app.is_remote(), bus.as_ref()) {
        // Another launch became primary between the owner check and
        // `register()`. `startup` never ran here, so this process exported
        // nothing of ours; forward like any client. Dropping a registered
        // GApplication that never ran makes GLib warn on stderr, and the
        // process exits right away, so its finalizer is skipped.
        if no_shaders {
            std::mem::forget(app);
            return refuse_no_shaders();
        }
        let code = cli_client::open_window(bus, opts);
        std::mem::forget(app);
        return code;
    }

    let here = match cli_client::absolutize(&mut opts) {
        Ok(here) => here,
        Err(e) => return e.report(),
    };
    match cli_ops::prepare(&app, &opts, here.as_deref(), None) {
        Ok(request) => app.set_startup_request(request),
        Err(e) => {
            eprintln!("{}", cli_client::stderr_paint().error(e));
            return ExitCode::from(1);
        }
    }
    app.set_launch_kind(first_run::LaunchKind::of(&opts));
    app.set_shaders_disabled(no_shaders);
    #[cfg(feature = "bench")]
    {
        bench::init();
        // The bench runner stops an instance with SIGTERM. Quitting instead of
        // dying lets `run_with_args` return, so the log is flushed below.
        let quitting = app.clone();
        let _sigterm =
            glib_unix::unix_signal_add_local_once(libc::SIGTERM, move || quitting.quit());
    }
    let code = app.run_with_args(&["tililix"]);
    gl_context::drop_app_gl();
    #[cfg(feature = "bench")]
    bench::flush();
    ExitCode::from(exit_status(&app, code))
}

/// The build's own `$OUT_DIR/locale`, so `cargo run` is translated without an install step:
/// debug builds only. A release binary may run on another machine, where that baked-in path
/// could name a directory anyone can create; it reads installed catalogues only.
#[cfg(debug_assertions)]
fn dev_catalogues() -> Option<&'static std::path::Path> {
    option_env!("TILILIX_DEV_LOCALEDIR").map(std::path::Path::new)
}

/// None: see the debug build's `dev_catalogues`.
#[cfg(not(debug_assertions))]
fn dev_catalogues() -> Option<&'static std::path::Path> {
    None
}

/// The process status of a finished run: 1 when the instance quit because
/// OpenGL is unusable, else GApplication's own status.
fn exit_status(app: &application::Application, run: glib::ExitCode) -> u8 {
    if app.gl_unavailable() {
        1
    } else {
        run.get()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_debug_builds_read_the_build_dirs_catalogues() {
        assert_eq!(super::dev_catalogues().is_some(), cfg!(debug_assertions));
    }

    /// A second connection plays the running instance on a private bus. Run via
    /// `scripts/bus-test.sh`.
    mod bus_tests {
        use gio::prelude::*;

        /// A connection to the private bus `scripts/bus-test.sh` started.
        fn private_bus() -> gio::DBusConnection {
            assert_eq!(
                std::env::var("TILILIX_TEST_BUS").as_deref(),
                Ok("1"),
                "D-Bus tests run only through scripts/bus-test.sh, on a private bus"
            );
            let address = std::env::var("DBUS_SESSION_BUS_ADDRESS")
                .expect("dbus-run-session sets the bus address");
            gio::DBusConnection::for_address_sync(
                &address,
                gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                    | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
                None,
                gio::Cancellable::NONE,
            )
            .expect("connect to the private bus")
        }

        #[test]
        #[ignore = "needs a private session bus; run via scripts/bus-test.sh"]
        fn no_shaders_refused_while_running() {
            let client = private_bus();
            assert!(
                !crate::no_shaders_refused(&client, true),
                "nobody owns the name yet"
            );
            let owner = private_bus();
            owner
                .call_sync(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "RequestName",
                    Some(&(crate::application::app_id(), 4u32).to_variant()),
                    Some(glib::VariantTy::new("(u)").expect("valid type string")),
                    gio::DBusCallFlags::NONE,
                    -1,
                    gio::Cancellable::NONE,
                )
                .expect("own the app name");
            assert!(
                crate::no_shaders_refused(&client, true),
                "a running instance refuses it"
            );
            assert!(
                !crate::no_shaders_refused(&client, false),
                "a normal launch forwards"
            );
            assert_eq!(
                crate::ALREADY_RUNNING,
                "Tililix is already running; close every Tililix window, then run tililix --no-shaders to start without shaders."
            );
        }
    }
}
