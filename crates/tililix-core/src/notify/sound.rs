//! The `sound` notification setting, and how one desktop notification's
//! sound is split between the notification server and local playback.
//!
//! Pure. The checks that need the file system (regular file, size) are in
//! `tililix-gtk`, which also plays the sound.

use std::path::{Path, PathBuf};

use super::sound_theme::EVENT_ID;

/// Extensions a custom sound file may have, compared case-insensitively.
pub const SOUND_FILE_EXTENSIONS: [&str; 5] = ["oga", "ogg", "wav", "flac", "mp3"];

/// Larger custom files are refused. A notification sound is a blip, and a
/// mistyped path to a large file would be decoded on every notification.
pub const MAX_SOUND_FILE_BYTES: u64 = 5 * 1024 * 1024;

/// `sound` in `[profiles.<name>.notifications]`: `"system"`, `"none"` or an
/// absolute path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NotificationSound {
    /// The sound theme's `message-new-instant`.
    #[default]
    System,
    /// Silent (`"none"` in TOML).
    Off,
    /// A file the user chose. Only its shape is known to be valid
    /// ([`has_sound_file_shape`]); `tililix-gtk` checks the file before each use.
    File(PathBuf),
}

impl NotificationSound {
    /// Parses the TOML spelling. `None` for anything else, including a
    /// relative path or an unsupported extension.
    pub fn from_config_str(s: &str) -> Option<Self> {
        match s {
            "system" => Some(Self::System),
            "none" => Some(Self::Off),
            path => {
                let path = Path::new(path);
                has_sound_file_shape(path).then(|| Self::File(path.to_path_buf()))
            }
        }
    }

    /// The TOML spelling, the inverse of [`Self::from_config_str`]. A path is
    /// valid UTF-8 by construction: [`has_sound_file_shape`] requires it.
    pub fn to_config_string(&self) -> String {
        match self {
            Self::System => "system".to_owned(),
            Self::Off => "none".to_owned(),
            Self::File(path) => path.to_string_lossy().into_owned(),
        }
    }
}

/// Absolute, UTF-8, free of control characters (so it survives the TOML
/// writer), with a file name and a supported extension.
pub fn has_sound_file_shape(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    path.is_absolute()
        && !text.chars().any(char::is_control)
        && path.file_stem().is_some_and(|stem| !stem.is_empty())
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                SOUND_FILE_EXTENSIONS
                    .iter()
                    .any(|ok| ext.eq_ignore_ascii_case(ok))
            })
}

/// How the active backend's server treats sound hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerSound {
    /// GNotification: no hints are sent, and the server plays nothing.
    NoHints,
    /// An fd.o server without the `sound` capability (mako, swaync, dunst).
    Ignores,
    /// An fd.o server with the `sound` capability (GNOME Shell, Plasma).
    Plays,
}

/// The sound hint of an fd.o `Notify`. At most one is sent: GNOME Shell
/// prefers `sound-name` over `sound-file` when both are present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundHint {
    None,
    /// `sound-name`, a sound-theme event id.
    Name(&'static str),
    /// `sound-file`.
    File(PathBuf),
    /// `suppress-sound=true` (Plasma honours it; others ignore it).
    Suppress,
}

/// What Tililix plays itself once the notification is posted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalSound {
    None,
    /// The sound theme's [`EVENT_ID`].
    Theme,
    File(PathBuf),
}

/// One notification's sound: the hint for the server, and what to play locally.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundRoute {
    pub hint: SoundHint,
    pub local: LocalSound,
}

/// Splits `sound` so that it plays once: by a server that plays hints, else
/// locally. `Off` asks fd.o servers to stay silent.
pub fn route_sound(sound: &NotificationSound, server: ServerSound) -> SoundRoute {
    let (hint, local) = match (sound, server) {
        (NotificationSound::Off, ServerSound::NoHints) => (SoundHint::None, LocalSound::None),
        (NotificationSound::Off, _) => (SoundHint::Suppress, LocalSound::None),
        (NotificationSound::System, ServerSound::Plays) => {
            (SoundHint::Name(EVENT_ID), LocalSound::None)
        }
        (NotificationSound::File(path), ServerSound::Plays) => {
            (SoundHint::File(path.clone()), LocalSound::None)
        }
        (NotificationSound::System, _) => (SoundHint::None, LocalSound::Theme),
        (NotificationSound::File(path), _) => (SoundHint::None, LocalSound::File(path.clone())),
    };
    SoundRoute { hint, local }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_and_absolute_sound_paths_parse() {
        assert_eq!(
            NotificationSound::from_config_str("system"),
            Some(NotificationSound::System)
        );
        assert_eq!(
            NotificationSound::from_config_str("none"),
            Some(NotificationSound::Off)
        );
        assert_eq!(
            NotificationSound::from_config_str("/srv/u/Sounds/ding \"x\".OGA"),
            Some(NotificationSound::File(PathBuf::from(
                "/srv/u/Sounds/ding \"x\".OGA"
            )))
        );
        for sound in [
            NotificationSound::System,
            NotificationSound::Off,
            NotificationSound::File(PathBuf::from("/s/a.flac")),
        ] {
            assert_eq!(
                NotificationSound::from_config_str(&sound.to_config_string()),
                Some(sound)
            );
        }
    }

    #[test]
    fn anything_else_is_refused() {
        for bad in [
            "",
            "System",
            "default",
            "ding.ogg",
            "./ding.ogg",
            "/srv/u/ding",
            "/srv/u/ding.exe",
            "/srv/u/ding.ogg.sh",
            "/srv/u/.ogg",
            "/srv/u/di\u{0}ng.ogg",
            "/srv/u/di\nng.ogg",
        ] {
            assert_eq!(NotificationSound::from_config_str(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn every_route_sounds_exactly_once_unless_off() {
        let file = PathBuf::from("/s/a.ogg");
        for sound in [
            NotificationSound::System,
            NotificationSound::Off,
            NotificationSound::File(file),
        ] {
            for server in [
                ServerSound::NoHints,
                ServerSound::Ignores,
                ServerSound::Plays,
            ] {
                let route = route_sound(&sound, server);
                let by_server = server == ServerSound::Plays
                    && matches!(route.hint, SoundHint::Name(_) | SoundHint::File(_));
                let locally = route.local != LocalSound::None;
                let want = sound != NotificationSound::Off;
                assert_eq!(
                    usize::from(by_server) + usize::from(locally),
                    usize::from(want),
                    "{sound:?} {server:?} → {route:?}"
                );
                if server == ServerSound::NoHints {
                    assert_eq!(
                        route.hint,
                        SoundHint::None,
                        "GNotification carries no hints"
                    );
                }
            }
        }
    }

    #[test]
    fn routes_match_the_server() {
        let file = PathBuf::from("/s/a.ogg");
        let custom = NotificationSound::File(file.clone());
        let route = |s: &NotificationSound, srv| route_sound(s, srv);
        assert_eq!(
            route(&NotificationSound::System, ServerSound::Plays).hint,
            SoundHint::Name(EVENT_ID)
        );
        assert_eq!(
            route(&custom, ServerSound::Plays).hint,
            SoundHint::File(file.clone())
        );
        assert_eq!(
            route(&NotificationSound::Off, ServerSound::Plays).hint,
            SoundHint::Suppress
        );
        assert_eq!(
            route(&NotificationSound::Off, ServerSound::Ignores).hint,
            SoundHint::Suppress
        );
        assert_eq!(
            route(&NotificationSound::System, ServerSound::Ignores).local,
            LocalSound::Theme
        );
        assert_eq!(
            route(&custom, ServerSound::NoHints).local,
            LocalSound::File(file)
        );
    }
}
