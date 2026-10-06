//! The notification settings shared by every profile (`[notifications]` in
//! the config), and what routing reads from the view.

/// Where in-window toasts appear: an edge (top or bottom) and a column.
/// TOML: `"top-left"` … `"bottom-right"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToastPosition {
    TopLeft,
    TopCenter,
    #[default]
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

/// The horizontal part of a [`ToastPosition`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Column {
    Left,
    Center,
    Right,
}

impl ToastPosition {
    /// Every position, in the preferences' order.
    pub const ALL: [Self; 6] = [
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];

    /// Parses the TOML spelling (exact); `None` for anything else.
    pub fn from_config_str(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_config_str() == s)
    }

    /// The TOML spelling, the inverse of [`Self::from_config_str`].
    pub fn as_config_str(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::TopCenter => "top-center",
            Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomCenter => "bottom-center",
            Self::BottomRight => "bottom-right",
        }
    }

    /// Anchored to the window's top edge; otherwise to its bottom edge.
    pub fn at_top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopCenter | Self::TopRight)
    }

    pub fn column(self) -> Column {
        match self {
            Self::TopLeft | Self::BottomLeft => Column::Left,
            Self::TopCenter | Self::BottomCenter => Column::Center,
            Self::TopRight | Self::BottomRight => Column::Right,
        }
    }
}

/// What marks attention and paints the selection in a pane without a context
/// colour. TOML: `"auto"`, `"red"` … `"bright-cyan"`, `"system"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AccentColor {
    /// Derived from the pane's scheme (see [`crate::accent::AccentSource::Auto`]).
    #[default]
    Auto,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    BrightRed,
    BrightGreen,
    BrightYellow,
    BrightBlue,
    BrightMagenta,
    BrightCyan,
    /// The desktop's accent colour, as libadwaita reports it.
    System,
}

impl AccentColor {
    /// Every choice, in the preferences' order.
    pub const ALL: [Self; 14] = [
        Self::Auto,
        Self::Red,
        Self::Green,
        Self::Yellow,
        Self::Blue,
        Self::Magenta,
        Self::Cyan,
        Self::BrightRed,
        Self::BrightGreen,
        Self::BrightYellow,
        Self::BrightBlue,
        Self::BrightMagenta,
        Self::BrightCyan,
        Self::System,
    ];

    /// Parses the TOML spelling (exact); `None` for anything else.
    pub fn from_config_str(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_config_str() == s)
    }

    /// The TOML spelling, the inverse of [`Self::from_config_str`].
    pub fn as_config_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Red => "red",
            Self::Green => "green",
            Self::Yellow => "yellow",
            Self::Blue => "blue",
            Self::Magenta => "magenta",
            Self::Cyan => "cyan",
            Self::BrightRed => "bright-red",
            Self::BrightGreen => "bright-green",
            Self::BrightYellow => "bright-yellow",
            Self::BrightBlue => "bright-blue",
            Self::BrightMagenta => "bright-magenta",
            Self::BrightCyan => "bright-cyan",
            Self::System => "system",
        }
    }

    /// What the scheme-derived accent starts from; `None` for `System`,
    /// which no scheme can produce. ANSI picks are indices 1–6 and 9–14.
    pub fn source(self) -> Option<crate::accent::AccentSource> {
        use crate::accent::AccentSource::{Ansi, Auto};
        Some(match self {
            Self::Auto => Auto,
            Self::Red => Ansi(1),
            Self::Green => Ansi(2),
            Self::Yellow => Ansi(3),
            Self::Blue => Ansi(4),
            Self::Magenta => Ansi(5),
            Self::Cyan => Ansi(6),
            Self::BrightRed => Ansi(9),
            Self::BrightGreen => Ansi(10),
            Self::BrightYellow => Ansi(11),
            Self::BrightBlue => Ansi(12),
            Self::BrightMagenta => Ansi(13),
            Self::BrightCyan => Ansi(14),
            Self::System => return None,
        })
    }

    /// The accent this setting derives from `scheme`; `None` for `System`,
    /// whose colour only libadwaita knows.
    pub fn scheme_accent(self, scheme: &crate::ColorScheme) -> Option<crate::accent::Accent> {
        self.source()
            .map(|source| crate::accent::derive_accent(scheme, source))
    }
}

/// What marks a pane's attention (header tint, progress pie, tab and corner
/// indicators, toast accents) and paints its selection: its context colour
/// when it has one, else the accent `accent` derives from `scheme`.
/// `system` is called only for [`AccentColor::System`]; it reads the
/// desktop accent, which core cannot see.
pub fn attention_rgb(
    context: Option<crate::accent::Rgb>,
    scheme: &crate::ColorScheme,
    accent: AccentColor,
    system: impl FnOnce() -> crate::accent::Rgb,
) -> crate::accent::Rgb {
    context.unwrap_or_else(|| accent.scheme_accent(scheme).map_or_else(system, |a| a.fill))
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

/// `[notifications]`: toast placement, routing and the accent colour for
/// every profile. Read when an event or a toast happens, so toasts already
/// shown keep their place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GlobalNotificationSettings {
    pub toast_position: ToastPosition,
    pub routing: Routing,
    pub accent_color: AccentColor,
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
        for a in AccentColor::ALL {
            assert_eq!(AccentColor::from_config_str(a.as_config_str()), Some(a));
        }
        for bad in ["top_right", "Top-Right", "top-right ", "", "left", "center"] {
            assert_eq!(ToastPosition::from_config_str(bad), None, "{bad:?}");
        }
        for bad in ["prefer_in_window", "Automatic", "system", "auto", ""] {
            assert_eq!(Routing::from_config_str(bad), None, "{bad:?}");
        }
        for bad in [
            "Green",
            "bright_green",
            "2",
            "black",
            "white",
            "bright-black",
            "Auto",
            "System",
            "theme",
            "auto ",
            "",
        ] {
            assert_eq!(AccentColor::from_config_str(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn every_position_of_the_three_released_ones_still_parses() {
        for old in ["top-right", "top-center", "bottom-center"] {
            assert!(ToastPosition::from_config_str(old).is_some(), "{old}");
        }
    }

    #[test]
    fn six_positions_on_two_edges_and_three_columns() {
        use ToastPosition as P;
        assert_eq!(
            P::ALL.map(P::as_config_str),
            [
                "top-left",
                "top-center",
                "top-right",
                "bottom-left",
                "bottom-center",
                "bottom-right"
            ]
        );
        assert_eq!(
            P::ALL.map(P::at_top),
            [true, true, true, false, false, false]
        );
        assert_eq!(
            P::ALL.map(P::column),
            [
                Column::Left,
                Column::Center,
                Column::Right,
                Column::Left,
                Column::Center,
                Column::Right
            ]
        );
    }

    #[test]
    fn accent_choices_are_auto_the_ansi_hues_and_system() {
        use crate::accent::AccentSource::{Ansi, Auto};
        assert_eq!(
            AccentColor::ALL.map(AccentColor::source),
            [
                Some(Auto),
                Some(Ansi(1)),
                Some(Ansi(2)),
                Some(Ansi(3)),
                Some(Ansi(4)),
                Some(Ansi(5)),
                Some(Ansi(6)),
                Some(Ansi(9)),
                Some(Ansi(10)),
                Some(Ansi(11)),
                Some(Ansi(12)),
                Some(Ansi(13)),
                Some(Ansi(14)),
                None,
            ]
        );
        assert_eq!(AccentColor::default(), AccentColor::Auto);
        assert_eq!(AccentColor::Auto.as_config_str(), "auto");
        assert_eq!(AccentColor::System.as_config_str(), "system");
        assert_eq!(AccentColor::BrightMagenta.as_config_str(), "bright-magenta");
    }

    #[test]
    fn a_setting_gives_its_scheme_accent_and_system_none() {
        use crate::accent::{derive_accent, AccentSource};
        let no_user_schemes = std::collections::HashMap::new();
        let (scheme, _) = crate::resolve_color_scheme("dracula", &no_user_schemes);
        assert_eq!(
            AccentColor::Auto.scheme_accent(scheme),
            Some(derive_accent(scheme, AccentSource::Auto))
        );
        assert_eq!(
            AccentColor::Blue.scheme_accent(scheme),
            Some(derive_accent(scheme, AccentSource::Ansi(4)))
        );
        assert_eq!(AccentColor::System.scheme_accent(scheme), None);
    }

    #[test]
    fn the_attention_colour_is_the_context_colour_else_the_scheme_accent() {
        use crate::accent::{derive_accent, AccentSource};
        let scheme = &crate::color_scheme::bundled_color_schemes()["dracula"];
        let no_system = || -> crate::accent::Rgb { panic!("only System reads the desktop accent") };
        assert_eq!(
            attention_rgb(None, scheme, AccentColor::Auto, no_system),
            derive_accent(scheme, AccentSource::Auto).fill
        );
        assert_eq!(
            attention_rgb(None, scheme, AccentColor::BrightBlue, no_system),
            derive_accent(scheme, AccentSource::Ansi(12)).fill
        );
        assert_eq!(
            attention_rgb(None, scheme, AccentColor::System, || (1, 2, 3)),
            (1, 2, 3)
        );
        assert_eq!(
            attention_rgb(Some((9, 9, 9)), scheme, AccentColor::System, no_system),
            (9, 9, 9),
            "a context colour wins, even over System"
        );
    }

    #[test]
    fn defaults_and_edges() {
        let d = GlobalNotificationSettings::default();
        assert_eq!(
            (d.toast_position, d.routing, d.accent_color),
            (
                ToastPosition::TopRight,
                Routing::Automatic,
                AccentColor::Auto
            )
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
