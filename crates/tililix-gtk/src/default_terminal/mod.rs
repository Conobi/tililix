//! Making Tililix the system's default terminal, and undoing it, without root and only on an
//! explicit click. Pure rules (validation, list transforms, state encoding) live in
//! `tililix_core::default_terminal`; this module does the I/O: probes, subprocesses, atomic
//! writes, the state file and the make-default/restore sequences with rollback.

mod env;
mod run;
mod state_file;
mod xdg;

#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;

pub(crate) use env::Env;

use tililix_i18n::gettext;

/// A place the default terminal is recorded, in write order. Plan 4 adds `Kde` and `Cinnamon`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Backend {
    Xdg,
}

/// What one available backend currently says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BackendStatus {
    pub backend: Backend,
    pub is_tililix: bool,
    /// The desktop id of the current default, when the backend names one.
    pub current_id: Option<String>,
}

/// The state of every available backend plus whether a state file exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    /// Available backends only, in [`Backend`] order.
    pub backends: Vec<BackendStatus>,
    pub has_state: bool,
}

impl Status {
    /// At least one backend is available; otherwise the rows stay hidden.
    pub(crate) fn supported(&self) -> bool {
        !self.backends.is_empty()
    }

    /// Every available backend names Tililix.
    pub(crate) fn is_default(&self) -> bool {
        self.supported() && self.backends.iter().all(|b| b.is_tililix)
    }

    /// The name of the terminal that is the default instead, for a row subtitle.
    pub(crate) fn display_name(&self) -> String {
        self.display_name_with(|id| {
            env::find_app_info(id).map(|info| gio::prelude::AppInfoExt::display_name(&info).to_string())
        })
    }

    /// [`Status::display_name`] with the id lookup injected: the first backend that does not
    /// point at Tililix, its id resolved; "Another terminal" when that fails, "Tililix" when
    /// none differs.
    fn display_name_with(&self, resolve: impl Fn(&str) -> Option<String>) -> String {
        let Some(other) = self.backends.iter().find(|b| !b.is_tililix) else {
            // Translators: [row-subtitle] Preferences › General › Default Terminal. Shown when Tililix is the default terminal. Max 30 chars.
            return gettext("Tililix");
        };
        other
            .current_id
            .as_deref()
            .and_then(resolve)
            .filter(|name| !name.is_empty())
            // Translators: [row-subtitle] Preferences › General › Default Terminal. Shown when the name of the current default terminal cannot be found. Max 30 chars.
            .unwrap_or_else(|| gettext("Another terminal"))
    }
}

/// Why a make-default or restore failed. Details of `Io` go to the log, not the toast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Error {
    Symlinked,
    TooLarge,
    NotUtf8,
    Io(String),
    Verify(Backend),
    Timeout,
    RollbackIncomplete,
}

impl Error {
    /// Wraps any displayable I/O failure.
    pub(crate) fn io(error: impl std::fmt::Display) -> Error {
        Error::Io(error.to_string())
    }

    /// The text of the failure toast.
    pub(crate) fn message(&self) -> String {
        match self {
            // Translators: [toast] Preferences › General › Default Terminal. A terminal list file is a symbolic link, so it was left alone. Max 60 chars.
            Error::Symlinked => gettext("The terminal list is managed by another program"),
            // Translators: [toast] Preferences › General › Default Terminal. A terminal list file is too big to edit safely. Max 60 chars.
            Error::TooLarge => gettext("The terminal list is too large to edit safely"),
            // Translators: [toast] Preferences › General › Default Terminal. A terminal list file does not hold valid text. Max 60 chars.
            Error::NotUtf8 => gettext("The terminal list is not valid text"),
            // Translators: [toast] Preferences › General › Default Terminal. Writing or reading the default terminal failed for another reason. Max 60 chars.
            Error::Io(_) => gettext("The default terminal could not be changed"),
            // Translators: [toast] Preferences › General › Default Terminal. The change was written but the system still names another terminal; it was undone. Max 60 chars.
            Error::Verify(_) => gettext("The system did not pick Tililix as the default"),
            // Translators: [toast] Preferences › General › Default Terminal. A system tool did not answer in time. Max 60 chars.
            Error::Timeout => gettext("A system tool did not answer in time"),
            // Translators: [toast] Preferences › General › Default Terminal. A change failed and going back also failed. Max 60 chars.
            Error::RollbackIncomplete => {
                gettext("The previous default terminal could not be fully restored")
            }
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    fn status(entries: &[(bool, Option<&str>)]) -> Status {
        Status {
            backends: entries
                .iter()
                .map(|(is_tililix, id)| BackendStatus {
                    backend: Backend::Xdg,
                    is_tililix: *is_tililix,
                    current_id: id.map(str::to_owned),
                })
                .collect(),
            has_state: false,
        }
    }

    fn resolve(id: &str) -> Option<String> {
        match id {
            "org.gnome.Ptyxis.desktop" => Some("Ptyxis".to_owned()),
            "empty.desktop" => Some(String::new()),
            _ => None,
        }
    }

    #[test]
    fn support_and_default_follow_the_available_backends() {
        assert!(!status(&[]).supported());
        assert!(!status(&[]).is_default(), "nothing available is not default");
        assert!(status(&[(true, None)]).is_default());
        assert!(!status(&[(true, None), (false, None)]).is_default());
    }

    #[test]
    fn the_display_name_is_the_first_other_terminal_resolved() {
        let ptyxis = status(&[(true, None), (false, Some("org.gnome.Ptyxis.desktop"))]);
        assert_eq!(ptyxis.display_name_with(resolve), "Ptyxis");
        assert_eq!(status(&[(true, None)]).display_name_with(resolve), "Tililix");
        for id in [None, Some("unknown.desktop"), Some("empty.desktop")] {
            assert_eq!(
                status(&[(false, id)]).display_name_with(resolve),
                "Another terminal",
                "{id:?}"
            );
        }
    }

    #[test]
    fn every_failure_has_a_nonempty_message_that_hides_io_details() {
        let errors = [
            Error::Symlinked,
            Error::TooLarge,
            Error::NotUtf8,
            Error::Io("/srv/secret/path: denied".into()),
            Error::Verify(Backend::Xdg),
            Error::Timeout,
            Error::RollbackIncomplete,
        ];
        for error in errors {
            let message = error.message();
            assert!(!message.is_empty());
            assert!(!message.contains("secret"), "{message}");
        }
    }
}
