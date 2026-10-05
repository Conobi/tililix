//! `SoundChoice`, the value of the notification and bell `sound` settings,
//! and its TOML spelling.
//!
//! Pure: a file is only checked for its shape here. Whether it exists and
//! can be played is decided where it plays, before each use.

use std::path::{Path, PathBuf};

use super::sound_theme::EVENT_ID;

/// Longest sound-theme event id accepted.
pub const MAX_THEME_ID_LEN: usize = 64;
/// Longest custom sound path accepted, in bytes (Linux `PATH_MAX`).
const MAX_SOUND_PATH_BYTES: usize = 4096;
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
    /// A file the user chose: absolute, UTF-8, at most 4096 bytes, free of
    /// control and bidi-control characters.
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

/// Absolute, naming a file, at most 4096 bytes (`PATH_MAX`), and free of
/// control characters, line and paragraph separators and format
/// characters, so it survives the TOML writer and shows unchanged in
/// preference rows and log lines (a bidi control could make
/// `evil\u{202E}gpj.ogg` read as `evilggo.jpg`, a zero-width space hides).
pub fn is_file_path(raw: &str) -> bool {
    let path = Path::new(raw);
    raw.len() <= MAX_SOUND_PATH_BYTES
        && path.is_absolute()
        && path.file_name().is_some()
        && !raw
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') || is_format(c))
}

/// General category `Cf` (Unicode 16): the bidi controls, zero-width
/// characters, the BOM, soft hyphen, tags and other invisible formatting.
fn is_format(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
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
    fn bidi_controls_are_refused_in_file_paths() {
        let bidi = [
            '\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}',
            '\u{202E}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
        ];
        for c in bidi {
            let raw = format!("/srv/evil{c}gpj.ogg");
            for usage in BOTH {
                assert_eq!(
                    SoundChoice::parse(&raw, usage),
                    Err(SoundChoiceError::Unrecognised),
                    "U+{:04X}",
                    u32::from(c)
                );
            }
        }
        assert!(
            SoundChoice::parse("/srv/\u{05D0}\u{05D1}.ogg", SoundUse::Bell).is_ok(),
            "right-to-left letters are fine"
        );
    }

    #[test]
    fn separators_and_format_characters_are_refused_in_file_paths() {
        let refused = [
            '\u{2028}',
            '\u{2029}',
            '\u{00AD}',
            '\u{0600}',
            '\u{180E}',
            '\u{200B}',
            '\u{200C}',
            '\u{200D}',
            '\u{2060}',
            '\u{2064}',
            '\u{206F}',
            '\u{FEFF}',
            '\u{FFF9}',
            '\u{110BD}',
            '\u{1D173}',
            '\u{E0001}',
            '\u{E007F}',
        ];
        for c in refused {
            let raw = format!("/srv/a{c}b.ogg");
            assert!(!is_file_path(&raw), "U+{:04X}", u32::from(c));
            assert_eq!(
                SoundChoice::parse(&raw, SoundUse::Bell),
                Err(SoundChoiceError::Unrecognised),
                "U+{:04X}",
                u32::from(c)
            );
        }
        for ok in [
            "/srv/caf\u{e9}.ogg",
            "/srv/\u{4e2d}\u{6587}.wav",
            "/srv/a\u{0301}.ogg",
        ] {
            assert!(is_file_path(ok), "{ok:?}");
        }
    }

    #[test]
    fn file_paths_are_capped_at_4096_bytes() {
        let at_cap = format!("/{}", "a".repeat(MAX_SOUND_PATH_BYTES - 1));
        assert_eq!(at_cap.len(), MAX_SOUND_PATH_BYTES);
        assert!(SoundChoice::parse(&at_cap, SoundUse::Bell).is_ok());
        let over = format!("{at_cap}a");
        assert_eq!(
            SoundChoice::parse(&over, SoundUse::Bell),
            Err(SoundChoiceError::Unrecognised)
        );
        let multibyte = format!("/{}", "é".repeat(MAX_SOUND_PATH_BYTES / 2));
        assert_eq!(
            SoundChoice::parse(&multibyte, SoundUse::Notification),
            Err(SoundChoiceError::Unrecognised),
            "the cap counts bytes, not characters"
        );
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
