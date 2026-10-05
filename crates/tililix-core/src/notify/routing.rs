//! The two notification settings shared by every profile (`[notifications]`
//! in the config), and what routing reads from the view.

/// Where in-window toasts appear. TOML: `"top-right"`, `"top-center"`,
/// `"bottom-center"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToastPosition {
    #[default]
    TopRight,
    TopCenter,
    BottomCenter,
}

impl ToastPosition {
    /// Every position, in the preferences' order.
    pub const ALL: [Self; 3] = [Self::TopRight, Self::TopCenter, Self::BottomCenter];

    /// Parses the TOML spelling (exact); `None` for anything else.
    pub fn from_config_str(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_config_str() == s)
    }

    /// The TOML spelling, the inverse of [`Self::from_config_str`].
    pub fn as_config_str(self) -> &'static str {
        match self {
            Self::TopRight => "top-right",
            Self::TopCenter => "top-center",
            Self::BottomCenter => "bottom-center",
        }
    }

    /// Anchored to the window's top edge; otherwise to its bottom edge.
    pub fn at_top(self) -> bool {
        self != Self::BottomCenter
    }
}

/// Whether a notification for a pane the user cannot see becomes a toast or
/// a desktop notification. Bells and progress never depend on it. TOML:
/// `"automatic"`, `"prefer-in-window"`, `"system-only"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Routing {
    /// Toasts for background tabs, desktop notifications for inactive windows.
    #[default]
    Automatic,
    /// A toast in the active Tililix window rather than a desktop
    /// notification, whenever one is active.
    PreferInWindow,
    /// Desktop notifications instead of toasts while a notification server
    /// is available.
    SystemOnly,
}

impl Routing {
    /// Every mode, in the preferences' order.
    pub const ALL: [Self; 3] = [Self::Automatic, Self::PreferInWindow, Self::SystemOnly];

    /// Parses the TOML spelling (exact); `None` for anything else.
    pub fn from_config_str(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_config_str() == s)
    }

    /// The TOML spelling, the inverse of [`Self::from_config_str`].
    pub fn as_config_str(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::PreferInWindow => "prefer-in-window",
            Self::SystemOnly => "system-only",
        }
    }
}

/// `[notifications]`: toast placement and routing for every profile. Read
/// when an event or a toast happens, so toasts already shown keep their place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GlobalNotificationSettings {
    pub toast_position: ToastPosition,
    pub routing: Routing,
}

/// What routing reads beyond the pane's own visibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RouteInputs {
    pub routing: Routing,
    /// A desktop notification backend is selected. An fd.o server that the
    /// bus starts on the first post counts.
    pub server: bool,
    /// Another Tililix window is the active toplevel, or a dialog of one is.
    pub other_window_active: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_round_trip_and_are_exact() {
        for p in ToastPosition::ALL {
            assert_eq!(ToastPosition::from_config_str(p.as_config_str()), Some(p));
        }
        for r in Routing::ALL {
            assert_eq!(Routing::from_config_str(r.as_config_str()), Some(r));
        }
        for bad in ["top_right", "Top-Right", "top-right ", "", "left"] {
            assert_eq!(ToastPosition::from_config_str(bad), None, "{bad:?}");
        }
        for bad in ["prefer_in_window", "Automatic", "system", "auto", ""] {
            assert_eq!(Routing::from_config_str(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn defaults_and_edges() {
        let d = GlobalNotificationSettings::default();
        assert_eq!(
            (d.toast_position, d.routing),
            (ToastPosition::TopRight, Routing::Automatic)
        );
        assert_eq!(
            ToastPosition::ALL.map(ToastPosition::at_top),
            [true, true, false]
        );
        assert_eq!(
            RouteInputs::default(),
            RouteInputs {
                routing: Routing::Automatic,
                server: false,
                other_window_active: false
            }
        );
    }
}
