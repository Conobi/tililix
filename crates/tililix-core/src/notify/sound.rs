//! How one desktop notification's sound is split between the notification
//! server and local playback, so that it plays exactly once.
//!
//! Pure. Files are checked, and sounds played, in `tililix-gtk`.

use std::path::PathBuf;

use super::event_sound::EventSound;
use super::SoundChoice;

/// Larger custom files are refused: an event sound is a blip, and a
/// mistyped path to a large file would be read on every event.
pub const MAX_SOUND_FILE_BYTES: u64 = 5 * 1024 * 1024;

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
    Name(String),
    /// `sound-file`, a file that passed the event-sound checks.
    File(PathBuf),
    /// `suppress-sound=true` (Plasma honours it; others ignore it).
    Suppress,
}

/// One notification's sound: the hint for the server, and what Tililix
/// plays itself once the notification is posted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundRoute {
    pub hint: SoundHint,
    pub local: Option<EventSound>,
}

/// Splits `sound` so that it plays once: by a server that plays hints, else
/// locally. `None` asks fd.o servers to stay silent. `DesktopBell` never
/// reaches a notification (the parser refuses it) and plays nothing here.
/// `sound` is the resolved one: a theme id the current theme lacks arrives
/// as `None`, so the server gets `suppress-sound`, not a `sound-name` it
/// would replace with its own default.
pub fn route_sound(sound: &SoundChoice, server: ServerSound) -> SoundRoute {
    let (hint, local) = match (sound, EventSound::from_choice(sound), server) {
        (SoundChoice::None, _, ServerSound::NoHints) => (SoundHint::None, None),
        (SoundChoice::None, _, _) => (SoundHint::Suppress, None),
        (_, None, _) => (SoundHint::None, None),
        (_, Some(EventSound::Theme(id)), ServerSound::Plays) => (SoundHint::Name(id), None),
        (_, Some(EventSound::File(path)), ServerSound::Plays) => (SoundHint::File(path), None),
        (_, Some(local), _) => (SoundHint::None, Some(local)),
    };
    SoundRoute { hint, local }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVERS: [ServerSound; 3] = [
        ServerSound::NoHints,
        ServerSound::Ignores,
        ServerSound::Plays,
    ];

    fn choices() -> [SoundChoice; 4] {
        [
            SoundChoice::None,
            SoundChoice::DesktopBell,
            SoundChoice::Theme("complete".into()),
            SoundChoice::File("/s/a.ogg".into()),
        ]
    }

    #[test]
    fn every_route_sounds_exactly_once_unless_silent() {
        for sound in choices() {
            for server in SERVERS {
                let route = route_sound(&sound, server);
                let by_server = server == ServerSound::Plays
                    && matches!(route.hint, SoundHint::Name(_) | SoundHint::File(_));
                let locally = route.local.is_some();
                let want = matches!(sound, SoundChoice::Theme(_) | SoundChoice::File(_));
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
        let theme = SoundChoice::Theme("complete".into());
        let file = PathBuf::from("/s/a.ogg");
        let custom = SoundChoice::File(file.clone());
        assert_eq!(
            route_sound(&theme, ServerSound::Plays).hint,
            SoundHint::Name("complete".into())
        );
        assert_eq!(
            route_sound(&custom, ServerSound::Plays).hint,
            SoundHint::File(file.clone())
        );
        assert_eq!(
            route_sound(&SoundChoice::None, ServerSound::Plays).hint,
            SoundHint::Suppress
        );
        assert_eq!(
            route_sound(&SoundChoice::None, ServerSound::Ignores).hint,
            SoundHint::Suppress
        );
        assert_eq!(
            route_sound(&theme, ServerSound::Ignores).local,
            Some(EventSound::Theme("complete".into()))
        );
        assert_eq!(
            route_sound(&custom, ServerSound::NoHints).local,
            Some(EventSound::File(file))
        );
        assert_eq!(
            route_sound(&SoundChoice::DesktopBell, ServerSound::Plays),
            SoundRoute {
                hint: SoundHint::None,
                local: None
            }
        );
    }
}
