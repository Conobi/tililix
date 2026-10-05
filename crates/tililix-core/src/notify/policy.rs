//! The escalation table: which surfaces one event reaches.

use super::{BellSettings, NotificationSettings, SoundChoice, Visibility};

bitflags::bitflags! {
    /// The surfaces one event reaches.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Surfaces: u8 {
        /// The pane's header tint and icon, or its corner indicator.
        const HIGHLIGHT     = 1;
        /// Tab-page attention and indicator.
        const TAB_ATTENTION = 1 << 1;
        /// An in-window toast.
        const TOAST         = 1 << 2;
        /// A desktop notification.
        const DESKTOP       = 1 << 3;
        /// The bell's sound.
        const SOUND         = 1 << 4;
        /// A brief flash of the pane.
        const FLASH         = 1 << 5;
    }
}

/// The two event kinds that escalate. Progress never does: it only
/// updates the pane and tab indicators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    /// OSC 9/777.
    Notification,
    Bell,
}

/// The escalation table. `tab_selected` matters only for an inactive window,
/// where tab attention is added only if the pane's tab is not the selected
/// one. Notifications switched off reach nothing; a bell reaches what its
/// [`BellSettings`] allow.
pub fn escalate(
    kind: EventKind,
    visibility: Visibility,
    tab_selected: bool,
    settings: &NotificationSettings,
) -> Surfaces {
    match kind {
        EventKind::Notification if settings.desktop => {
            notification_surfaces(visibility, tab_selected)
        }
        EventKind::Notification => Surfaces::empty(),
        EventKind::Bell => bell_surfaces(visibility, tab_selected, &settings.bell),
    }
}

fn hidden_tab(tab_selected: bool) -> Surfaces {
    if tab_selected {
        Surfaces::empty()
    } else {
        Surfaces::TAB_ATTENTION
    }
}

fn notification_surfaces(visibility: Visibility, tab_selected: bool) -> Surfaces {
    match visibility {
        Visibility::Focused => Surfaces::empty(),
        Visibility::VisibleUnfocused => Surfaces::HIGHLIGHT,
        Visibility::BackgroundTab => Surfaces::TOAST | Surfaces::TAB_ATTENTION,
        Visibility::WindowInactive => {
            Surfaces::DESKTOP | Surfaces::HIGHLIGHT | hidden_tab(tab_selected)
        }
    }
}

/// Every bell sounds; it flashes wherever the pane is on screen; it marks
/// the header unless the pane is focused or hidden, and the tab when the
/// tab is not the one in front. `bell` then removes what it switches off.
fn bell_surfaces(visibility: Visibility, tab_selected: bool, bell: &BellSettings) -> Surfaces {
    let full = match visibility {
        Visibility::Focused => Surfaces::SOUND | Surfaces::FLASH,
        Visibility::VisibleUnfocused => Surfaces::SOUND | Surfaces::FLASH | Surfaces::HIGHLIGHT,
        Visibility::BackgroundTab => Surfaces::SOUND | Surfaces::TAB_ATTENTION,
        Visibility::WindowInactive => {
            Surfaces::SOUND | Surfaces::FLASH | Surfaces::HIGHLIGHT | hidden_tab(tab_selected)
        }
    };
    let mut allowed = Surfaces::all();
    if bell.sound == SoundChoice::None {
        allowed.remove(Surfaces::SOUND);
    }
    if !bell.flash {
        allowed.remove(Surfaces::FLASH);
    }
    if !bell.indicator {
        allowed.remove(Surfaces::HIGHLIGHT | Surfaces::TAB_ATTENTION);
    }
    full & allowed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::{BellSettings, NotificationSettings, SoundChoice, Visibility};

    const NONE: Surfaces = Surfaces::empty();
    const H: Surfaces = Surfaces::HIGHLIGHT;
    const T: Surfaces = Surfaces::TAB_ATTENTION;
    const TOAST: Surfaces = Surfaces::TOAST;
    const D: Surfaces = Surfaces::DESKTOP;
    const S: Surfaces = Surfaces::SOUND;
    const F: Surfaces = Surfaces::FLASH;

    /// The notification rows.
    fn notification_table() -> Vec<(Visibility, bool, Surfaces)> {
        use Visibility::*;
        vec![
            (Focused, true, NONE),
            (Focused, false, NONE),
            (VisibleUnfocused, true, H),
            (VisibleUnfocused, false, H),
            (BackgroundTab, true, TOAST.union(T)),
            (BackgroundTab, false, TOAST.union(T)),
            (WindowInactive, true, D.union(H)),
            (WindowInactive, false, D.union(H).union(T)),
        ]
    }

    /// The bell rows with every setting on.
    fn bell_table() -> Vec<(Visibility, bool, Surfaces)> {
        use Visibility::*;
        vec![
            (Focused, true, S.union(F)),
            (Focused, false, S.union(F)),
            (VisibleUnfocused, true, S.union(F).union(H)),
            (VisibleUnfocused, false, S.union(F).union(H)),
            (BackgroundTab, true, S.union(T)),
            (BackgroundTab, false, S.union(T)),
            (WindowInactive, true, S.union(F).union(H)),
            (WindowInactive, false, S.union(F).union(H).union(T)),
        ]
    }

    fn sounds() -> [SoundChoice; 4] {
        [
            SoundChoice::DesktopBell,
            SoundChoice::None,
            SoundChoice::Theme("bell".into()),
            SoundChoice::File("/s/b.wav".into()),
        ]
    }

    #[test]
    fn bells_follow_the_table_masked_by_their_settings() {
        for (vis, selected, full) in bell_table() {
            for sound in sounds() {
                for flash in [true, false] {
                    for indicator in [true, false] {
                        let bell = BellSettings {
                            sound: sound.clone(),
                            flash,
                            indicator,
                        };
                        let mut want = full;
                        if sound == SoundChoice::None {
                            want.remove(S);
                        }
                        if !flash {
                            want.remove(F);
                        }
                        if !indicator {
                            want.remove(H | T);
                        }
                        let settings = NotificationSettings {
                            bell,
                            ..Default::default()
                        };
                        assert_eq!(
                            escalate(EventKind::Bell, vis, selected, &settings),
                            want,
                            "{vis:?} selected={selected} {settings:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn notifications_follow_their_table_whatever_the_bell_says() {
        for (vis, selected, expected) in notification_table() {
            for desktop in [true, false] {
                for indicator in [true, false] {
                    let settings = NotificationSettings {
                        desktop,
                        bell: BellSettings {
                            sound: SoundChoice::None,
                            flash: false,
                            indicator,
                        },
                        ..Default::default()
                    };
                    let want = if desktop { expected } else { NONE };
                    assert_eq!(
                        escalate(EventKind::Notification, vis, selected, &settings),
                        want,
                        "{vis:?} selected={selected} {settings:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn bells_never_toast_or_post_notifications_never_ring_and_focus_never_marks() {
        let on = NotificationSettings {
            bell: BellSettings {
                flash: true,
                ..Default::default()
            },
            ..Default::default()
        };
        for (vis, selected, _) in bell_table() {
            let bell = escalate(EventKind::Bell, vis, selected, &on);
            let note = escalate(EventKind::Notification, vis, selected, &on);
            assert!(!bell.intersects(TOAST | D), "{vis:?}: {bell:?}");
            assert!(!note.intersects(S | F), "{vis:?}: {note:?}");
            if vis == Visibility::Focused {
                assert!(!(bell | note).intersects(H | T), "{vis:?}");
            }
        }
    }
}
