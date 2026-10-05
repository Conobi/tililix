//! Event sounds (the bell's and the notification's), played through
//! libcanberra on one worker thread, as mutter, KDE and kitty play theirs.
//! Formats are Ogg Vorbis and PCM WAV only; nothing here is a general media
//! pipeline.
//!
//! This GTK-thread side decides whether a sound may play (the user's
//! switches, [`gates`]) and hands it to the worker, which checks files and
//! theme ids and owns the libcanberra context. This side never reads a file:
//! even the checks the preferences and the desktop post need run on the
//! worker and answer back on the GTK main context.

mod file;
mod gates;
mod theme;
mod worker;

#[cfg(test)]
pub(crate) mod test_files;

use std::cell::{OnceCell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use tililix_core::notify::sound_theme::{ThemeSound, FALLBACK_THEME};
use tililix_core::notify::{EventSound, FileStamp, PlayKind, SoundChoice, SoundUse};

pub(crate) use file::FileProblem;
use gates::{is_gnome, Gates, GnomeSettings};
use theme::ThemeFiles;
use worker::{Command, Drivers, Handle, Worker};

/// The GTK thread's handle on the worker, and the settings the gates read.
struct Player {
    worker: Handle,
    /// Opened on first use. `None` off GNOME or without its schemas.
    gnome: OnceCell<Option<GnomeSettings>>,
}

thread_local! {
    /// Set by [`install`]. `None` in unit tests, where nothing plays.
    static PLAYER: RefCell<Option<Rc<Player>>> = const { RefCell::new(None) };
    /// Custom notification files already reported as unusable.
    static WARNED: RefCell<HashSet<PathBuf>> = RefCell::new(HashSet::new());
}

/// Starts the worker and keeps its sound theme in step with
/// `gtk-sound-theme-name`. Call once, at startup, on the GTK thread.
pub(crate) fn install() {
    let theme = current_theme();
    let app_id = crate::application::app_id();
    let themes = ThemeFiles::for_session();
    let drivers = Drivers::for_session(|var| std::env::var_os(var).is_some());
    let worker = Handle::spawn(move || {
        Worker::canberra(crate::ffi::CANBERRA_SONAME, drivers, app_id, theme, themes)
    });
    let player = Rc::new(Player {
        worker,
        gnome: OnceCell::new(),
    });
    PLAYER.with(|p| *p.borrow_mut() = Some(player));
    if let Some(settings) = gtk4::Settings::default() {
        settings.connect_gtk_sound_theme_name_notify(|_| {
            with_player(|p| p.worker.send(Command::SetTheme(current_theme())));
        });
    }
}

/// `gtk-sound-theme-name`, or `freedesktop` when unset or before GTK
/// is initialised (unit tests).
fn current_theme() -> String {
    if !gtk4::is_initialized_main_thread() {
        return FALLBACK_THEME.to_owned();
    }
    gtk4::Settings::default()
        .and_then(|s| s.gtk_sound_theme_name())
        .map(|t| t.to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| FALLBACK_THEME.to_owned())
}

fn with_player(f: impl FnOnce(&Player)) {
    let player = PLAYER.with(|p| p.borrow().clone());
    if let Some(player) = player {
        f(&player);
    }
}

/// Plays `sound` for a bell or a notification, unless the user's switches
/// silence it. A [`PlayKind::Preview`] ignores them.
pub(crate) fn play(kind: PlayKind, sound: EventSound) {
    with_player(|p| {
        if kind != PlayKind::Preview && !p.gates().allow() {
            log::debug!("{kind:?} sound skipped: event sounds or banners are off");
            return;
        }
        p.worker.send(Command::Play { kind, sound });
    });
}

/// Plays `choice` now, whatever the switches say: the user asked to hear
/// it. The desktop bell rings on `widget`'s surface.
pub(crate) fn preview(choice: &SoundChoice, widget: &impl IsA<gtk4::Widget>) {
    if *choice == SoundChoice::DesktopBell {
        beep(widget);
    } else if let Some(sound) = EventSound::from_choice(choice) {
        play(PlayKind::Preview, sound);
    }
}

/// `gdk::Surface::beep()` on `widget`'s surface: the compositor applies the
/// user's bell settings.
pub(crate) fn beep(widget: &impl IsA<gtk4::Widget>) {
    if let Some(surface) = widget.native().and_then(|n| n.surface()) {
        surface.beep();
    }
}

/// How long a check may take before the caller stops waiting. The sound
/// thread can hang on a stuck sound server; nothing waits on it forever.
const CHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// Why a check brought no verdict on the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unanswered {
    TimedOut,
    /// No thread could run the check, or it went away mid-check.
    Unavailable,
}

impl From<Unanswered> for FileProblem {
    fn from(why: Unanswered) -> Self {
        match why {
            Unanswered::TimedOut => Self::CheckTimedOut,
            Unanswered::Unavailable => Self::CheckUnavailable,
        }
    }
}

/// Queues `command` on the sound worker; hands it back when the worker is
/// busy, gone or not installed (unit and display tests).
fn to_worker(command: Command) -> Result<(), Command> {
    match PLAYER.with(|p| p.borrow().clone()) {
        Some(player) => player.worker.try_send(command),
        None => Err(command),
    }
}

/// Runs a check off the GTK thread and resolves on it, within `timeout`:
/// on the worker through `send`, or, when `send` hands the command back,
/// as `fallback` on a short-lived thread.
async fn ask<T: Send + 'static>(
    send: impl FnOnce(Command) -> Result<(), Command>,
    command: impl FnOnce(tokio::sync::oneshot::Sender<T>) -> Command,
    fallback: impl FnOnce() -> T + Send + 'static,
    timeout: Duration,
) -> Result<T, Unanswered> {
    let (reply, answer) = tokio::sync::oneshot::channel();
    let answer = match send(command(reply)) {
        Ok(()) => answer,
        // The returned command drops its reply; the thread gets a new one.
        Err(_) => {
            let (reply, answer) = tokio::sync::oneshot::channel();
            std::thread::Builder::new()
                .name("tililix-sound-check".into())
                .spawn(move || {
                    let _ = reply.send(fallback());
                })
                .map_err(|e| {
                    log::debug!("cannot start a sound-file check: {e}");
                    Unanswered::Unavailable
                })?;
            answer
        }
    };
    match glib::future_with_timeout(timeout, answer).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(_)) => Err(Unanswered::Unavailable),
        Err(_) => Err(Unanswered::TimedOut),
    }
}

/// Checks a custom sound file (see [`ask`]) for the preferences.
pub(crate) async fn check_choice(path: PathBuf) -> Result<FileStamp, FileProblem> {
    check_choice_via(to_worker, path, CHECK_TIMEOUT).await
}

async fn check_choice_via(
    send: impl FnOnce(Command) -> Result<(), Command>,
    path: PathBuf,
    timeout: Duration,
) -> Result<FileStamp, FileProblem> {
    let fallback_path = path.clone();
    ask(
        send,
        |reply| Command::Check { path, reply },
        move || file::check_choice(&fallback_path),
        timeout,
    )
    .await
    .unwrap_or_else(|why| Err(why.into()))
}

/// A notification's sound after the checks that need the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resolved {
    pub sound: SoundChoice,
    /// Why a custom file was replaced by the default sound.
    pub problem: Option<FileProblem>,
}

/// What a notification's `sound` plays: an unusable file becomes the
/// default message sound, and a theme id the current theme lacks (or
/// disables) becomes `None`, so a server is asked for silence instead of a
/// sound-name it would not find.
pub(crate) fn resolve_notification_sound(
    sound: SoundChoice,
    check: impl Fn(&Path) -> Result<FileStamp, FileProblem>,
    in_theme: impl Fn(&str) -> bool,
) -> Resolved {
    let (sound, problem) = match sound {
        SoundChoice::File(path) => match check(&path) {
            Ok(_) => (SoundChoice::File(path), None),
            Err(problem) => (SoundUse::Notification.default_choice(), Some(problem)),
        },
        other => (other, None),
    };
    let sound = match sound {
        SoundChoice::Theme(id) if !in_theme(&id) => SoundChoice::None,
        other => other,
    };
    Resolved { sound, problem }
}

/// A notification's sound for a desktop post, resolved on the worker (see
/// [`resolve_notification_sound`]). Each unusable file is logged once.
/// Unchecked in time, a file becomes the default sound and a theme id is
/// kept, so a stuck sound thread never holds a post back.
pub(crate) async fn checked_notification_sound(sound: SoundChoice) -> SoundChoice {
    checked_notification_sound_via(to_worker, sound, CHECK_TIMEOUT).await
}

async fn checked_notification_sound_via(
    send: impl FnOnce(Command) -> Result<(), Command>,
    sound: SoundChoice,
    timeout: Duration,
) -> SoundChoice {
    if !matches!(sound, SoundChoice::Theme(_) | SoundChoice::File(_)) {
        return sound;
    }
    let (themes, theme) = (ThemeFiles::for_session(), current_theme());
    let asked = sound.clone();
    let answer = ask(
        send,
        |reply| Command::Resolve {
            sound: asked,
            reply,
        },
        {
            let sound = sound.clone();
            move || themes.resolve(&theme, sound)
        },
        timeout,
    )
    .await;
    let (resolved, problem) = match answer {
        Ok(Resolved { sound, problem }) => (sound, problem),
        Err(why) => match &sound {
            SoundChoice::File(_) => (
                SoundUse::Notification.default_choice(),
                Some(FileProblem::from(why)),
            ),
            _ => (sound.clone(), None),
        },
    };
    if let (SoundChoice::File(path), Some(problem)) = (&sound, problem) {
        if WARNED.with(|w| w.borrow_mut().insert(path.clone())) {
            log::warn!(
                "notification sound {}: {problem}; using the default sound",
                path.display()
            );
        }
    }
    if resolved == SoundChoice::None {
        log::debug!("notification sound {sound:?}: not in the sound theme; asking for silence");
    }
    resolved
}

/// The current sound theme's event sounds, listed afresh.
pub(crate) fn theme_sounds() -> Vec<ThemeSound> {
    ThemeFiles::for_session().list(&current_theme())
}

impl Player {
    fn gates(&self) -> Gates {
        let event_sounds =
            gtk4::Settings::default().is_some_and(|s| s.is_gtk_enable_event_sounds());
        let gnome = self.gnome.get_or_init(|| {
            let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
            is_gnome(desktop.as_deref())
                .then(|| GnomeSettings::open(&crate::application::app_id()))
                .flatten()
        });
        Gates {
            event_sounds,
            gnome: gnome.as_ref().map(GnomeSettings::read),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_files::{id3_mp3, ogg_vorbis, TempDir};
    use super::*;
    use std::cell::RefCell;

    const SHORT: Duration = Duration::from_millis(50);

    fn run<T>(future: impl std::future::Future<Output = T>) -> T {
        glib::MainContext::new().block_on(future)
    }

    /// A worker that takes the command and never answers.
    fn hung(kept: &RefCell<Vec<Command>>) -> impl FnOnce(Command) -> Result<(), Command> + '_ {
        move |command| {
            kept.borrow_mut().push(command);
            Ok(())
        }
    }

    #[test]
    fn a_check_that_never_answers_times_out() {
        let dir = TempDir::new();
        let ding = dir.write("ding.oga", &ogg_vorbis());
        let kept = RefCell::new(Vec::new());
        assert_eq!(
            run(check_choice_via(hung(&kept), ding.clone(), SHORT)),
            Err(FileProblem::CheckTimedOut)
        );
        assert_eq!(
            FileProblem::CheckTimedOut.to_string(),
            "Couldn't check this file right now"
        );
        assert_eq!(
            run(checked_notification_sound_via(
                hung(&kept),
                SoundChoice::File(ding),
                SHORT
            )),
            SoundUse::Notification.default_choice(),
            "the post goes out with the default sound"
        );
    }

    #[test]
    fn a_busy_worker_hands_the_check_to_a_short_lived_thread() {
        let dir = TempDir::new();
        let ding = dir.write("ding.oga", &ogg_vorbis());
        assert!(
            run(check_choice_via(Err, ding, CHECK_TIMEOUT)).is_ok(),
            "a valid file is not refused because the worker is busy"
        );
        let mp3 = dir.write("notif-msn.mp3", &id3_mp3());
        assert_eq!(
            run(check_choice_via(Err, mp3, CHECK_TIMEOUT)),
            Err(FileProblem::Unsupported("MP3"))
        );
    }

    #[test]
    fn a_worker_that_drops_the_check_is_reported_as_unavailable() {
        let dir = TempDir::new();
        let ding = dir.write("ding.oga", &ogg_vorbis());
        assert_eq!(
            run(check_choice_via(|_| Ok(()), ding, CHECK_TIMEOUT)),
            Err(FileProblem::CheckUnavailable)
        );
    }

    #[test]
    fn a_notification_sound_resolves_to_what_can_play() {
        let dir = TempDir::new();
        let ok = dir.write("ok.oga", &ogg_vorbis());
        let mp3 = dir.write("notif-msn.mp3", &id3_mp3());
        let resolve = |sound: SoundChoice, ids: &[&str]| {
            resolve_notification_sound(sound, file::check_file, |id| ids.contains(&id))
        };
        let message = &["message-new-instant"][..];
        let theme = |id: &str| SoundChoice::Theme(id.into());
        assert_eq!(
            resolve(SoundChoice::File(ok.clone()), &[]).sound,
            SoundChoice::File(ok)
        );
        assert_eq!(
            resolve(SoundChoice::File(mp3.clone()), message),
            Resolved {
                sound: theme("message-new-instant"),
                problem: Some(FileProblem::Unsupported("MP3")),
            },
            "an unusable file falls back to the default sound"
        );
        assert_eq!(
            resolve(SoundChoice::File(mp3), &[]).sound,
            SoundChoice::None,
            "and to silence when the theme lacks the default too"
        );
        assert_eq!(
            resolve(theme("complete"), &["complete"]).sound,
            theme("complete")
        );
        assert_eq!(
            resolve(theme("tililix-absent"), message).sound,
            SoundChoice::None,
            "a theme id the theme lacks asks for silence"
        );
        assert_eq!(resolve(SoundChoice::None, &[]).sound, SoundChoice::None);
    }
}
