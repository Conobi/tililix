//! What the event-sound player asks libcanberra for: one playback id per
//! kind of sound, the sound-server cache policy, and the property lists.
//! Pure; `tililix-gtk` checks files and talks to libcanberra.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::sound_theme::OUTPUT_PROFILE;
use super::SoundChoice;

/// libcanberra's sound-theme property, also changed when the theme does.
pub const XDG_THEME_NAME: &str = "canberra.xdg-theme.name";

/// Why a sound plays. Each kind has its own playback id, so a new sound
/// cancels the one still playing of the same kind and no other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlayKind {
    Bell,
    Notification,
    /// Asked for in the preferences: plays whatever the switches say.
    Preview,
}

impl PlayKind {
    /// The `ca_context_play_full` / `ca_context_cancel` id; never 0.
    pub fn id(self) -> u32 {
        match self {
            Self::Bell => 1,
            Self::Notification => 2,
            Self::Preview => 3,
        }
    }
}

/// `canberra.cache-control`: how long the sound server keeps the sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheControl {
    Permanent,
    Volatile,
    Never,
}

impl CacheControl {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Permanent => "permanent",
            Self::Volatile => "volatile",
            Self::Never => "never",
        }
    }
}

/// A sound the player can play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventSound {
    /// An event id of the current sound theme.
    Theme(String),
    /// A user file; checked again before each play.
    File(PathBuf),
}

impl EventSound {
    /// The playable part of `choice`. `None` and `DesktopBell` play nothing
    /// here: the desktop bell is `gdk::Surface::beep()`.
    pub fn from_choice(choice: &SoundChoice) -> Option<Self> {
        match choice {
            SoundChoice::Theme(id) => Some(Self::Theme(id.clone())),
            SoundChoice::File(path) => Some(Self::File(path.clone())),
            SoundChoice::None | SoundChoice::DesktopBell => None,
        }
    }
}

/// A checked file's identity when it is about to play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub modified: Option<SystemTime>,
    pub size: u64,
}

/// A sound ready for libcanberra: a theme id, or a file that passed the
/// checks just now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaySource<'a> {
    Theme(&'a str),
    File(&'a Path, FileStamp),
}

/// The bell's theme sound stays cached (it is the frequent one, as in
/// mutter); notification and file sounds may be evicted; previews are never
/// cached.
pub fn cache_control(kind: PlayKind, source: &PlaySource) -> CacheControl {
    match (kind, source) {
        (PlayKind::Preview, _) => CacheControl::Never,
        // Cached by event id: after a sound-theme change the sound server
        // keeps the old sample until it restarts (mutter does the same).
        (PlayKind::Bell, PlaySource::Theme(_)) => CacheControl::Permanent,
        (PlayKind::Notification, PlaySource::Theme(_)) | (_, PlaySource::File(..)) => {
            CacheControl::Volatile
        }
    }
}

/// `tililix-file-<16 hex digits>` from the path, mtime and size: a cache
/// name that changes whenever the file does, so an edited file never
/// replays a stale sample. Stable within one build (std's `DefaultHasher`),
/// which is all a sound server's session cache needs.
pub fn file_event_id(path: &Path, stamp: &FileStamp) -> String {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    stamp.modified.hash(&mut hasher);
    stamp.size.hash(&mut hasher);
    format!("tililix-file-{:016x}", hasher.finish())
}

/// The properties of one `ca_context_play_full`, in a fixed order. `None`
/// for a path that is not UTF-8 (never produced by `SoundChoice::parse` or
/// a checked pick).
pub fn play_props(kind: PlayKind, source: &PlaySource) -> Option<Vec<(&'static str, String)>> {
    let cache = cache_control(kind, source);
    let mut props = vec![
        ("media.role", "event".to_owned()),
        ("canberra.cache-control", cache.as_str().to_owned()),
    ];
    match source {
        PlaySource::Theme(id) => props.push(("event.id", (*id).to_owned())),
        PlaySource::File(path, stamp) => {
            let file = path.to_str()?;
            if cache != CacheControl::Never {
                props.push(("event.id", file_event_id(path, stamp)));
            }
            props.push(("media.filename", file.to_owned()));
        }
    }
    Some(props)
}

/// The context-wide properties: who plays, and from which sound theme.
pub fn context_props(app_id: &str, theme: &str) -> Vec<(&'static str, String)> {
    vec![
        ("application.id", app_id.to_owned()),
        ("application.name", "Tililix".to_owned()),
        (XDG_THEME_NAME, theme.to_owned()),
        (
            "canberra.xdg-theme.output-profile",
            OUTPUT_PROFILE.to_owned(),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const KINDS: [PlayKind; 3] = [PlayKind::Bell, PlayKind::Notification, PlayKind::Preview];

    fn stamp(secs: u64, size: u64) -> FileStamp {
        FileStamp {
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)),
            size,
        }
    }

    #[test]
    fn each_kind_has_its_own_nonzero_playback_id() {
        let ids: Vec<u32> = KINDS.iter().map(|k| k.id()).collect();
        assert!(ids.iter().all(|&id| id != 0), "{ids:?}");
        assert_eq!(ids, [1, 2, 3]);
    }

    #[test]
    fn the_cache_policy_follows_the_kind_and_the_source() {
        let theme = PlaySource::Theme("bell");
        let file = PlaySource::File(Path::new("/s/a.ogg"), stamp(1, 2));
        assert_eq!(
            cache_control(PlayKind::Bell, &theme),
            CacheControl::Permanent
        );
        assert_eq!(
            cache_control(PlayKind::Notification, &theme),
            CacheControl::Volatile
        );
        assert_eq!(cache_control(PlayKind::Bell, &file), CacheControl::Volatile);
        assert_eq!(
            cache_control(PlayKind::Notification, &file),
            CacheControl::Volatile
        );
        assert_eq!(
            cache_control(PlayKind::Preview, &theme),
            CacheControl::Never
        );
        assert_eq!(cache_control(PlayKind::Preview, &file), CacheControl::Never);
    }

    #[test]
    fn a_file_cache_id_changes_whenever_the_file_does() {
        let path = Path::new("/s/a.ogg");
        let id = file_event_id(path, &stamp(10, 100));
        let digits = id.strip_prefix("tililix-file-").expect("prefix");
        assert_eq!(digits.len(), 16, "{id}");
        assert!(
            digits
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "{id}"
        );
        assert_eq!(id, file_event_id(path, &stamp(10, 100)), "deterministic");
        assert_ne!(id, file_event_id(path, &stamp(11, 100)), "mtime");
        assert_ne!(id, file_event_id(path, &stamp(10, 101)), "size");
        assert_ne!(
            id,
            file_event_id(Path::new("/s/b.ogg"), &stamp(10, 100)),
            "path"
        );
        let unknown = FileStamp {
            modified: None,
            size: 100,
        };
        assert_ne!(id, file_event_id(path, &unknown), "no mtime");
    }

    #[test]
    fn play_props_name_the_sound_and_its_cache() {
        let owned = |props: &[(&'static str, &str)]| -> Option<Vec<(&'static str, String)>> {
            Some(props.iter().map(|(k, v)| (*k, (*v).to_owned())).collect())
        };
        assert_eq!(
            play_props(PlayKind::Bell, &PlaySource::Theme("bell")),
            owned(&[
                ("media.role", "event"),
                ("canberra.cache-control", "permanent"),
                ("event.id", "bell")
            ])
        );
        assert_eq!(
            play_props(PlayKind::Preview, &PlaySource::Theme("bell")),
            owned(&[
                ("media.role", "event"),
                ("canberra.cache-control", "never"),
                ("event.id", "bell")
            ])
        );
        let path = Path::new("/s/My Sounds/a.ogg");
        let s = stamp(10, 100);
        let id = file_event_id(path, &s);
        assert_eq!(
            play_props(PlayKind::Notification, &PlaySource::File(path, s)),
            owned(&[
                ("media.role", "event"),
                ("canberra.cache-control", "volatile"),
                ("event.id", id.as_str()),
                ("media.filename", "/s/My Sounds/a.ogg"),
            ])
        );
        assert_eq!(
            play_props(PlayKind::Preview, &PlaySource::File(path, s)),
            owned(&[
                ("media.role", "event"),
                ("canberra.cache-control", "never"),
                ("media.filename", "/s/My Sounds/a.ogg"),
            ]),
            "an uncached preview needs no cache name"
        );
    }

    #[test]
    fn a_non_utf8_file_path_is_not_played() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(OsStr::from_bytes(b"/s/\xffa.ogg"));
        assert_eq!(
            play_props(PlayKind::Bell, &PlaySource::File(path, stamp(1, 1))),
            None
        );
    }

    #[test]
    fn context_props_carry_the_app_and_the_theme() {
        let props = context_props("bi.cono.tililix.Tililix", "ocean");
        let get = |key: &str| {
            props
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("application.id"), Some("bi.cono.tililix.Tililix"));
        assert_eq!(get("application.name"), Some("Tililix"));
        assert_eq!(get(XDG_THEME_NAME), Some("ocean"));
        assert_eq!(get("canberra.xdg-theme.output-profile"), Some("stereo"));
    }

    #[test]
    fn only_theme_and_file_choices_are_playable() {
        assert_eq!(EventSound::from_choice(&SoundChoice::None), None);
        assert_eq!(EventSound::from_choice(&SoundChoice::DesktopBell), None);
        assert_eq!(
            EventSound::from_choice(&SoundChoice::Theme("bell".into())),
            Some(EventSound::Theme("bell".into()))
        );
        assert_eq!(
            EventSound::from_choice(&SoundChoice::File("/s/a.ogg".into())),
            Some(EventSound::File("/s/a.ogg".into()))
        );
    }
}
