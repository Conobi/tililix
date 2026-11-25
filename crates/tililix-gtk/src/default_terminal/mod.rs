//! Making Tililix the system's default terminal, and undoing it, without root and only on an
//! explicit click. Pure rules (validation, list transforms, state encoding) live in
//! `tililix_core::default_terminal`; this module does the I/O: probes, subprocesses, atomic
//! writes, the state file and the make-default/restore sequences with rollback.

mod cinnamon;
mod env;
mod exec_lookup;
mod gnome_shortcut;
mod kde;
pub(crate) mod offer;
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
#[cfg(test)]
pub(crate) use offer::CHECK_NAME;
pub(crate) use offer::{reveal, Offer};
pub(crate) use row::row;

use tililix_core::default_terminal::State;
use tililix_i18n::gettext;

use crate::bidi::user_text;

/// A place the default terminal is recorded, in write order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Backend {
    Xdg,
    Kde,
    Cinnamon,
    /// GNOME's Ctrl+Alt+T; written last, and never counted in [`Status`].
    GnomeShortcut,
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
    /// Ctrl+Alt+T will open the default terminal once Tililix is it: the GNOME shortcut can be
    /// written, or the desktop's own terminal key already follows the default.
    pub shortcut_follows: bool,
}

impl Status {
    /// The status of `found`, the shortcut backend left out: it never counts as support or as
    /// "Tililix is the default", since the shortcut follows the default terminal anyway.
    fn from_probes(found: Vec<BackendStatus>, shortcut_follows: bool, has_state: bool) -> Status {
        Status {
            backends: found
                .into_iter()
                .filter(|s| s.backend != Backend::GnomeShortcut)
                .collect(),
            has_state,
            shortcut_follows,
        }
    }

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
        if self.backends.iter().all(|b| b.is_tililix) {
            // Translators: [row-subtitle] Preferences › General › Default Terminal. Shown when Tililix is the default terminal. Max 30 chars.
            return gettext("Tililix");
        }
        self.other_name_with(resolve)
            // Translators: [row-subtitle] Preferences › General › Default Terminal. Shown when the name of the current default terminal cannot be found. Max 30 chars.
            .unwrap_or_else(|| gettext("Another terminal"))
    }

    /// The resolved name of the terminal that is the default instead of Tililix (the first
    /// backend that does not point at it), `None` when it cannot be named.
    pub(crate) fn other_name_with(
        &self,
        resolve: impl Fn(&str) -> Option<String>,
    ) -> Option<String> {
        self.backends
            .iter()
            .find(|b| !b.is_tililix)?
            .current_id
            .as_deref()
            .and_then(resolve)
            .filter(|name| !name.is_empty())
            .map(|name| user_text(&name))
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
            // Translators: [toast] Preferences › General › Default Terminal, or the main window after first run. A terminal list file is a symbolic link, so it was left alone. Max 60 chars.
            Error::Symlinked => gettext("The terminal list is managed by another program"),
            // Translators: [toast] Preferences › General › Default Terminal, or the main window after first run. A terminal list file is too big to edit safely. Max 60 chars.
            Error::TooLarge => gettext("The terminal list is too large to edit safely"),
            // Translators: [toast] Preferences › General › Default Terminal, or the main window after first run. A terminal list file does not hold valid text. Max 60 chars.
            Error::NotUtf8 => gettext("The terminal list is not valid text"),
            // Translators: [toast] Preferences › General › Default Terminal, or the main window after first run. Writing or reading the default terminal failed for another reason. Max 60 chars.
            Error::Io(_) => gettext("The default terminal could not be changed"),
            // Translators: [toast] Preferences › General › Default Terminal, or the main window after first run. The change was written but the system still names another terminal; it was undone. Max 60 chars.
            Error::Verify(_) => gettext("The system did not pick Tililix as the default"),
            // Translators: [toast] Preferences › General › Default Terminal, or the main window after first run. A system tool did not answer in time. Max 60 chars.
            Error::Timeout => gettext("A system tool did not answer in time"),
            Error::RollbackIncomplete => {
                // Translators: [toast] Preferences › General › Default Terminal, or the main window after first run. A change failed and going back also failed. Max 60 chars.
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
    GnomeShortcut,
}

impl BackendIo {
    /// Every backend this build knows, in write order.
    fn all() -> Vec<BackendIo> {
        vec![
            BackendIo::Xdg(xdg::Xdg),
            BackendIo::Kde(kde::Kde),
            BackendIo::Cinnamon(cinnamon::Cinnamon),
            BackendIo::GnomeShortcut,
        ]
    }

    /// `None` when the backend does not apply on this system; `found` holds the backends
    /// probed before this one.
    async fn probe(
        &self,
        env: &Env,
        found: &[(BackendIo, BackendStatus)],
    ) -> Option<BackendStatus> {
        match self {
            BackendIo::Xdg(_) => xdg::Xdg::probe(env).await,
            BackendIo::Kde(_) => kde::probe(env).await,
            BackendIo::Cinnamon(_) => cinnamon::probe(env).await,
            BackendIo::GnomeShortcut => {
                let xdg = found.iter().any(|(_, s)| s.backend == Backend::Xdg);
                gnome_shortcut::probe(env, xdg).await
            }
        }
    }

    /// Records what [`BackendIo::apply`] is about to replace; writes nothing.
    async fn capture(&self, env: &Env, state: &mut State) -> Result<(), Error> {
        match self {
            BackendIo::Xdg(_) => xdg::Xdg::capture(env, state).await,
            BackendIo::Kde(_) => kde::capture(env, state).await,
            BackendIo::Cinnamon(_) => cinnamon::capture(env, state).await,
            BackendIo::GnomeShortcut => gnome_shortcut::capture(env, state).await,
        }
    }

    /// Makes Tililix the default here and verifies it.
    async fn apply(&self, env: &Env) -> Result<(), Error> {
        match self {
            BackendIo::Xdg(_) => xdg::Xdg::apply(env).await,
            BackendIo::Kde(_) => kde::apply(env).await,
            BackendIo::Cinnamon(_) => cinnamon::apply(env).await,
            BackendIo::GnomeShortcut => gnome_shortcut::apply(env).await,
        }
    }

    /// Puts back what `state` captured.
    async fn rollback(&self, env: &Env, state: &State) -> Result<(), Error> {
        match self {
            BackendIo::Xdg(_) => xdg::Xdg::rollback(env, state).await,
            BackendIo::Kde(_) => kde::rollback(env, state).await,
            BackendIo::Cinnamon(_) => cinnamon::rollback(env, state).await,
            BackendIo::GnomeShortcut => gnome_shortcut::rollback(env, state).await,
        }
    }

    /// Restore with no state file: drop our entry without knowing what came before.
    async fn restore_default(&self, env: &Env) -> Result<(), Error> {
        match self {
            BackendIo::Xdg(_) => xdg::Xdg::restore_default(env).await,
            BackendIo::Kde(_) => kde::restore_default(env).await,
            BackendIo::Cinnamon(_) => cinnamon::restore_default(env).await,
            BackendIo::GnomeShortcut => gnome_shortcut::restore_default(env).await,
        }
    }
}

/// The backends available here with their current status, in write order; empty when Tililix
/// has no usable identity.
async fn available(env: &Env) -> Vec<(BackendIo, BackendStatus)> {
    let mut found = Vec::new();
    if env.usable() {
        for io in BackendIo::all() {
            if let Some(status) = io.probe(env, &found).await {
                found.push((io, status));
            }
        }
    }
    found
}

fn unsupported() -> Error {
    Error::Io("no default-terminal backend is available".to_owned())
}

/// Tests only: the Ctrl+Alt+T line forced on; never in a real build.
fn shortcut_line_forced() -> bool {
    #[cfg(test)]
    return test_support::shortcut_line_forced();
    #[cfg(not(test))]
    false
}

/// Reads every backend and whether a state file exists.
pub(crate) async fn status(env: &Env) -> Status {
    let found: Vec<BackendStatus> = available(env).await.into_iter().map(|(_, s)| s).collect();
    let has = |backend| found.iter().any(|s| s.backend == backend);
    let desktop_follows = env.system_settings
        && ((has(Backend::Xdg) && gnome_shortcut::follows_on_ubuntu(env))
            || (has(Backend::Cinnamon) && cinnamon::terminal_shortcut_follows()));
    let follows = has(Backend::GnomeShortcut) || desktop_follows || shortcut_line_forced();
    Status::from_probes(found, follows, state_file::load(env).is_some())
}

/// Makes Tililix the default on every available backend, the GNOME shortcut last. Does nothing
/// when every backend but the shortcut already names it.
/// Otherwise: capture this attempt's starting point, merge it into the existing state file (an
/// existing entry always wins, so the oldest real previous state survives) and save the merge
/// (failure aborts with nothing changed), then apply in order with verification. A failing
/// step rolls the steps taken so far (itself included) back in reverse to the captured
/// starting point and puts the state file back as it was before the attempt; if a rollback
/// also fails the merged state file is kept and [`Error::RollbackIncomplete`] is answered.
pub(crate) async fn make_default(env: &Env) -> Result<(), Error> {
    let backends = available(env).await;
    let counted = || {
        backends
            .iter()
            .filter(|(_, status)| status.backend != Backend::GnomeShortcut)
    };
    if counted().next().is_none() {
        return Err(unsupported());
    }
    if counted().all(|(_, status)| status.is_tililix) {
        return Ok(());
    }
    let mut attempt = State::default();
    for (io, _) in &backends {
        io.capture(env, &mut attempt).await?;
    }
    let before = state_file::read_raw(env);
    let mut merged = before
        .as_deref()
        .and_then(State::decode_bytes)
        .unwrap_or_default();
    merged.merge_missing(&attempt);
    state_file::save(env, &merged).map_err(Error::io)?;
    for (index, (io, _)) in backends.iter().enumerate() {
        if let Err(cause) = io.apply(env).await {
            return Err(unwind(env, &backends[..=index], &attempt, before, cause).await);
        }
    }
    Ok(())
}

/// Rolls `applied` back in reverse to `attempt`. Once everything is back the state file
/// returns to `before` (deleted when there was none) and the cause is returned; a rollback
/// that fails keeps the merged state file instead.
async fn unwind(
    env: &Env,
    applied: &[(BackendIo, BackendStatus)],
    attempt: &State,
    before: Option<Vec<u8>>,
    cause: Error,
) -> Error {
    let mut incomplete = false;
    for (io, _) in applied.iter().rev() {
        if let Err(error) = io.rollback(env, attempt).await {
            log::warn!("rollback failed: {error:?}");
            incomplete = true;
        }
    }
    if incomplete {
        return Error::RollbackIncomplete;
    }
    let put_back = match before {
        Some(bytes) => state_file::save_bytes(env, &bytes),
        None => state_file::delete(env),
    };
    if let Err(error) = put_back {
        log::warn!("could not put the default-terminal state back: {error}");
    }
    cause
}

/// `backends` plus the GNOME shortcut when `installed` and it is not there yet. Restore always
/// consults our slot, even when `xdg-terminal-exec` is gone or the desktop changed, so the slot
/// never outlives the command it runs.
fn with_shortcut_for_restore(
    mut backends: Vec<(BackendIo, BackendStatus)>,
    installed: bool,
) -> Vec<(BackendIo, BackendStatus)> {
    if installed
        && !backends
            .iter()
            .any(|(_, s)| s.backend == Backend::GnomeShortcut)
    {
        let status = BackendStatus {
            backend: Backend::GnomeShortcut,
            is_tililix: false,
            current_id: None,
        };
        backends.push((BackendIo::GnomeShortcut, status));
    }
    backends
}

/// Puts the previous default back: from the state file when there is one, else by dropping
/// Tililix's own entries. Backends run in reverse write order and a failing one does not stop
/// the others; the state file is deleted only if all succeeded, else the first failure is
/// returned.
pub(crate) async fn restore(env: &Env) -> Result<(), Error> {
    let backends = with_shortcut_for_restore(available(env).await, gnome_shortcut::restorable(env));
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

    #[test]
    fn restore_adds_the_shortcut_when_its_schemas_exist_and_it_is_not_probed() {
        let kinds = |backends: &[(BackendIo, BackendStatus)]| -> Vec<Backend> {
            backends.iter().map(|(_, s)| s.backend).collect()
        };
        let xdg = || {
            (
                BackendIo::Xdg(xdg::Xdg),
                BackendStatus {
                    backend: Backend::Xdg,
                    is_tililix: true,
                    current_id: None,
                },
            )
        };
        let added = with_shortcut_for_restore(vec![xdg()], true);
        assert_eq!(kinds(&added), [Backend::Xdg, Backend::GnomeShortcut]);
        let twice = with_shortcut_for_restore(added, true);
        assert_eq!(twice.len(), 2, "never listed twice");
        assert_eq!(
            kinds(&with_shortcut_for_restore(vec![xdg()], false)),
            [Backend::Xdg]
        );
        assert_eq!(
            kinds(&with_shortcut_for_restore(Vec::new(), true)),
            [Backend::GnomeShortcut],
            "even with xdg-terminal-exec gone"
        );
    }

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
            shortcut_follows: false,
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

    fn shortcut() -> BackendStatus {
        BackendStatus {
            backend: Backend::GnomeShortcut,
            is_tililix: false,
            current_id: None,
        }
    }

    #[test]
    fn the_shortcut_never_counts_as_support_default_or_name() {
        let xdg_ours = BackendStatus {
            backend: Backend::Xdg,
            is_tililix: true,
            current_id: None,
        };
        let only = Status::from_probes(vec![shortcut()], true, false);
        assert!(!only.supported(), "never supported on its own");
        assert!(only.shortcut_follows);
        let with = Status::from_probes(vec![xdg_ours.clone(), shortcut()], true, false);
        assert!(
            with.is_default(),
            "a shortcut still to write is not a blocker"
        );
        assert_eq!(with.backends, [xdg_ours]);
        assert_eq!(with.display_name_with(resolve), "Tililix");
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
    fn the_other_terminals_name_loses_bidi_controls() {
        let evil = status(&[(false, Some("evil.desktop"))]);
        let name = evil.other_name_with(|_| Some("Te\u{202e}rm".into()));
        assert_eq!(name.as_deref(), Some("Term"));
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
