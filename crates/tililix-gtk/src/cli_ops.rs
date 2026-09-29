//! Carries out CLI requests on the GTK main thread: validate first, then one
//! model op, then one reconcile.
//!
//! Validation runs before any model op, so a bad request (unknown program,
//! bad directory, unknown profile) fails with nothing created.

use std::path::Path;

use tililix_core::cli::offline::profile_names;
use tililix_core::cli::request::{clean_title, CliError};
use tililix_core::cli::SpawnOpts;
use tililix_core::{ChangeSummary, Config, PaneId, SessionId};
use tililix_pty::Launch;

use crate::application::Application;

/// A validated request for one new pane: everything checked, nothing created yet.
#[derive(Debug, Clone)]
pub(crate) struct NewPane {
    /// Always explicit, so a later change of the default profile does not follow the pane.
    pub(crate) profile: String,
    /// Control-stripped custom tab title.
    pub(crate) title: Option<String>,
    pub(crate) launch: Launch,
}

/// Validates `opts` against the live config; see [`prepare_with`].
pub(crate) fn prepare(
    app: &Application,
    opts: &SpawnOpts,
    caller_cwd: Option<&Path>,
    inherited: Option<String>,
) -> Result<NewPane, CliError> {
    prepare_with(&app.config(), opts, caller_cwd, inherited)
}

/// Validates `opts`. Without `--profile` the pane takes `inherited` (the
/// target pane's profile), else the default profile.
///
/// # Errors
///
/// `NoSuchProfile`, `InvalidArgs` (title or argv limits), `BadCwd`, `CommandNotFound`.
pub(crate) fn prepare_with(
    config: &Config,
    opts: &SpawnOpts,
    caller_cwd: Option<&Path>,
    inherited: Option<String>,
) -> Result<NewPane, CliError> {
    let profile = match &opts.profile {
        Some(name) if !profile_names(config).contains(name) => {
            return Err(CliError::NoSuchProfile(name.clone()))
        }
        Some(name) => name.clone(),
        None => inherited.unwrap_or_else(|| config.default_profile.clone()),
    };
    let title = opts.title.as_deref().map(clean_title).transpose()?;
    let launch = crate::pane_launch::for_request(config, &profile, opts, caller_cwd)?;
    Ok(NewPane {
        profile,
        title,
        launch,
    })
}

/// Opens a window whose single pane runs `request` (the profile's shell for a
/// plain desktop activation) and returns that pane. The first call seeds the workspace.
pub(crate) fn open_window(app: &Application, request: Option<NewPane>) -> PaneId {
    let created = app.seed_workspace().unwrap_or_else(|| {
        app.workspace()
            .borrow_mut()
            .new_window()
            .expect("new_window never refuses")
    });
    let sid = *created
        .created_sessions
        .first()
        .expect("a new window holds a new session");
    let pane = app
        .workspace()
        .borrow()
        .session(sid)
        .expect("the session was just created")
        .layout
        .focused();
    let mut parts = vec![created];
    if let Some(request) = request {
        parts.extend(dress_new_pane(app, sid, pane, request));
    }
    crate::reconcile::apply(app, &crate::reconcile::merge_summaries(&parts));
    pane
}

/// The number of a pane this call created; `create_terminal` assigned it
/// during the reconcile, so its absence means no terminal was built.
pub(crate) fn number_of(app: &Application, pane: PaneId) -> Result<u32, CliError> {
    app.pane_number(pane)
        .ok_or_else(|| CliError::Refused("the new pane got no terminal".into()))
}

/// Gives a pane that has no terminal yet its request: profile and title in the
/// model, launch stashed for `create_terminal`. Returns the summaries to merge.
pub(crate) fn dress_new_pane(
    app: &Application,
    sid: SessionId,
    pane: PaneId,
    request: NewPane,
) -> Vec<ChangeSummary> {
    let mut parts = Vec::new();
    {
        let ws = app.workspace();
        let mut ws = ws.borrow_mut();
        // `NoOp` (already that profile) needs no re-render, so it is dropped.
        parts.extend(ws.set_pane_profile(sid, pane, Some(request.profile)).ok());
        if let Some(title) = request.title {
            parts.extend(ws.set_custom_title(sid, Some(title)).ok());
        }
    }
    app.stash_launch(pane, request.launch);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use tililix_core::Config;

    #[test]
    fn an_explicit_unknown_profile_is_refused() {
        let opts = SpawnOpts {
            profile: Some("Nope".into()),
            ..SpawnOpts::default()
        };
        let err = prepare_with(&Config::default(), &opts, Some(Path::new("/")), None)
            .expect_err("unknown");
        assert_eq!(err, CliError::NoSuchProfile("Nope".into()));
    }

    #[test]
    fn without_profile_the_inherited_one_wins_over_the_default() {
        let got = prepare_with(
            &Config::default(),
            &SpawnOpts::default(),
            Some(Path::new("/")),
            Some("Ops".into()),
        )
        .expect("valid");
        assert_eq!(got.profile, "Ops");
        let got = prepare_with(
            &Config::default(),
            &SpawnOpts::default(),
            Some(Path::new("/")),
            None,
        )
        .expect("valid");
        assert_eq!(got.profile, "default");
    }

    #[test]
    fn titles_are_cleaned_on_receipt() {
        let opts = SpawnOpts {
            title: Some("lo\x1bgs".into()),
            ..SpawnOpts::default()
        };
        let got =
            prepare_with(&Config::default(), &opts, Some(Path::new("/")), None).expect("valid");
        assert_eq!(got.title.as_deref(), Some("logs"));
    }
}
