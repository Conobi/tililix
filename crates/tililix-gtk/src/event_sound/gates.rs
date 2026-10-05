//! The user's switches that silence a locally played event sound:
//! `gtk-enable-event-sounds`, and on GNOME, Do Not Disturb and this app's
//! notification settings. Previews ignore them.

use gio::prelude::*;

const GNOME_SCHEMA: &str = "org.gnome.desktop.notifications";
const GNOME_APP_SCHEMA: &str = "org.gnome.desktop.notifications.application";

/// The switches that silence a locally played sound.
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
pub(crate) struct GnomeSettings {
    global: gio::Settings,
    app: gio::Settings,
}

impl GnomeSettings {
    /// `None` unless both schemas are installed with every key read below.
    /// GSettings aborts the process on a missing schema or key, so nothing is
    /// opened by name.
    pub(crate) fn open(app_id: &str) -> Option<Self> {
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

    pub(crate) fn read(&self) -> GnomeGates {
        GnomeGates {
            banners: self.global.boolean("show-banners"),
            app_enabled: self.app.boolean("enable"),
            app_banners: self.app.boolean("show-banners"),
            app_sound_alerts: self.app.boolean("enable-sound-alerts"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
