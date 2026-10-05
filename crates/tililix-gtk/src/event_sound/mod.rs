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
use std::path::PathBuf;
use std::rc::Rc;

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

/// `gtk-sound-theme-name`, or `freedesktop` when unset.
fn current_theme() -> String {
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

/// Checks a custom sound file off the GTK thread and resolves on it: on
/// the sound worker once [`install`] ran, on a short-lived thread before
/// (unit and display tests). A worker too busy to answer counts as a
/// failure.
pub(crate) async fn check_choice(path: PathBuf) -> Result<FileStamp, FileProblem> {
    let (reply, answer) = tokio::sync::oneshot::channel();
    match PLAYER.with(|p| p.borrow().clone()) {
        Some(player) => player.worker.send(Command::Check { path, reply }),
        None => {
            let spawned = std::thread::Builder::new()
                .name("tililix-sound-check".into())
                .spawn(move || {
                    let _ = reply.send(file::check_choice(&path));
                });
            if let Err(e) = spawned {
                log::debug!("cannot start a sound-file check: {e}");
            }
        }
    }
    answer.await.unwrap_or_else(|_| {
        Err(FileProblem::Unreadable(
            "the sound thread did not answer".into(),
        ))
    })
}

/// A notification's sound for a desktop post: a custom file is checked on
/// the worker, and an unusable one becomes the default message sound (each
/// bad path logged once), so a server never gets a bad `sound-file` hint.
pub(crate) async fn checked_notification_sound(sound: SoundChoice) -> SoundChoice {
    let SoundChoice::File(path) = &sound else {
        return sound;
    };
    match check_choice(path.clone()).await {
        Ok(_) => sound,
        Err(problem) => {
            if WARNED.with(|w| w.borrow_mut().insert(path.clone())) {
                log::warn!(
                    "notification sound {}: {problem}; using the default sound",
                    path.display()
                );
            }
            SoundUse::Notification.default_choice()
        }
    }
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

    /// Runs the check on a private main context: no GTK, no worker (so the
    /// short-lived thread answers), and never on this thread.
    fn checked(sound: &SoundChoice) -> SoundChoice {
        glib::MainContext::new().block_on(checked_notification_sound(sound.clone()))
    }

    #[test]
    fn an_unusable_notification_file_falls_back_to_the_default_sound() {
        let dir = TempDir::new();
        let default = SoundUse::Notification.default_choice();
        let mp3 = SoundChoice::File(dir.write("notif-msn.mp3", &id3_mp3()));
        assert_eq!(checked(&mp3), default);
        assert_eq!(checked(&mp3), default, "again, without a second log line");
        let gone = SoundChoice::File(dir.path().join("gone.ogg"));
        assert_eq!(checked(&gone), default);
        let ok = SoundChoice::File(dir.write("ok.oga", &ogg_vorbis()));
        assert_eq!(checked(&ok), ok);
        assert_eq!(checked(&SoundChoice::None), SoundChoice::None);
    }
}
