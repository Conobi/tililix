//! Tililix — a tiling terminal emulator for Linux.
//!
//! Entry point. A shell completion request (`COMPLETE=<shell>`) is answered
//! first. Then the command line is parsed before any GTK or D-Bus code runs:
//! help, version and usage errors exit at once, offline verbs read the config
//! file and print, and bare `tililix` forwards to a running instance or
//! becomes one.

mod accent;
mod application;
#[cfg(feature = "bench")]
mod bench;
mod cli_client;
mod cli_ops;
mod cli_server;
mod completion;
mod config_save;
mod config_watcher;
mod context_menu;
mod desktop_notify;
mod desktop_sink;
mod dnd;
mod event_sound;
mod ffi;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the terminal widget draws through it once the GL path is wired"
    )
)]
mod gl_context;
pub mod input;
mod keybinds;
mod logging;
mod notifications;
mod pane_launch;
mod pane_status;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the terminal widget becomes one once the GL path is wired"
    )
)]
mod pane_surface;
mod preferences;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the terminal widget draws through it once the GL path is wired"
    )
)]
mod presenter;
mod priority;
mod profile_picker;
mod reconcile;
pub mod renderer;
mod scoped_css;
mod shortcuts_window;
mod sound_picker;
mod tab;
mod tab_bar;
mod tab_rename;
mod terminal_widget;
#[cfg(test)]
mod test_display;
mod toast;
pub mod url_detector;
mod window;

use std::process::ExitCode;

use gio::prelude::*;
use tililix_core::cli::offline::{self, ConfigSource};
use tililix_core::cli::{self, Invocation, SpawnOpts};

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
        Invocation::Open(opts) => launch(opts),
        Invocation::Check => check(),
        Invocation::Completions { shell } => completion::print_registration(shell),
        Invocation::Man => {
            print!("{}", cli::man::render());
            ExitCode::SUCCESS
        }
        Invocation::List { what, json } => {
            match offline::list(&offline_config(), what, json, cli_client::stdout_paint()) {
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

/// `tililix check`: problems on stderr, then the verdict (stdout when the
/// file passes, stderr when it fails); exit 1 on any error.
fn check() -> ExitCode {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let path = offline::display_path(&config_watcher::config_path(), home.as_deref());
    let report = offline::check(
        &path,
        config_source(),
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
fn launch(mut opts: SpawnOpts) -> ExitCode {
    logging::init();
    gio::resources_register_include!("tililix.gresource")
        .expect("failed to register bundled resources");

    let bus = cli_client::session_bus().ok();
    if let Some(bus) = bus.as_ref().filter(|bus| cli_client::instance_running(bus)) {
        return cli_client::open_window(bus, opts);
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
    #[cfg(feature = "bench")]
    {
        bench::init();
        // The bench runner stops an instance with SIGTERM. Quitting instead of
        // dying lets `run_with_args` return, so the log is flushed below.
        let quitting = app.clone();
        let _sigterm = glib::unix_signal_add_local_once(libc::SIGTERM, move || quitting.quit());
    }
    let code = app.run_with_args(&["tililix"]);
    #[cfg(feature = "bench")]
    bench::flush();
    ExitCode::from(exit_status(&app, code))
}

/// The process status of a finished run: 1 when the instance quit because
/// OpenGL is unusable, else GApplication's own status.
fn exit_status(app: &application::Application, run: glib::ExitCode) -> u8 {
    if app.gl_unavailable() {
        1
    } else {
        u8::try_from(run.value()).unwrap_or(1)
    }
}
