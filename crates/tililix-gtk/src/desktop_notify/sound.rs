//! Local playback of the desktop notification sound, for backends whose
//! server plays none: GNotification, and fd.o servers without `sound`.
//!
//! The file comes from the user's config, never from a terminal, and is only
//! ever handed to `gtk::MediaFile` (no shell, no subprocess). A custom file is
//! still checked before each use, because a typo can point at a FIFO, a
//! directory or a huge file. Symlinks are followed and the target is
//! re-checked (regular file, size): the target is what plays. Playback goes
//! through GTK's GStreamer media backend, so there is no new dependency. With
//! no media backend or codec, it stays silent and logs once.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use gtk4::prelude::*;
use tililix_core::notify::sound_theme::{self, Sound, ThemeIndex};
use tililix_core::notify::{
    has_sound_file_shape, LocalSound, NotificationSound, MAX_SOUND_FILE_BYTES,
};

/// Longer `index.theme` files are read up to this size only.
const MAX_INDEX_BYTES: u64 = 64 * 1024;
const GNOME_SCHEMA: &str = "org.gnome.desktop.notifications";
const GNOME_APP_SCHEMA: &str = "org.gnome.desktop.notifications.application";

/// Why a custom sound file is refused. Displayed after the path.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum FileProblem {
    #[error("is not an absolute path to a .oga, .ogg, .wav, .flac or .mp3 file")]
    Shape,
    #[error("has a name that is not valid UTF-8")]
    NotUtf8,
    #[error("cannot be read: {0}")]
    Unreadable(String),
    #[error("is not a regular file")]
    NotRegular,
    #[error("is larger than 5 MiB")]
    TooLarge,
}

/// Checks a custom sound file on disk. The path's own shape is checked, then
/// `stat` follows any symlink so the target is checked (it is what plays).
/// The target's name is not re-checked: content-addressed stores (git-annex,
/// Nix) link to names that differ from the chosen one, and GStreamer sniffs
/// the content anyway.
pub(crate) fn check_file(path: &Path) -> Result<(), FileProblem> {
    if !has_sound_file_shape(path) {
        return Err(FileProblem::Shape);
    }
    let meta = std::fs::metadata(path).map_err(|e| FileProblem::Unreadable(e.to_string()))?;
    if !meta.is_file() {
        return Err(FileProblem::NotRegular);
    }
    if meta.len() > MAX_SOUND_FILE_BYTES {
        return Err(FileProblem::TooLarge);
    }
    Ok(())
}

/// [`check_file`] for a file picked in the preferences, which must also be
/// storable in TOML.
pub(crate) fn check_choice(path: &Path) -> Result<(), FileProblem> {
    if path.to_str().is_none() {
        return Err(FileProblem::NotUtf8);
    }
    check_file(path)
}

/// `sound`, with a custom file that fails [`check_file`] replaced by the
/// system sound. Each bad path is logged once per session.
pub(crate) fn effective(sound: &NotificationSound) -> NotificationSound {
    let NotificationSound::File(path) = sound else {
        return sound.clone();
    };
    match check_file(path) {
        Ok(()) => sound.clone(),
        Err(problem) => {
            if PLAYER.with(|p| p.warned.borrow_mut().insert(path.clone())) {
                log::warn!(
                    "notification sound {} {problem}; using the system sound",
                    path.display()
                );
            }
            NotificationSound::System
        }
    }
}

/// The switches that silence a locally played notification sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gates {
    /// `gtk-enable-event-sounds`, which GTK reads from GNOME's
    /// `event-sounds` or from the settings portal.
    pub event_sounds: bool,
    /// GNOME Shell's switches, on GNOME with its schemas installed.
    pub gnome: Option<GnomeGates>,
}

/// GNOME Shell plays a notification's sound only along with its banner, so
/// everything that hides the banner silences ours too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GnomeGates {
    /// Global `show-banners`: false under Do Not Disturb.
    pub banners: bool,
    /// Per-app `enable`.
    pub app_enabled: bool,
    /// Per-app `show-banners`.
    pub app_banners: bool,
    /// Per-app `enable-sound-alerts`.
    pub app_sound_alerts: bool,
}

impl Gates {
    /// True only when every known switch lets the sound through.
    pub(crate) fn allow(&self) -> bool {
        self.event_sounds
            && self
                .gnome
                .is_none_or(|g| g.banners && g.app_enabled && g.app_banners && g.app_sound_alerts)
    }
}

/// Whether `XDG_CURRENT_DESKTOP` (a `:`-separated list) names GNOME.
pub(crate) fn is_gnome(current_desktop: Option<&str>) -> bool {
    current_desktop.is_some_and(|list| list.split(':').any(|d| d.eq_ignore_ascii_case("GNOME")))
}

/// GNOME's per-app notification settings path: the id lowercased, with every
/// character outside `[a-z0-9-]` replaced by `-`, as GNOME Settings writes it.
pub(crate) fn gnome_app_settings_path(app_id: &str) -> String {
    let canonical: String = app_id
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("/org/gnome/desktop/notifications/application/{canonical}/")
}

/// GNOME's notification settings, global and for this app.
struct GnomeSettings {
    global: gio::Settings,
    app: gio::Settings,
}

impl GnomeSettings {
    /// `None` unless both schemas are installed with every key read below.
    /// GSettings aborts the process on a missing schema or key, so nothing is
    /// opened by name.
    fn open(app_id: &str) -> Option<Self> {
        let source = gio::SettingsSchemaSource::default()?;
        let global = source.lookup(GNOME_SCHEMA, true)?;
        let app = source.lookup(GNOME_APP_SCHEMA, true)?;
        let complete = global.has_key("show-banners")
            && ["enable", "show-banners", "enable-sound-alerts"]
                .iter()
                .all(|key| app.has_key(key));
        complete.then(|| Self {
            global: gio::Settings::new_full(&global, None::<&gio::SettingsBackend>, None),
            app: gio::Settings::new_full(
                &app,
                None::<&gio::SettingsBackend>,
                Some(&gnome_app_settings_path(app_id)),
            ),
        })
    }

    fn read(&self) -> GnomeGates {
        GnomeGates {
            banners: self.global.boolean("show-banners"),
            app_enabled: self.app.boolean("enable"),
            app_banners: self.app.boolean("show-banners"),
            app_sound_alerts: self.app.boolean("enable-sound-alerts"),
        }
    }
}

/// Plays one sound at a time; a newer one stops the older.
#[derive(Default)]
struct Player {
    /// The sound playing now, kept alive until it ends.
    current: RefCell<Option<gtk4::MediaFile>>,
    /// Opened on first use. `None` off GNOME or without its schemas.
    gnome: OnceCell<Option<GnomeSettings>>,
    /// Custom files already reported as unusable.
    warned: RefCell<HashSet<PathBuf>>,
    /// A playback failure or a missing theme sound was logged.
    logged: Cell<bool>,
}

thread_local! {
    /// GTK is single-threaded, and so is the player.
    static PLAYER: Player = Player::default();
}

/// Plays `local` for a notification that was just posted, unless the user's
/// switches silence it.
pub(crate) fn play_for_notification(local: &LocalSound) {
    let file = match local {
        LocalSound::None => return,
        LocalSound::Theme => None,
        LocalSound::File(path) => Some(path.clone()),
    };
    if !PLAYER.with(Player::gates).allow() {
        log::debug!("notification sound skipped: event sounds or banners are off");
        return;
    }
    play(file);
}

/// Plays `sound` now, whatever the switches say: the user asked to hear it.
/// An unusable custom file previews the system sound it falls back to.
pub(crate) fn preview(sound: &NotificationSound) {
    preview_with(sound, play);
}

/// [`preview`] with the player passed in: `play(None)` is the theme sound.
fn preview_with(sound: &NotificationSound, play: impl FnOnce(Option<PathBuf>)) {
    match effective(sound) {
        NotificationSound::Off => {}
        NotificationSound::System => play(None),
        NotificationSound::File(path) => play(Some(path)),
    }
}

/// Plays `file`, or the theme sound when `None`.
fn play(file: Option<PathBuf>) {
    let path = match file {
        Some(path) => path,
        None => match theme_sound() {
            Some(Sound::File(path)) => path,
            Some(Sound::Disabled) => {
                log::debug!("the sound theme disables {}", sound_theme::EVENT_ID);
                return;
            }
            None => {
                PLAYER.with(|p| {
                    p.log_once(&format!(
                        "no {} sound in the sound theme",
                        sound_theme::EVENT_ID
                    ))
                });
                return;
            }
        },
    };
    PLAYER.with(|p| p.play(&path));
}

/// `message-new-instant` in GTK's sound theme (`gtk-sound-theme-name`),
/// searched in `$XDG_DATA_HOME`, then `$XDG_DATA_DIRS`.
fn theme_sound() -> Option<Sound> {
    let theme = gtk4::Settings::default()
        .and_then(|s| s.gtk_sound_theme_name())
        .map(|t| t.to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| sound_theme::FALLBACK_THEME.to_owned());
    let mut dirs = vec![glib::user_data_dir()];
    dirs.extend(glib::system_data_dirs());
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()));
    let index_of = |name: &str| read_index(&dirs, name);
    sound_theme::find_sound(
        sound_theme::EVENT_ID,
        &theme,
        locale.as_deref(),
        &dirs,
        &index_of,
        &|p: &Path| p.is_file(),
    )
}

/// The first `sounds/<theme>/index.theme` among `dirs`. Only regular files
/// are opened (a FIFO would block); a name that could leave the `sounds`
/// tree is refused here with the lookup's own rule as well as by the lookup.
fn read_index(dirs: &[PathBuf], theme: &str) -> Option<ThemeIndex> {
    if !sound_theme::safe_name(theme) {
        return None;
    }
    dirs.iter().find_map(|dir| {
        let path = dir.join("sounds").join(theme).join("index.theme");
        if !path.is_file() {
            return None;
        }
        let mut text = String::new();
        std::fs::File::open(&path)
            .ok()?
            .take(MAX_INDEX_BYTES)
            .read_to_string(&mut text)
            .ok()?;
        Some(sound_theme::parse_index(&text))
    })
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

    /// Starts `path` and stops the previous sound.
    fn play(&self, path: &Path) {
        let media = gtk4::MediaFile::for_filename(path);
        let previous = self.current.replace(Some(media.clone()));
        if let Some(previous) = previous {
            previous.pause();
        }
        if let Some(error) = media.error() {
            self.failed(&media, &error);
            return;
        }
        media.connect_error_notify(|m| {
            if let Some(error) = m.error() {
                PLAYER.with(|p| p.failed(m, &error));
            }
        });
        media.connect_ended_notify(|m| {
            if m.is_ended() {
                PLAYER.with(|p| p.release(m));
            }
        });
        if media.is_prepared() {
            media.play();
        } else {
            media.connect_prepared_notify(|m| {
                if m.is_prepared() && !m.is_playing() && !m.is_ended() {
                    m.play();
                }
            });
        }
    }

    fn failed(&self, media: &gtk4::MediaFile, error: &glib::Error) {
        self.release(media);
        self.log_once(&format!("cannot play the notification sound: {error}"));
    }

    /// Drops `media` if it is the current sound.
    fn release(&self, media: &gtk4::MediaFile) {
        let finished = {
            let mut current = self.current.borrow_mut();
            if current.as_ref() == Some(media) {
                current.take()
            } else {
                None
            }
        };
        drop(finished);
    }

    fn log_once(&self, message: &str) {
        if !self.logged.replace(true) {
            log::warn!("{message}; notification sounds stay silent");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .join(format!("tililix-sound-{}", uuid::Uuid::new_v4().simple()));
            std::fs::create_dir(&path).expect("temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_small_regular_sound_file_passes_even_through_a_link() {
        let dir = TempDir::new();
        let file = dir.0.join("ding.OGG");
        std::fs::write(&file, b"OggS").expect("write");
        assert_eq!(check_file(&file), Ok(()));
        let link = dir.0.join("link.wav");
        std::os::unix::fs::symlink(&file, &link).expect("symlink");
        assert_eq!(check_file(&link), Ok(()), "the link's target is what plays");
    }

    #[test]
    fn a_link_is_judged_by_its_target() {
        let dir = TempDir::new();
        let big = dir.0.join("big.bin");
        std::fs::File::create(&big)
            .and_then(|f| f.set_len(MAX_SOUND_FILE_BYTES + 1))
            .expect("sparse file");
        let to_big = dir.0.join("small.ogg");
        std::os::unix::fs::symlink(&big, &to_big).expect("symlink");
        assert_eq!(check_file(&to_big), Err(FileProblem::TooLarge));
        let to_dir = dir.0.join("dir.ogg");
        std::os::unix::fs::symlink(&dir.0, &to_dir).expect("symlink");
        assert_eq!(check_file(&to_dir), Err(FileProblem::NotRegular));
        let dangling = dir.0.join("dangling.ogg");
        std::os::unix::fs::symlink(dir.0.join("nowhere"), &dangling).expect("symlink");
        assert!(matches!(
            check_file(&dangling),
            Err(FileProblem::Unreadable(_))
        ));
    }

    #[test]
    fn unusable_files_are_refused() {
        let dir = TempDir::new();
        let big = dir.0.join("big.wav");
        std::fs::File::create(&big)
            .and_then(|f| f.set_len(MAX_SOUND_FILE_BYTES + 1))
            .expect("sparse file");
        assert_eq!(check_file(&big), Err(FileProblem::TooLarge));
        let folder = dir.0.join("folder.oga");
        std::fs::create_dir(&folder).expect("dir");
        assert_eq!(check_file(&folder), Err(FileProblem::NotRegular));
        let fifo = dir.0.join("pipe.ogg");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo");
        assert!(made.success());
        assert_eq!(
            check_file(&fifo),
            Err(FileProblem::NotRegular),
            "a FIFO would block the player"
        );
        assert!(matches!(
            check_file(&dir.0.join("gone.ogg")),
            Err(FileProblem::Unreadable(_))
        ));
        assert_eq!(
            check_file(Path::new("relative.ogg")),
            Err(FileProblem::Shape)
        );
        let text = dir.0.join("notes.txt");
        std::fs::write(&text, b"x").expect("write");
        assert_eq!(check_file(&text), Err(FileProblem::Shape));
    }

    #[test]
    fn a_chosen_file_must_have_a_utf8_name() {
        let path = Path::new(OsStr::from_bytes(b"/tmp/\xffding.ogg"));
        assert_eq!(check_choice(path), Err(FileProblem::NotUtf8));
    }

    #[test]
    fn an_unusable_custom_file_falls_back_to_the_system_sound() {
        let dir = TempDir::new();
        let gone = NotificationSound::File(dir.0.join("gone.ogg"));
        assert_eq!(effective(&gone), NotificationSound::System);
        assert_eq!(
            effective(&gone),
            NotificationSound::System,
            "again, without a second log line"
        );
        assert_eq!(effective(&NotificationSound::Off), NotificationSound::Off);
        let ok = dir.0.join("ok.oga");
        std::fs::write(&ok, b"OggS").expect("write");
        assert_eq!(
            effective(&NotificationSound::File(ok.clone())),
            NotificationSound::File(ok)
        );
    }

    /// What a preview of `sound` asked the player for, if anything.
    fn previewed(sound: &NotificationSound) -> Option<Option<PathBuf>> {
        let asked = RefCell::new(None);
        preview_with(sound, |file| *asked.borrow_mut() = Some(file));
        asked.into_inner()
    }

    #[test]
    fn a_preview_plays_the_checked_choice_and_nothing_for_none() {
        let dir = TempDir::new();
        let ok = dir.0.join("ok.oga");
        std::fs::write(&ok, b"OggS").expect("write");
        assert_eq!(previewed(&NotificationSound::Off), None);
        assert_eq!(
            previewed(&NotificationSound::System),
            Some(None),
            "theme sound"
        );
        assert_eq!(
            previewed(&NotificationSound::File(ok.clone())),
            Some(Some(ok))
        );
        assert_eq!(
            previewed(&NotificationSound::File(dir.0.join("gone.ogg"))),
            Some(None),
            "an unusable file previews the system sound it falls back to"
        );
    }

    #[test]
    fn the_gnome_app_path_is_canonicalised_like_gnome_settings_does() {
        assert_eq!(
            gnome_app_settings_path("bi.cono.tililix.Tililix"),
            "/org/gnome/desktop/notifications/application/bi-cono-tililix-tililix/"
        );
        assert_eq!(
            gnome_app_settings_path("org.Foo_Bar.App2"),
            "/org/gnome/desktop/notifications/application/org-foo-bar-app2/"
        );
    }

    #[test]
    fn gnome_is_read_from_the_desktop_list() {
        assert!(is_gnome(Some("GNOME")));
        assert!(is_gnome(Some("ubuntu:GNOME")));
        assert!(is_gnome(Some("gnome")));
        assert!(!is_gnome(Some("KDE")));
        assert!(!is_gnome(Some("sway")));
        assert!(!is_gnome(Some("GNOME-Flashback-Not")));
        assert!(!is_gnome(None));
    }

    #[test]
    fn every_switch_can_silence_the_local_sound() {
        let on = GnomeGates {
            banners: true,
            app_enabled: true,
            app_banners: true,
            app_sound_alerts: true,
        };
        assert!(Gates {
            event_sounds: true,
            gnome: None
        }
        .allow());
        assert!(Gates {
            event_sounds: true,
            gnome: Some(on)
        }
        .allow());
        assert!(!Gates {
            event_sounds: false,
            gnome: None
        }
        .allow());
        for off in [
            GnomeGates {
                banners: false,
                ..on
            },
            GnomeGates {
                app_enabled: false,
                ..on
            },
            GnomeGates {
                app_banners: false,
                ..on
            },
            GnomeGates {
                app_sound_alerts: false,
                ..on
            },
        ] {
            assert!(
                !Gates {
                    event_sounds: true,
                    gnome: Some(off)
                }
                .allow(),
                "{off:?}"
            );
        }
    }

    #[test]
    fn theme_indexes_are_read_from_the_first_dir_that_has_one() {
        let (a, b) = (TempDir::new(), TempDir::new());
        let theme = b.0.join("sounds/ocean");
        std::fs::create_dir_all(&theme).expect("theme dir");
        std::fs::write(
            theme.join("index.theme"),
            "[Sound Theme]\nInherits=freedesktop\n",
        )
        .expect("write");
        let dirs = [a.0.clone(), b.0.clone()];
        let index = read_index(&dirs, "ocean").expect("found in the second dir");
        assert_eq!(index.inherits, vec!["freedesktop"]);
        assert_eq!(read_index(&dirs, "missing"), None);
        assert_eq!(
            read_index(&dirs, "../sounds/ocean"),
            None,
            "names never leave the tree"
        );
    }
}
