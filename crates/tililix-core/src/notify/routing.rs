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

/// The terminal palette colour that marks attention in a pane without a
/// context colour: one of the six ANSI hues or its bright variant, taken
/// from the pane's own colour scheme. TOML: `"red"` … `"bright-cyan"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AccentColor {
    Red,
    #[default]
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
}

impl AccentColor {
    /// Every choice, in the preferences' order.
    pub const ALL: [Self; 12] = [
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
    ];

    /// Parses the TOML spelling (exact); `None` for anything else.
    pub fn from_config_str(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_config_str() == s)
    }

    /// The TOML spelling, the inverse of [`Self::from_config_str`].
    pub fn as_config_str(self) -> &'static str {
        match self {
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
        }
    }

    /// The ANSI index: 1–6 for the hues, 9–14 for the bright variants.
    pub fn palette_index(self) -> usize {
        let i = Self::ALL
            .iter()
            .position(|a| *a == self)
            .expect("ALL lists every variant");
        if i < 6 {
            i + 1
        } else {
            i + 3
        }
    }
}

/// What marks a pane's attention (header tint, progress pie, tab and corner
/// indicators, toast accents): its context colour when it has one, else
/// `accent` from its scheme's `palette`.
pub fn attention_rgb(
    context: Option<(u8, u8, u8)>,
    palette: &[crate::HexColor; 16],
    accent: AccentColor,
) -> (u8, u8, u8) {
    context.unwrap_or_else(|| {
        let c = palette[accent.palette_index()];
        (c.r, c.g, c.b)
    })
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

/// `[notifications]`: toast placement, routing and the attention colour for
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
    fn accent_colours_are_the_six_hues_and_their_bright_variants() {
        assert_eq!(
            AccentColor::ALL.map(AccentColor::palette_index),
            [1, 2, 3, 4, 5, 6, 9, 10, 11, 12, 13, 14]
        );
        assert_eq!(AccentColor::default(), AccentColor::Green);
        assert_eq!(AccentColor::Green.palette_index(), 2);
        assert_eq!(AccentColor::BrightMagenta.as_config_str(), "bright-magenta");
    }

    #[test]
    fn the_attention_colour_is_the_context_colour_else_the_palette_accent() {
        let mut palette = [crate::HexColor { r: 0, g: 0, b: 0 }; 16];
        palette[2] = crate::HexColor { r: 1, g: 2, b: 3 };
        palette[12] = crate::HexColor { r: 4, g: 5, b: 6 };
        assert_eq!(attention_rgb(None, &palette, AccentColor::Green), (1, 2, 3));
        assert_eq!(
            attention_rgb(None, &palette, AccentColor::BrightBlue),
            (4, 5, 6)
        );
        assert_eq!(
            attention_rgb(Some((9, 9, 9)), &palette, AccentColor::Green),
            (9, 9, 9),
            "a context colour wins"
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
                AccentColor::Green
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
