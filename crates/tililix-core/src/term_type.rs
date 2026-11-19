//! The `TERM` a pane's child gets: the profile's `term` choice resolved
//! against whether Tililix's own terminfo entry is installed.

/// Name of Tililix's own terminfo entry.
pub const TERM_TILILIX: &str = "xterm-tililix";

/// The entry every ncurses carries; a child gets it when ours is absent.
pub const TERM_FALLBACK: &str = "xterm-256color";

/// The profile's `term` key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TermChoice {
    /// `"auto"`: [`TERM_TILILIX`] when the entry is installed, else [`TERM_FALLBACK`].
    #[default]
    Auto,
    /// `"xterm-tililix"`: always, installed or not.
    XtermTililix,
    /// `"xterm-256color"`: always; the escape hatch for hosts that lack our entry.
    Xterm256Color,
}

impl TermChoice {
    /// Every choice, in the order the preferences list them.
    pub const ALL: [TermChoice; 3] = [Self::Auto, Self::XtermTililix, Self::Xterm256Color];

    /// Parses the config string; anything but the exact three values is `None`.
    pub fn from_config_str(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_config_str() == s)
    }

    /// The config string, also the `TERM` for the two explicit choices.
    pub fn as_config_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::XtermTililix => TERM_TILILIX,
            Self::Xterm256Color => TERM_FALLBACK,
        }
    }
}

/// The `TERM` for `choice`. `entry_installed` runs only for `Auto`, so an
/// explicit choice costs no filesystem probe.
pub fn resolve(choice: TermChoice, entry_installed: impl FnOnce() -> bool) -> &'static str {
    match choice {
        TermChoice::Auto if entry_installed() => TERM_TILILIX,
        TermChoice::Auto | TermChoice::Xterm256Color => TERM_FALLBACK,
        TermChoice::XtermTililix => TERM_TILILIX,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_strings_round_trip_and_nothing_else_parses() {
        for choice in TermChoice::ALL {
            assert_eq!(
                TermChoice::from_config_str(choice.as_config_str()),
                Some(choice)
            );
        }
        assert_eq!(TermChoice::from_config_str("auto"), Some(TermChoice::Auto));
        for bad in [
            "",
            "Auto",
            "xterm",
            "xterm-ghostty",
            "xterm-tililix ",
            "xterm-256color\n",
        ] {
            assert_eq!(TermChoice::from_config_str(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn auto_follows_the_probe_and_an_explicit_choice_ignores_it() {
        assert_eq!(resolve(TermChoice::Auto, || true), "xterm-tililix");
        assert_eq!(resolve(TermChoice::Auto, || false), "xterm-256color");
        assert_eq!(resolve(TermChoice::XtermTililix, || false), "xterm-tililix");
        assert_eq!(
            resolve(TermChoice::Xterm256Color, || true),
            "xterm-256color"
        );
    }

    #[test]
    fn an_explicit_choice_never_runs_the_probe() {
        for choice in [TermChoice::XtermTililix, TermChoice::Xterm256Color] {
            let _ = resolve(choice, || panic!("probed for an explicit choice"));
        }
    }

    #[test]
    fn auto_is_the_default() {
        assert_eq!(TermChoice::default(), TermChoice::Auto);
    }
}
