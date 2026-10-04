//! The escalation table: which surfaces one event reaches.

use super::{BellMode, NotificationSettings, Visibility};

bitflags::bitflags! {
    /// The surfaces one event reaches.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Surfaces: u8 {
        /// Accent on the pane (header icon, outline).
        const HIGHLIGHT     = 1;
        /// Tab-page attention and indicator.
        const TAB_ATTENTION = 1 << 1;
        /// An in-window toast.
        const TOAST         = 1 << 2;
        /// A desktop notification.
        const DESKTOP       = 1 << 3;
        /// Beep or flash, per the bell mode.
        const ALERT         = 1 << 4;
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
/// one. A kind switched off in `settings` reaches nothing.
pub fn escalate(
    kind: EventKind,
    visibility: Visibility,
    tab_selected: bool,
    settings: &NotificationSettings,
) -> Surfaces {
    let enabled = match kind {
        EventKind::Notification => settings.desktop,
        EventKind::Bell => settings.bell != BellMode::Off,
    };
    if !enabled {
        return Surfaces::empty();
    }
    let hidden_tab = if tab_selected {
        Surfaces::empty()
    } else {
        Surfaces::TAB_ATTENTION
    };
    match (kind, visibility) {
        (EventKind::Notification, Visibility::Focused) => Surfaces::empty(),
        (EventKind::Notification, Visibility::VisibleUnfocused) => Surfaces::HIGHLIGHT,
        (EventKind::Notification, Visibility::BackgroundTab) => {
            Surfaces::TOAST | Surfaces::TAB_ATTENTION
        }
        (EventKind::Notification, Visibility::WindowInactive) => {
            Surfaces::DESKTOP | Surfaces::HIGHLIGHT | hidden_tab
        }
        (EventKind::Bell, Visibility::Focused) => Surfaces::ALERT,
        (EventKind::Bell, Visibility::VisibleUnfocused) => Surfaces::ALERT | Surfaces::HIGHLIGHT,
        (EventKind::Bell, Visibility::BackgroundTab) => Surfaces::TAB_ATTENTION,
        (EventKind::Bell, Visibility::WindowInactive) => {
            Surfaces::ALERT | Surfaces::HIGHLIGHT | hidden_tab
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::{BellMode, NotificationSettings, Visibility};

    const NONE: Surfaces = Surfaces::empty();
    const H: Surfaces = Surfaces::HIGHLIGHT;
    const T: Surfaces = Surfaces::TAB_ATTENTION;
    const TOAST: Surfaces = Surfaces::TOAST;
    const D: Surfaces = Surfaces::DESKTOP;
    const A: Surfaces = Surfaces::ALERT;

    /// The table, with the tab-selected flag spelled out. Every
    /// (kind, visibility, tab_selected) combination appears once.
    fn table() -> Vec<(EventKind, Visibility, bool, Surfaces)> {
        use EventKind::*;
        use Visibility::*;
        vec![
            (Notification, Focused, true, NONE),
            (Notification, Focused, false, NONE),
            (Notification, VisibleUnfocused, true, H),
            (Notification, VisibleUnfocused, false, H),
            (Notification, BackgroundTab, true, TOAST.union(T)),
            (Notification, BackgroundTab, false, TOAST.union(T)),
            (Notification, WindowInactive, true, D.union(H)),
            (Notification, WindowInactive, false, D.union(H).union(T)),
            (Bell, Focused, true, A),
            (Bell, Focused, false, A),
            (Bell, VisibleUnfocused, true, A.union(H)),
            (Bell, VisibleUnfocused, false, A.union(H)),
            (Bell, BackgroundTab, true, T),
            (Bell, BackgroundTab, false, T),
            (Bell, WindowInactive, true, A.union(H)),
            (Bell, WindowInactive, false, A.union(H).union(T)),
        ]
    }

    #[test]
    fn escalation_matches_the_table_for_every_setting() {
        for (kind, vis, selected, expected) in table() {
            for bell in [BellMode::System, BellMode::Visual, BellMode::Off] {
                for desktop in [true, false] {
                    for progress in [true, false] {
                        let settings = NotificationSettings {
                            bell,
                            desktop,
                            progress,
                            ..Default::default()
                        };
                        let enabled = match kind {
                            EventKind::Notification => desktop,
                            EventKind::Bell => bell != BellMode::Off,
                        };
                        let want = if enabled { expected } else { NONE };
                        assert_eq!(
                            escalate(kind, vis, selected, &settings),
                            want,
                            "{kind:?} {vis:?} selected={selected} {settings:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn bells_never_toast_or_post_and_focus_never_marks() {
        for (kind, vis, selected, _) in table() {
            let s = escalate(kind, vis, selected, &NotificationSettings::default());
            if kind == EventKind::Bell {
                assert!(!s.intersects(TOAST | D), "{vis:?}: {s:?}");
            }
            if vis == Visibility::Focused {
                assert!(!s.intersects(H | T), "{kind:?}: {s:?}");
            }
        }
    }
}
