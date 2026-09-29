//! Carries out CLI requests on the GTK main thread: validate first, then one
//! model op, then one reconcile.
//!
//! Validation runs before any model op, so a bad request (unknown program,
//! bad directory, unknown profile) fails with nothing created.

use std::path::Path;

use gtk4::prelude::*;
use tililix_core::cli::offline::profile_names;
use tililix_core::cli::panes::{PaneEntry, PaneList, TabEntry, WindowEntry};
use tililix_core::cli::request::{clean_title, tab_at, CliError};
use tililix_core::cli::{from_wire, CloseWhat, FocusDir, SpawnOpts, SplitDir};
use tililix_core::{
    ChangeSummary, Config, Direction, OpError, PaneId, SessionId, SplitDirection, WindowId,
};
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

/// Where a target pane lives in the model.
#[derive(Debug, Clone, Copy)]
struct Located {
    window: WindowId,
    session: SessionId,
    pane: PaneId,
}

/// Resolves a wire target: `0` is the focused pane of the most recently
/// active window, anything else a pane number.
fn locate(app: &Application, target: u32) -> Result<Located, CliError> {
    let pane = match target {
        0 => focused_pane(app)?,
        n => app.pane_for_number(n).ok_or(CliError::NoSuchPane(n))?,
    };
    let (window, session) = app
        .workspace()
        .borrow()
        .locate_pane(pane)
        .ok_or(CliError::NoSuchPane(target))?;
    Ok(Located {
        window,
        session,
        pane,
    })
}

/// The most recently active Tililix window. GTK orders its window list by
/// focus, most recent first; dialogs (preferences, shortcuts) are skipped.
fn active_window(app: &Application) -> Option<WindowId> {
    app.windows()
        .into_iter()
        .find_map(|w| w.downcast::<crate::window::Window>().ok()?.window_id())
}

/// The focused pane of the most recently active Tililix window; an error,
/// never a guess, when there is no such window.
fn focused_pane(app: &Application) -> Result<PaneId, CliError> {
    let none = || CliError::Refused("no pane is focused: no Tililix window is open".into());
    let wid = active_window(app).ok_or_else(none)?;
    let ws = app.workspace();
    let ws = ws.borrow();
    let active = ws.window(wid).ok_or_else(none)?.active;
    Ok(ws.session(active).ok_or_else(none)?.layout.focused())
}

/// The target's profile override, which a new tab or split inherits without `--profile`.
fn inherited_profile(app: &Application, at: &Located) -> Option<String> {
    let ws = app.workspace();
    let ws = ws.borrow();
    ws.session(at.session)?
        .layout
        .find_leaf(at.pane)?
        .profile
        .clone()
}

/// Makes the target's tab the active one in its window (nothing to do if it already is).
///
/// The page is selected now rather than on the reconcile's idle: selecting it
/// makes libadwaita refocus the page's last-focused terminal, whose focus
/// handler writes that pane back into the model. Done later, that would undo
/// the focus the verb is about to set.
fn bring_to_front(app: &Application, at: &Located) {
    let summary = app
        .workspace()
        .borrow_mut()
        .activate_session(at.window, at.session);
    if let Ok(summary) = summary {
        crate::reconcile::apply(app, &summary);
    }
    select_page(app, at.window, at.session);
}

/// Selects `session`'s page in `window` now (see [`bring_to_front`]).
fn select_page(app: &Application, window: WindowId, session: SessionId) {
    if let (Some(window), Some(session)) = (app.window_widget(window), app.session_widget(session))
    {
        window.select_session_page_if_needed(&session);
    }
}

/// Gives keyboard focus to the pane the model focuses in `session`, then
/// raises `window`.
///
/// The grab is synchronous and comes first: it makes that terminal the
/// window's focus widget, so the focus-in `present` causes lands on it. The
/// reconcile's idle grab would come too late: the window's previous focus
/// widget would get the focus-in first and write its own pane back into the
/// model, and the idle grab, seeing the model changed, would stand down.
fn land(app: &Application, window: WindowId, session: SessionId) {
    let focused = app
        .workspace()
        .borrow()
        .session(session)
        .map(|s| s.layout.focused());
    let terminal = focused.and_then(|pane| app.session_widget(session)?.terminal_for(pane));
    if let Some(terminal) = terminal {
        terminal.grab_focus();
    }
    if let Some(window) = app.window_widget(window) {
        window.present();
    }
}

/// Refuses a focus move away from the maximized pane of a maximized tab,
/// before the verb has changed anything.
fn check_not_maximized(
    app: &Application,
    at: &Located,
    keep: Option<PaneId>,
) -> Result<(), CliError> {
    let maximized = app
        .workspace()
        .borrow()
        .session(at.session)
        .and_then(|s| s.maximized);
    match maximized {
        Some(z) if keep != Some(z) => Err(refused(OpError::Maximized(at.session))),
        _ => Ok(()),
    }
}

/// A model refusal as the client sees it (`Refused` carries the reason).
fn refused(error: OpError) -> CliError {
    match error {
        OpError::Maximized(_) => {
            CliError::Refused("the pane's tab is maximized; restore it first".into())
        }
        OpError::OnlyPane(_) => CliError::Refused("only one pane in this tab".into()),
        other => CliError::Refused(other.to_string()),
    }
}

/// `tililix tab`: a new tab right after the target's, in the target's window;
/// it becomes active and the window is presented. Returns the new pane's number.
pub(crate) fn new_tab(
    app: &Application,
    target: u32,
    opts: &SpawnOpts,
    caller_cwd: Option<&Path>,
) -> Result<u32, CliError> {
    let at = locate(app, target)?;
    let request = prepare(app, opts, caller_cwd, inherited_profile(app, &at))?;
    let (created, sid, pane) = {
        let ws = app.workspace();
        let mut ws = ws.borrow_mut();
        let index = ws
            .window(at.window)
            .and_then(|w| w.sessions.iter().position(|s| *s == at.session))
            .map_or(0, |i| i + 1);
        let created = ws
            .new_session_in_window(at.window, index, None)
            .map_err(refused)?;
        let sid = *created
            .created_sessions
            .first()
            .expect("a new tab is a new session");
        let pane = ws.session(sid).expect("just created").layout.focused();
        (created, sid, pane)
    };
    let mut parts = vec![created];
    parts.extend(dress_new_pane(app, sid, pane, request));
    crate::reconcile::apply(app, &crate::reconcile::merge_summaries(&parts));
    select_page(app, at.window, sid);
    land(app, at.window, sid);
    number_of(app, pane)
}

/// `tililix split`: splits the target inside its own tab, which becomes
/// active; the new pane gets focus. `dir` is `right`, `down`, or `auto` (the
/// pane's longer side). Returns the new pane's number.
pub(crate) fn split(
    app: &Application,
    target: u32,
    dir: &str,
    opts: &SpawnOpts,
    caller_cwd: Option<&Path>,
) -> Result<u32, CliError> {
    let dir =
        match dir {
            "auto" => None,
            name => Some(from_wire::<SplitDir>(name).ok_or_else(|| {
                CliError::InvalidArgs(format!("unknown split direction '{name}'"))
            })?),
        };
    let at = locate(app, target)?;
    let request = prepare(app, opts, caller_cwd, inherited_profile(app, &at))?;
    let session = app
        .session_widget(at.session)
        .filter(|s| s.terminal_for(at.pane).is_some())
        .ok_or(CliError::NoSuchPane(target))?;
    bring_to_front(app, &at);
    let direction = match dir {
        Some(SplitDir::Right) => SplitDirection::Horizontal,
        Some(SplitDir::Down) => SplitDirection::Vertical,
        None => session.auto_direction(at.pane),
    };
    let pane = session
        .split_pane_at(
            at.pane,
            direction,
            Some(&request.profile),
            None,
            Some(request.launch),
        )
        .map_err(refused)?;
    land(app, at.window, at.session);
    number_of(app, pane)
}

/// `tililix focus`: activates the target's tab, then focuses its neighbour in
/// `dir` (`left`/`right`/`up`/`down`), or the target itself for `self`.
pub(crate) fn focus(app: &Application, target: u32, dir: &str) -> Result<(), CliError> {
    let dir =
        match dir {
            "self" => None,
            name => Some(from_wire::<FocusDir>(name).ok_or_else(|| {
                CliError::InvalidArgs(format!("unknown focus direction '{name}'"))
            })?),
        };
    let at = locate(app, target)?;
    let to = match dir {
        None => at.pane,
        Some(d) => app
            .session_widget(at.session)
            .and_then(|s| s.neighbour(at.pane, direction(d)))
            .ok_or(CliError::NoNeighbour {
                pane: app.pane_number(at.pane).unwrap_or(target),
                dir: d,
            })?,
    };
    check_not_maximized(app, &at, Some(to))?;
    bring_to_front(app, &at);
    let result = app.workspace().borrow_mut().focus_pane(at.session, to);
    match result {
        Ok(summary) => crate::reconcile::apply(app, &summary),
        Err(OpError::NoOp) => {}
        Err(e) => return Err(refused(e)),
    }
    land(app, at.window, at.session);
    Ok(())
}

/// `tililix focus --tab N`: activates tab `n` (1-based, strip order) of the
/// target's window, whose own focused pane gets the focus, and presents the window.
pub(crate) fn focus_tab(app: &Application, target: u32, n: u32) -> Result<(), CliError> {
    let at = locate(app, target)?;
    let (session, pane) = {
        let ws = app.workspace();
        let ws = ws.borrow();
        let tabs = &ws
            .window(at.window)
            .ok_or(CliError::NoSuchPane(target))?
            .sessions;
        let session = tab_at(tabs, n)?;
        let pane = ws
            .session(session)
            .ok_or(CliError::NoSuchTab(n))?
            .layout
            .focused();
        (session, pane)
    };
    let tab = Located {
        window: at.window,
        session,
        pane,
    };
    bring_to_front(app, &tab);
    land(app, tab.window, tab.session);
    Ok(())
}

/// The layout direction for a CLI focus direction.
fn direction(dir: FocusDir) -> Direction {
    match dir {
        FocusDir::Left => Direction::Left,
        FocusDir::Right => Direction::Right,
        FocusDir::Up => Direction::Up,
        FocusDir::Down => Direction::Down,
    }
}

/// `tililix close`: checks the target now, then closes on idle, after the
/// reply is sent: closing the caller's own pane must not hang up the caller
/// before it reads the reply. Same model ops and reconcile as the UI; no
/// confirmation exists today, so nothing can be declined.
pub(crate) fn close(app: &Application, target: u32, what: &str) -> Result<(), CliError> {
    let what = from_wire::<CloseWhat>(what)
        .ok_or_else(|| CliError::InvalidArgs(format!("unknown close target '{what}'")))?;
    let at = locate(app, target)?;
    let app = app.clone();
    glib::idle_add_local_once(move || {
        let result = {
            let ws = app.workspace();
            let mut ws = ws.borrow_mut();
            match what {
                CloseWhat::Pane => ws.close_pane(at.session, at.pane),
                CloseWhat::Tab => ws.close_session(at.session),
                CloseWhat::Window => ws.close_window(at.window),
            }
        };
        match result {
            Ok(summary) => crate::reconcile::apply(&app, &summary),
            Err(e) => log::debug!("close: target changed before the idle close: {e}"),
        }
    });
    Ok(())
}

/// `tililix maximize`: toggles maximize on the target; its tab becomes active and the window is presented.
pub(crate) fn maximize(app: &Application, target: u32) -> Result<(), CliError> {
    let at = locate(app, target)?;
    // The op runs first so a refusal leaves the tabs as they were.
    let summary = app
        .workspace()
        .borrow_mut()
        .toggle_maximize(at.session, at.pane)
        .map_err(refused)?;
    bring_to_front(app, &at);
    crate::reconcile::apply(app, &summary);
    land(app, at.window, at.session);
    Ok(())
}

/// The `list panes` document: windows in model order, tabs in strip order,
/// panes in tree order. A pane without a terminal yet (no number) is left out.
pub(crate) fn list_panes(app: &Application) -> PaneList {
    let active = active_window(app);
    let default_profile = app.config().default_profile;
    // Titles come from the widgets: read them before borrowing the model.
    let titles: std::collections::HashMap<SessionId, String> = app
        .workspace()
        .borrow()
        .session_ids()
        .into_iter()
        .map(|sid| (sid, tab_title(app, sid)))
        .collect();
    let ws = app.workspace();
    let ws = ws.borrow();
    let tab = |sid: SessionId, number: u32, active: bool| {
        let session = ws.session(sid)?;
        let panes = session
            .layout
            .leaves()
            .into_iter()
            .filter_map(|pane| {
                let leaf = session.layout.find_leaf(pane)?;
                Some(PaneEntry {
                    pane: app.pane_number(pane)?,
                    focused: session.layout.focused() == pane,
                    profile: leaf
                        .profile
                        .clone()
                        .unwrap_or_else(|| default_profile.clone()),
                    maximized: session.maximized == Some(pane),
                })
            })
            .collect();
        Some(TabEntry {
            number,
            title: titles.get(&sid).cloned().unwrap_or_default(),
            active,
            panes,
        })
    };
    let windows = ws
        .windows()
        .iter()
        .zip(1u32..)
        .map(|(window, number)| WindowEntry {
            number,
            active: Some(window.id) == active,
            tabs: window
                .sessions
                .iter()
                .zip(1u32..)
                .filter_map(|(sid, n)| tab(*sid, n, window.active == *sid))
                .collect(),
        })
        .collect();
    PaneList { windows }
}

/// The title a tab shows: custom, else the focused terminal's, else "Session N".
fn tab_title(app: &Application, sid: SessionId) -> String {
    let Some(widget) = app.session_widget(sid) else {
        return String::new();
    };
    let title = widget.focused_title();
    if title.is_empty() {
        format!("Session {}", widget.session_number())
    } else {
        title
    }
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
