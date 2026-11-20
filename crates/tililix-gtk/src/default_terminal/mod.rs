//! Making Tililix the system's default terminal, and undoing it, without root and only on an
//! explicit click. Pure rules (validation, list transforms, state encoding) live in
//! `tililix_core::default_terminal`; this module does the I/O: probes, subprocesses, atomic
//! writes, the state file and the make-default/restore sequences with rollback.

mod cinnamon;
mod env;
mod exec_lookup;
mod kde;
mod row;
mod run;
mod state_file;
mod xdg;

#[cfg(test)]
mod kde_sequence_tests;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;

pub(crate) use env::Env;
pub(crate) use row::{row, RowMode};

use tililix_core::default_terminal::State;
use tililix_i18n::gettext;

/// A place the default terminal is recorded, in write order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Backend {
    Xdg,
    Kde,
    Cinnamon,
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
            env::find_app_info(id)
                .map(|info| gio::prelude::AppInfoExt::display_name(&info).to_string())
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

/// The available backends, dispatched by `match` (no `dyn`).
enum BackendIo {
    Xdg(xdg::Xdg),
    Kde(kde::Kde),
    Cinnamon(cinnamon::Cinnamon),
}

impl BackendIo {
    /// Every backend this build knows, in write order.
    fn all() -> Vec<BackendIo> {
        vec![
            BackendIo::Xdg(xdg::Xdg),
            BackendIo::Kde(kde::Kde),
            BackendIo::Cinnamon(cinnamon::Cinnamon),
        ]
    }

    /// `None` when the backend does not apply on this system.
    async fn probe(&self, env: &Env) -> Option<BackendStatus> {
        match self {
            BackendIo::Xdg(_) => xdg::Xdg::probe(env).await,
            BackendIo::Kde(_) => kde::probe(env).await,
            BackendIo::Cinnamon(_) => cinnamon::probe(env).await,
        }
    }

    /// Records what [`BackendIo::apply`] is about to replace; writes nothing.
    async fn capture(&self, env: &Env, state: &mut State) -> Result<(), Error> {
        match self {
            BackendIo::Xdg(_) => xdg::Xdg::capture(env, state).await,
            BackendIo::Kde(_) => kde::capture(env, state).await,
            BackendIo::Cinnamon(_) => cinnamon::capture(env, state).await,
        }
    }

    /// Makes Tililix the default here and verifies it.
    async fn apply(&self, env: &Env) -> Result<(), Error> {
        match self {
            BackendIo::Xdg(_) => xdg::Xdg::apply(env).await,
            BackendIo::Kde(_) => kde::apply(env).await,
            BackendIo::Cinnamon(_) => cinnamon::apply(env).await,
        }
    }

    /// Puts back what `state` captured.
    async fn rollback(&self, env: &Env, state: &State) -> Result<(), Error> {
        match self {
            BackendIo::Xdg(_) => xdg::Xdg::rollback(env, state).await,
            BackendIo::Kde(_) => kde::rollback(env, state).await,
            BackendIo::Cinnamon(_) => cinnamon::rollback(env, state).await,
        }
    }

    /// Restore with no state file: drop our entry without knowing what came before.
    async fn restore_default(&self, env: &Env) -> Result<(), Error> {
        match self {
            BackendIo::Xdg(_) => xdg::Xdg::restore_default(env).await,
            BackendIo::Kde(_) => kde::restore_default(env).await,
            BackendIo::Cinnamon(_) => cinnamon::restore_default(env).await,
        }
    }
}

/// The backends available here with their current status, in write order; empty when Tililix
/// has no usable identity.
async fn available(env: &Env) -> Vec<(BackendIo, BackendStatus)> {
    let mut found = Vec::new();
    if env.usable() {
        for io in BackendIo::all() {
            if let Some(status) = io.probe(env).await {
                found.push((io, status));
            }
        }
    }
    found
}

fn unsupported() -> Error {
    Error::Io("no default-terminal backend is available".to_owned())
}

/// Reads every backend and whether a state file exists.
pub(crate) async fn status(env: &Env) -> Status {
    Status {
        backends: available(env).await.into_iter().map(|(_, s)| s).collect(),
        has_state: state_file::load(env).is_some(),
    }
}

/// Makes Tililix the default on every available backend. Does nothing when it already is, so
/// the oldest real previous state is kept. Otherwise: capture, save the state file (failure
/// aborts with nothing changed), apply in order with verification; a failing step rolls back
/// the steps taken so far (itself included) in reverse and deletes the state file, or keeps it
/// and answers [`Error::RollbackIncomplete`] if a rollback also failed.
pub(crate) async fn make_default(env: &Env) -> Result<(), Error> {
    let backends = available(env).await;
    if backends.is_empty() {
        return Err(unsupported());
    }
    if backends.iter().all(|(_, status)| status.is_tililix) {
        return Ok(());
    }
    let mut state = State::default();
    for (io, _) in &backends {
        io.capture(env, &mut state).await?;
    }
    state_file::save(env, &state).map_err(Error::io)?;
    for (index, (io, _)) in backends.iter().enumerate() {
        if let Err(cause) = io.apply(env).await {
            return Err(unwind(env, &backends[..=index], &state, cause).await);
        }
    }
    Ok(())
}

/// Rolls `applied` back in reverse. The cause is returned once everything is back and the
/// state file is gone; a rollback that fails keeps the state file.
async fn unwind(
    env: &Env,
    applied: &[(BackendIo, BackendStatus)],
    state: &State,
    cause: Error,
) -> Error {
    let mut incomplete = false;
    for (io, _) in applied.iter().rev() {
        if let Err(error) = io.rollback(env, state).await {
            log::warn!("rollback failed: {error:?}");
            incomplete = true;
        }
    }
    if incomplete {
        return Error::RollbackIncomplete;
    }
    if let Err(error) = state_file::delete(env) {
        log::warn!("could not delete the default-terminal state: {error}");
    }
    cause
}

/// Puts the previous default back: from the state file when there is one, else by dropping
/// Tililix's own entries. Backends run in reverse write order and a failing one does not stop
/// the others; the state file is deleted only if all succeeded, else the first failure is
/// returned.
pub(crate) async fn restore(env: &Env) -> Result<(), Error> {
    let backends = available(env).await;
    if backends.is_empty() {
        return Err(unsupported());
    }
    let state = state_file::load(env);
    let mut first = None;
    for (io, _) in backends.iter().rev() {
        let outcome = match &state {
            Some(state) => io.rollback(env, state).await,
            None => io.restore_default(env).await,
        };
        if let Err(error) = outcome {
            log::warn!("restore failed: {error:?}");
            first.get_or_insert(error);
        }
    }
    match first {
        Some(error) => Err(error),
        None => state_file::delete(env).map_err(Error::io),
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
        assert!(
            !status(&[]).is_default(),
            "nothing available is not default"
        );
        assert!(status(&[(true, None)]).is_default());
        assert!(!status(&[(true, None), (false, None)]).is_default());
    }

    #[test]
    fn the_display_name_is_the_first_other_terminal_resolved() {
        let ptyxis = status(&[(true, None), (false, Some("org.gnome.Ptyxis.desktop"))]);
        assert_eq!(ptyxis.display_name_with(resolve), "Ptyxis");
        assert_eq!(
            status(&[(true, None)]).display_name_with(resolve),
            "Tililix"
        );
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
