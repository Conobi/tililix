//! `SoundChoice`, the value of the notification and bell `sound` settings,
//! and its TOML spelling.
//!
//! Pure: a file is only checked for its shape here. Whether it exists and
//! can be played is decided where it plays, before each use.

use std::path::{Path, PathBuf};

use super::sound_theme::EVENT_ID;

/// Longest sound-theme event id accepted.
pub const MAX_THEME_ID_LEN: usize = 64;
const THEME_PREFIX: &str = "theme:";

/// A sound setting's value. TOML: `"none"`, `"desktop-bell"`,
/// `"theme:<id>"` or an absolute path.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SoundChoice {
    /// Silent.
    None,
    /// `gdk::Surface::beep()`: the compositor applies the user's bell
    /// settings. Valid for the bell only.
    DesktopBell,
    /// An event sound of the current sound theme, by id ([`is_theme_id`]).
    Theme(String),
    /// A file the user chose: absolute, UTF-8, free of control characters.
    File(PathBuf),
}

/// Which setting a [`SoundChoice`] belongs to: the two differ in their
/// default and in whether [`SoundChoice::DesktopBell`] is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundUse {
    Notification,
    Bell,
}

impl SoundUse {
    /// `theme:message-new-instant` for notifications, `desktop-bell` for the bell.
    pub fn default_choice(self) -> SoundChoice {
        match self {
            Self::Notification => SoundChoice::Theme(EVENT_ID.to_owned()),
            Self::Bell => SoundChoice::DesktopBell,
        }
    }
}

/// Why a TOML value is not a [`SoundChoice`]; shown in config warnings.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SoundChoiceError {
    #[error("the desktop bell can only be the bell's sound")]
    DesktopBellNotAllowed,
    #[error("a theme sound id is 1 to 64 characters among a-z, 0-9 and -")]
    BadThemeId,
    #[error("expected none, desktop-bell, theme:<id> or an absolute path to a file")]
    Unrecognised,
}

impl SoundChoice {
    /// Parses the TOML spelling for `usage`.
    pub fn parse(raw: &str, usage: SoundUse) -> Result<Self, SoundChoiceError> {
        match raw {
            "none" => Ok(Self::None),
            "desktop-bell" => match usage {
                SoundUse::Bell => Ok(Self::DesktopBell),
                SoundUse::Notification => Err(SoundChoiceError::DesktopBellNotAllowed),
            },
            _ => {
                if let Some(id) = raw.strip_prefix(THEME_PREFIX) {
                    return if is_theme_id(id) {
                        Ok(Self::Theme(id.to_owned()))
                    } else {
                        Err(SoundChoiceError::BadThemeId)
                    };
                }
                if is_file_path(raw) {
                    Ok(Self::File(PathBuf::from(raw)))
                } else {
                    Err(SoundChoiceError::Unrecognised)
                }
            }
        }
    }

    /// The TOML spelling, the inverse of [`Self::parse`]. A path is UTF-8
    /// by construction: only [`Self::parse`] and a UTF-8-checked file pick
    /// make one.
    pub fn to_config_string(&self) -> String {
        match self {
            Self::None => "none".to_owned(),
            Self::DesktopBell => "desktop-bell".to_owned(),
            Self::Theme(id) => format!("{THEME_PREFIX}{id}"),
            Self::File(path) => path.to_string_lossy().into_owned(),
        }
    }
}

/// `^[a-z0-9-]{1,64}$`. No separator, dot or uppercase, so an id can never
/// name anything outside the sound theme's directory.
pub fn is_theme_id(id: &str) -> bool {
    (1..=MAX_THEME_ID_LEN).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Absolute, naming a file, and free of control characters, so it survives
/// the TOML writer and log lines unchanged.
fn is_file_path(raw: &str) -> bool {
    let path = Path::new(raw);
    path.is_absolute() && path.file_name().is_some() && !raw.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: [SoundUse; 2] = [SoundUse::Notification, SoundUse::Bell];

    type Parsed = Result<SoundChoice, SoundChoiceError>;

    #[test]
    fn each_spelling_parses_for_its_use() {
        let theme = |id: &str| Ok(SoundChoice::Theme(id.to_owned()));
        let cases: [(&str, Parsed, Parsed); 5] = [
            ("none", Ok(SoundChoice::None), Ok(SoundChoice::None)),
            (
                "desktop-bell",
                Err(SoundChoiceError::DesktopBellNotAllowed),
                Ok(SoundChoice::DesktopBell),
            ),
            (
                "theme:message-new-instant",
                theme("message-new-instant"),
                theme("message-new-instant"),
            ),
            ("theme:bell-2", theme("bell-2"), theme("bell-2")),
            (
                "/srv/u/My Sounds/ding \"x\".OGA",
                Ok(SoundChoice::File("/srv/u/My Sounds/ding \"x\".OGA".into())),
                Ok(SoundChoice::File("/srv/u/My Sounds/ding \"x\".OGA".into())),
            ),
        ];
        for (raw, notification, bell) in cases {
            assert_eq!(
                SoundChoice::parse(raw, SoundUse::Notification),
                notification,
                "{raw:?}"
            );
            assert_eq!(SoundChoice::parse(raw, SoundUse::Bell), bell, "{raw:?}");
        }
    }

    #[test]
    fn adversarial_values_are_refused_for_both_uses() {
        let long = format!("theme:{}", "a".repeat(MAX_THEME_ID_LEN + 1));
        let bad_ids = [
            "theme:../x",
            "theme:Bell",
            "theme:",
            long.as_str(),
            "theme:a/b",
            "theme:a.b",
            "theme:a b",
            "theme:é",
        ];
        for raw in bad_ids {
            for usage in BOTH {
                assert_eq!(
                    SoundChoice::parse(raw, usage),
                    Err(SoundChoiceError::BadThemeId),
                    "{raw:?}"
                );
            }
        }
        let unrecognised = [
            "",
            "../x",
            "~/x.ogg",
            "x.ogg",
            "./x.ogg",
            "System",
            "system",
            "visual",
            " none",
            "/",
            "/srv/a\nb.ogg",
            "/srv/a\u{0}.ogg",
            "/srv/a\u{1b}[2J.ogg",
        ];
        for raw in unrecognised {
            for usage in BOTH {
                assert_eq!(
                    SoundChoice::parse(raw, usage),
                    Err(SoundChoiceError::Unrecognised),
                    "{raw:?}"
                );
            }
        }
    }

    #[test]
    fn a_64_character_id_is_the_longest_accepted() {
        let id = "a".repeat(MAX_THEME_ID_LEN);
        assert!(is_theme_id(&id));
        assert!(!is_theme_id(&format!("{id}a")));
        assert!(is_theme_id("0-9"));
        assert!(!is_theme_id(""));
    }

    #[test]
    fn config_strings_round_trip() {
        for choice in [
            SoundChoice::None,
            SoundChoice::DesktopBell,
            SoundChoice::Theme("complete".into()),
            SoundChoice::File("/srv/u/My \"Sounds\"/ding\\1.wav".into()),
        ] {
            assert_eq!(
                SoundChoice::parse(&choice.to_config_string(), SoundUse::Bell),
                Ok(choice)
            );
        }
        assert_eq!(SoundChoice::Theme("x".into()).to_config_string(), "theme:x");
    }

    #[test]
    fn defaults_differ_by_use() {
        assert_eq!(
            SoundUse::Notification.default_choice(),
            SoundChoice::Theme("message-new-instant".into())
        );
        assert_eq!(SoundUse::Bell.default_choice(), SoundChoice::DesktopBell);
    }
}
