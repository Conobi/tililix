//! The client half of `Cli1`: calls a running instance over the session bus.
//!
//! No GTK here: a verb never initialises GTK or starts the GUI.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use glib::prelude::*;
use tililix_core::cli::request::ERROR_PREFIX;
use tililix_core::cli::SpawnOpts;

use crate::cli_server::INTERFACE;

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

/// How a call failed, which decides the exit code.
#[derive(Debug)]
pub(crate) enum CallError {
    /// No instance owns the bus name, or there is no session bus: exit 3.
    NotRunning,
    /// The name has an owner that has not exported `Cli1` yet (it is still
    /// starting up): worth retrying, then reported like `NotRunning`.
    NotReady,
    /// The instance refused or the call failed: exit 1 with this message.
    Failed(String),
}

impl CallError {
    /// Prints the error on stderr and returns its exit code.
    pub(crate) fn report(&self) -> ExitCode {
        match self {
            CallError::NotRunning | CallError::NotReady => {
                eprintln!("error: Tililix is not running");
                ExitCode::from(3)
            }
            CallError::Failed(message) => {
                eprintln!("error: {message}");
                ExitCode::from(1)
            }
        }
    }
}

/// The session bus, or `NotRunning` when there is none.
pub(crate) fn session_bus() -> Result<gio::DBusConnection, CallError> {
    gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>)
        .map_err(|_| CallError::NotRunning)
}

/// How many times [`open_window`] tries an instance that is still starting up.
const READY_TRIES: u32 = 40;
/// The pause between those tries (40 × 50 ms ≈ 2 s in all).
const READY_PAUSE: Duration = Duration::from_millis(50);

/// Whether a process owns our app id on `bus`, i.e. an instance is running
/// (or starting). Asks the bus itself, so no `Application` is built: a
/// forwarding client never exports anything.
pub(crate) fn instance_running(bus: &gio::DBusConnection) -> bool {
    bus.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        Some(&(crate::application::app_id(),).to_variant()),
        Some(glib::VariantTy::new("(b)").expect("valid type string")),
        gio::DBusCallFlags::NONE,
        -1,
        None::<&gio::Cancellable>,
    )
    .ok()
    .and_then(|reply| reply.child_value(0).get::<bool>())
    .unwrap_or(false)
}

/// Runs `attempt` until it stops failing with `NotReady`, at most `tries`
/// times with `pause` in between; returns the last result.
fn until_ready<T>(
    mut attempt: impl FnMut() -> Result<T, CallError>,
    tries: u32,
    pause: Duration,
) -> Result<T, CallError> {
    for _ in 1..tries {
        match attempt() {
            Err(CallError::NotReady) => std::thread::sleep(pause),
            done => return done,
        }
    }
    attempt()
}

/// Calls `method` on the instance that owns our app id, never auto-starting one.
pub(crate) fn call(
    bus: &gio::DBusConnection,
    method: &str,
    params: &glib::Variant,
) -> Result<glib::Variant, CallError> {
    let app_id = crate::application::app_id();
    bus.call_sync(
        Some(&app_id),
        &object_path(&app_id),
        INTERFACE,
        method,
        Some(params),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        -1,
        None::<&gio::Cancellable>,
    )
    .map_err(classify)
}

/// Maps a failed call: nobody owns the name → `NotRunning`; an owner without
/// `Cli1` yet → `NotReady`; our typed errors keep only their message (the
/// D-Bus error name is stripped).
fn classify(mut error: glib::Error) -> CallError {
    if error.matches(gio::DBusError::ServiceUnknown)
        || error.matches(gio::DBusError::NameHasNoOwner)
    {
        return CallError::NotRunning;
    }
    if error.matches(gio::DBusError::UnknownMethod)
        || error.matches(gio::DBusError::UnknownObject)
        || error.matches(gio::DBusError::UnknownInterface)
    {
        return CallError::NotReady;
    }
    if gio::DBusError::remote_error(&error).is_some_and(|name| name.starts_with(ERROR_PREFIX)) {
        gio::DBusError::strip_remote_error(&mut error);
    }
    CallError::Failed(error.message().to_owned())
}

/// Makes a relative `--cwd` absolute against this process's directory, and
/// returns that directory (sent as the caller's cwd; `None` if it is gone).
pub(crate) fn absolutize(opts: &mut SpawnOpts) -> Result<Option<PathBuf>, CallError> {
    let here = std::env::current_dir().ok();
    if let Some(cwd) = opts.cwd.as_mut().filter(|cwd| cwd.is_relative()) {
        let base = here.as_ref().ok_or_else(|| {
            CallError::Failed("cannot resolve --cwd: the current directory is gone".into())
        })?;
        *cwd = base.join(&*cwd);
    }
    Ok(here)
}

/// Bare `tililix` with an instance running: asks it for a window; prints
/// nothing on success. An instance still starting up is retried for about 2 s.
pub(crate) fn open_window(bus: &gio::DBusConnection, mut opts: SpawnOpts) -> ExitCode {
    let result = absolutize(&mut opts).and_then(|here| {
        let params = glib::Variant::tuple_from_iter([encode_opts(&opts, here.as_deref())]);
        until_ready(
            || call(bus, "OpenWindow", &params),
            READY_TRIES,
            READY_PAUSE,
        )
    });
    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => e.report(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_cwd_is_made_absolute_against_the_callers_directory() {
        let mut opts = SpawnOpts {
            cwd: Some(PathBuf::from("sub")),
            ..SpawnOpts::default()
        };
        let here = absolutize(&mut opts).expect("cwd exists");
        let here = here.expect("tests run in a directory");
        assert_eq!(opts.cwd, Some(here.join("sub")));
    }

    #[test]
    fn our_error_names_keep_only_their_message() {
        let e =
            gio::DBusError::new_for_dbus_error("dev.tililix.Tililix.Error.NoSuchPane", "no pane 7");
        assert!(matches!(classify(e), CallError::Failed(ref m) if m == "no pane 7"));
        let e =
            gio::DBusError::new_for_dbus_error("org.freedesktop.DBus.Error.ServiceUnknown", "x");
        assert!(matches!(classify(e), CallError::NotRunning));
    }

    #[test]
    fn an_instance_still_starting_is_retried_then_given_up_on() {
        let mut calls = 0;
        let got = until_ready(
            || {
                calls += 1;
                if calls < 3 {
                    Err(CallError::NotReady)
                } else {
                    Ok(calls)
                }
            },
            5,
            Duration::ZERO,
        );
        assert!(matches!(got, Ok(3)));

        let mut calls = 0;
        let got: Result<(), _> = until_ready(
            || {
                calls += 1;
                Err(CallError::NotReady)
            },
            4,
            Duration::ZERO,
        );
        assert!(matches!(got, Err(CallError::NotReady)));
        assert_eq!(calls, 4);

        let mut calls = 0;
        let got: Result<(), _> = until_ready(
            || {
                calls += 1;
                Err(CallError::Failed("no".into()))
            },
            4,
            Duration::ZERO,
        );
        assert!(matches!(got, Err(CallError::Failed(_))));
        assert_eq!(calls, 1, "real failures are not retried");
    }

    #[test]
    fn a_missing_object_means_not_ready() {
        let e = gio::DBusError::new_for_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", "x");
        assert!(matches!(classify(e), CallError::NotReady));
    }
}
