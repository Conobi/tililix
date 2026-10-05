//! The escalation table: which surfaces one event reaches.

use super::{BellSettings, NotificationSettings, RouteInputs, Routing, SoundChoice, Visibility};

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
/// one. `route` decides whether a notification for a hidden pane becomes a
/// toast or a desktop notification; bells ignore it. Notifications switched
/// off reach nothing; a bell reaches what its [`BellSettings`] allow.
pub fn escalate(
    kind: EventKind,
    visibility: Visibility,
    tab_selected: bool,
    settings: &NotificationSettings,
    route: RouteInputs,
) -> Surfaces {
    match kind {
        EventKind::Notification if settings.desktop => {
            notification_surfaces(visibility, tab_selected, route)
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

/// A focused pane gets nothing and a visible one a highlight, whatever the
/// route. A background tab toasts, unless system-only has a server to post
/// to. An inactive window highlights and posts as [`inactive_post`] says.
fn notification_surfaces(
    visibility: Visibility,
    tab_selected: bool,
    route: RouteInputs,
) -> Surfaces {
    let to_desktop = route.routing == Routing::SystemOnly && route.server;
    match visibility {
        Visibility::Focused => Surfaces::empty(),
        Visibility::VisibleUnfocused => Surfaces::HIGHLIGHT,
        Visibility::BackgroundTab if to_desktop => Surfaces::DESKTOP | Surfaces::TAB_ATTENTION,
        Visibility::BackgroundTab => Surfaces::TOAST | Surfaces::TAB_ATTENTION,
        Visibility::WindowInactive => {
            Surfaces::HIGHLIGHT | hidden_tab(tab_selected) | inactive_post(route)
        }
    }
}

/// How a notification from an inactive window is posted: on the desktop, as
/// a toast in the active Tililix window, or not at all (system-only with no
/// server and no Tililix window to toast in). With no server, a desktop post
/// keeps the in-app marks only, and still marks the window urgent.
fn inactive_post(route: RouteInputs) -> Surfaces {
    match route.routing {
        Routing::Automatic => Surfaces::DESKTOP,
        Routing::PreferInWindow if route.other_window_active => Surfaces::TOAST,
        Routing::PreferInWindow => Surfaces::DESKTOP,
        Routing::SystemOnly if route.server => Surfaces::DESKTOP,
        Routing::SystemOnly if route.other_window_active => Surfaces::TOAST,
        Routing::SystemOnly => Surfaces::empty(),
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
    use crate::notify::{
        BellSettings, NotificationSettings, RouteInputs, Routing, SoundChoice, Visibility,
    };

    const NONE: Surfaces = Surfaces::empty();
    const H: Surfaces = Surfaces::HIGHLIGHT;
    const T: Surfaces = Surfaces::TAB_ATTENTION;
    const TOAST: Surfaces = Surfaces::TOAST;
    const D: Surfaces = Surfaces::DESKTOP;
    const S: Surfaces = Surfaces::SOUND;
    const F: Surfaces = Surfaces::FLASH;

    /// A row of the routing table: the pane's visibility, an inactive
    /// window split by whether another Tililix window is active.
    #[derive(Debug, Clone, Copy)]
    enum Row {
        Focused,
        VisibleUnfocused,
        BackgroundTab,
        InactiveOtherActive,
        InactiveNoneActive,
    }

    /// The routing table for a pane whose tab is the selected one; an
    /// inactive window adds `T` when it is not. Columns: automatic,
    /// prefer-in-window, system-only with a server, system-only without.
    const ROUTING_TABLE: [(Row, [Surfaces; 4]); 5] = [
        (Row::Focused, [NONE, NONE, NONE, NONE]),
        (Row::VisibleUnfocused, [H, H, H, H]),
        (
            Row::BackgroundTab,
            [TOAST.union(T), TOAST.union(T), D.union(T), TOAST.union(T)],
        ),
        (
            Row::InactiveOtherActive,
            [D.union(H), TOAST.union(H), D.union(H), TOAST.union(H)],
        ),
        (
            Row::InactiveNoneActive,
            [D.union(H), D.union(H), D.union(H), H],
        ),
    ];

    /// The visibility of `row`, and the `other_window_active` values it
    /// covers. In the rows of an active window the flag cannot matter, so
    /// both values are checked.
    fn cases(row: Row) -> (Visibility, &'static [bool]) {
        match row {
            Row::Focused => (Visibility::Focused, &[false, true]),
            Row::VisibleUnfocused => (Visibility::VisibleUnfocused, &[false, true]),
            Row::BackgroundTab => (Visibility::BackgroundTab, &[false, true]),
            Row::InactiveOtherActive => (Visibility::WindowInactive, &[true]),
            Row::InactiveNoneActive => (Visibility::WindowInactive, &[false]),
        }
    }

    fn column(routing: Routing, server: bool) -> usize {
        match routing {
            Routing::Automatic => 0,
            Routing::PreferInWindow => 1,
            Routing::SystemOnly if server => 2,
            Routing::SystemOnly => 3,
        }
    }

    fn routes() -> Vec<RouteInputs> {
        let mut out = Vec::new();
        for routing in Routing::ALL {
            for server in [true, false] {
                for other_window_active in [true, false] {
                    out.push(RouteInputs {
                        routing,
                        server,
                        other_window_active,
                    });
                }
            }
        }
        out
    }

    #[test]
    fn notifications_follow_the_routing_table() {
        let off = NotificationSettings {
            desktop: false,
            ..Default::default()
        };
        let mut checked = 0;
        for (row, columns) in ROUTING_TABLE {
            let (vis, others) = cases(row);
            for &other_window_active in others {
                for routing in Routing::ALL {
                    for server in [true, false] {
                        for selected in [true, false] {
                            let route = RouteInputs {
                                routing,
                                server,
                                other_window_active,
                            };
                            let mut want = columns[column(routing, server)];
                            if vis == Visibility::WindowInactive && !selected {
                                want |= T;
                            }
                            assert_eq!(
                                escalate(
                                    EventKind::Notification,
                                    vis,
                                    selected,
                                    &NotificationSettings::default(),
                                    route
                                ),
                                want,
                                "{row:?} {route:?} selected={selected}"
                            );
                            assert_eq!(
                                escalate(EventKind::Notification, vis, selected, &off, route),
                                NONE,
                                "switched off: {row:?} {route:?}"
                            );
                            checked += 1;
                        }
                    }
                }
            }
        }
        // Every visibility × other window active × routing × server × selected.
        assert_eq!(checked, 4 * 2 * 3 * 2 * 2);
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
    fn bells_follow_their_table_masked_by_their_settings_whatever_the_route() {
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
                        for route in routes() {
                            assert_eq!(
                                escalate(EventKind::Bell, vis, selected, &settings, route),
                                want,
                                "{vis:?} selected={selected} {settings:?} {route:?}"
                            );
                        }
                    }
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
            for route in routes() {
                let bell = escalate(EventKind::Bell, vis, selected, &on, route);
                let note = escalate(EventKind::Notification, vis, selected, &on, route);
                assert!(!bell.intersects(TOAST | D), "{vis:?} {route:?}: {bell:?}");
                assert!(!note.intersects(S | F), "{vis:?} {route:?}: {note:?}");
                if vis == Visibility::Focused {
                    assert!(!(bell | note).intersects(H | T), "{vis:?} {route:?}");
                }
            }
        }
    }
}
