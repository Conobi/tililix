//! The `Workspace` single source of truth and all its operations.

use crate::context::ContextTag;
use crate::ids::{IdSource, SessionId, WindowId};
use crate::session::Session;
use crate::session_model::{PanedModel, TerminalLeaf};
use crate::types::{DragQuadrant, PaneId, SplitDirection};
use crate::window::Window;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use thiserror::Error;

/// What the view must re-render after an operation. The view re-reads only
/// what a summary names; scalar results (a split's new pane) are read from
/// here, never returned separately. Every `Vec` is a set: no duplicates,
/// order unspecified.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ChangeSummary {
    /// Windows to build a shell for.
    pub created_windows: Vec<WindowId>,
    /// Windows to tear down (an empty workspace may quit).
    pub removed_windows: Vec<WindowId>,
    /// Sessions (tabs) to build.
    pub created_sessions: Vec<SessionId>,
    /// Sessions (tabs) to remove; terminals were already reparented.
    pub removed_sessions: Vec<SessionId>,
    /// The session's pane tree changed (structure, and/or the leaves it
    /// holds — a relayout re-reads the whole `layout`, leaf attributes and
    /// `focused` included).
    pub relayout: Vec<SessionId>,
    /// The window's tab membership, order, and/or `active` changed.
    pub restrip: Vec<WindowId>,
    /// Sessions whose `custom_title` override changed.
    pub retitle: Vec<SessionId>,
    /// Session-level context state changed: the session's own `context`
    /// and/or the context of any number of its leaves. Emitted by
    /// `set_session_context` only; the consumer re-resolves every pane.
    pub recontext: Vec<SessionId>,
    /// Exactly these leaves' `context` changed; nothing else about their
    /// session did.
    pub recontext_panes: Vec<(SessionId, PaneId)>,
    /// Exactly these leaves' `profile` changed.
    pub reprofile: Vec<(SessionId, PaneId)>,
    /// These sessions' `maximized` changed (to `Some` or to `None`); `focused`
    /// may have too.
    pub remaximize: Vec<SessionId>,
    /// These sessions' `layout.focused` changed with no structural change.
    pub refocus: Vec<SessionId>,
    /// The pane a split minted, with the session that owns it.
    pub new_pane: Option<(SessionId, PaneId)>,
}

/// Rewrites a session's context storage into the one shape that can represent
/// what it displays. Returns whether anything moved.
///
/// A session-level colour is shorthand for "every pane here shows this". The
/// shorthand and per-pane colours are therefore not two independent settings:
/// only one of them can be true at a time, and this is what keeps them from
/// coexisting.
///
/// Runs [`normalize_context_step`] to a fixed point, because the two rewrites
/// chain: dissolving a session colour can leave the panes in agreement, which
/// folds straight back up. That is not a contradiction, it is the answer for a
/// session of one pane — recolouring its only pane recolours the session.
fn normalize_session_contexts(session: &mut Session) -> bool {
    let mut changed = false;
    while normalize_context_step(session) {
        changed = true;
    }
    changed
}

/// One rewrite towards the canonical shape, or `false` if already there.
///
/// - **Dissolve.** The session claims a colour but some pane disagrees. The
///   claim is false, so it is written out in full: every pane that had no
///   colour of its own is given the session's, and the session stops claiming
///   one. Nothing on screen changes — what changes is that a *new* pane will no
///   longer inherit the colour, which is the point.
/// - **Fold up.** No session colour, but every pane carries the same one. That
///   is the shorthand, stated the long way, so it is stored the short way and
///   the pane tags are cleared. A single uncoloured pane blocks this: the panes
///   do not agree, one of them is merely unclaimed.
///
/// A pane tagged with exactly the session's colour is redundant rather than
/// divergent, and is simply dropped.
///
/// Terminates: a fold clears every pane tag, and a dissolve needs a pane tag
/// that differs from the session's, so a fold can never be followed by another
/// dissolve.
fn normalize_context_step(session: &mut Session) -> bool {
    match session.context.clone() {
        Some(session_tag) => {
            let leaves = session.layout.leaf_refs();
            let redundant = leaves
                .iter()
                .any(|l| l.context.as_ref() == Some(&session_tag));
            let diverged = leaves
                .iter()
                .any(|l| l.context.is_some() && l.context.as_ref() != Some(&session_tag));
            if diverged {
                session.context = None;
                session.layout.fill_missing_contexts(&session_tag);
                return true;
            }
            if redundant {
                // Every tagged pane agrees with the session, so the tags say
                // nothing the session does not already say.
                session.layout.clear_all_contexts();
                return true;
            }
            false
        }
        None => {
            let leaves = session.layout.leaf_refs();
            let Some(first) = leaves.first().and_then(|l| l.context.clone()) else {
                return false;
            };
            if !leaves.iter().all(|l| l.context.as_ref() == Some(&first)) {
                return false;
            }
            session.context = Some(first);
            session.layout.clear_all_contexts();
            true
        }
    }
}

/// Why an operation refused. A refusal performs no mutation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
pub enum OpError {
    /// The named window is not in the workspace.
    #[error("unknown window: {0:?}")]
    UnknownWindow(WindowId),
    /// The named session is not in the workspace.
    #[error("unknown session: {0:?}")]
    UnknownSession(SessionId),
    /// The named pane is not a leaf in the relevant session.
    #[error("unknown pane: {0:?}")]
    UnknownPane(PaneId),
    /// The operation's source and target are the same object.
    #[error("operation target is its own source")]
    SelfTarget,
    /// The operation would change nothing.
    #[error("operation would change nothing")]
    NoOp,
    /// The grafted subtree failed validation.
    #[error("subtree failed graft validation")]
    InvalidSubtree,
    /// The session is maximized and the op is not among the maximize-gate
    /// exceptions.
    #[error("session {0:?} is maximized; its layout is frozen")]
    Maximized(SessionId),
    /// Maximizing the only pane of a session would change nothing visible
    /// and leave nothing to restore to.
    #[error("session {0:?} has only one pane")]
    OnlyPane(SessionId),
    /// `rename_profile`'s `new` argument was blank after trim.
    #[error("profile name is blank")]
    InvalidProfileName,
    /// A `ContextTag` argument holds a non-finite hue or chroma.
    #[error("context colour is not finite")]
    InvalidContext,
}

/// The single authoritative model of every session and window. The model holds
/// only ids; the view resolves ids to widgets. Every fresh id comes from `ids`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    sessions: HashMap<SessionId, Session>,
    windows: Vec<Window>,
    ids: IdSource,
}

impl Workspace {
    /// Builds an initial workspace: one window holding one single-pane session,
    /// that session active. All ids come from `ids`.
    pub fn new(ids: IdSource) -> Self {
        let mut ids = ids;
        let sid = ids.new_session();
        let wid = ids.new_window();
        let layout = PanedModel::with_root(ids.new_pane());
        let mut sessions = HashMap::new();
        sessions.insert(sid, Session::new(sid, layout));
        let windows = vec![Window {
            id: wid,
            sessions: vec![sid],
            active: sid,
        }];
        Self {
            sessions,
            windows,
            ids,
        }
    }

    /// Borrows the window list in order.
    pub fn windows(&self) -> &[Window] {
        &self.windows
    }

    /// Finds a window by id.
    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    /// Finds a session by id.
    pub fn session(&self, id: SessionId) -> Option<&Session> {
        self.sessions.get(&id)
    }

    /// Returns every session id (unordered).
    pub fn session_ids(&self) -> Vec<SessionId> {
        self.sessions.keys().copied().collect()
    }

    /// Returns an iterator over all sessions.
    pub fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.sessions.values()
    }

    /// Sets or clears the profile override of `pane` in `session`. The name
    /// is trimmed (blank → `None`); a same-value write after normalization
    /// is `NoOp`. Names are opaque: the core never validates them against
    /// the config.
    pub fn set_pane_profile(
        &mut self,
        session: SessionId,
        pane: PaneId,
        profile: Option<String>,
    ) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(OpError::UnknownSession(session))?;
        let leaf = s.layout.find_leaf(pane).ok_or(OpError::UnknownPane(pane))?;
        let profile = crate::session_model::normalize_profile(profile);
        if leaf.profile == profile {
            return Err(OpError::NoOp);
        }
        s.layout.set_profile(pane, profile);
        Ok(ChangeSummary {
            reprofile: vec![(session, pane)],
            ..Default::default()
        })
    }

    /// Sets the profile for every leaf pane in a session.
    pub fn set_session_profile(
        &mut self,
        session: SessionId,
        profile: Option<String>,
    ) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(OpError::UnknownSession(session))?;
        let profile = crate::session_model::normalize_profile(profile);
        let panes = s.layout.leaves();
        let mut changed = Vec::new();
        for pane in &panes {
            if let Some(leaf) = s.layout.find_leaf(*pane) {
                if leaf.profile != profile {
                    changed.push(*pane);
                }
            }
        }
        if changed.is_empty() {
            return Err(OpError::NoOp);
        }
        for pane in &changed {
            s.layout.set_profile(*pane, profile.clone());
        }
        Ok(ChangeSummary {
            reprofile: changed.into_iter().map(|p| (session, p)).collect(),
            ..Default::default()
        })
    }

    /// Sets the divider ratio of the split that **separates** `first_leaf`
    /// from `second_leaf` to `ratio` (proportion allocated to the split's
    /// `first` child), clamped to the model's `[0.1, 0.9]` range.
    ///
    /// This is how a divider the user dragged in the view gets back into the
    /// model. A divider renders one split, and the view names that split the
    /// only way that always works: the first leaf of each of its two subtrees
    /// (`PaneNode::first_leaf`). Naming it by a direct child leaf instead
    /// cannot express a divider with a split on either side.
    ///
    /// The returned [`ChangeSummary`] is deliberately **empty**: the widget
    /// already sits at the new position, so re-rendering anything would only
    /// fight the drag. It is the next relayout — which rebuilds every divider
    /// from the model — that consumes what this stores.
    ///
    /// Deliberately **not maximize-gated**, unlike the structural ops: a maximized
    /// session hides its dividers, so a ratio change is invisible while maximized
    /// and cannot contradict what the user sees.
    ///
    /// Refusals (each mutating nothing): `UnknownSession`, `UnknownPane` for
    /// either id, and `NoOp` when the clamped ratio equals the one already
    /// stored, when `ratio` is not finite (an unallocated widget reports
    /// `NaN`), or when no split separates the two panes in that order.
    pub fn resize_split(
        &mut self,
        session: SessionId,
        first_leaf: PaneId,
        second_leaf: PaneId,
        ratio: f64,
    ) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(OpError::UnknownSession(session))?;
        for pane in [first_leaf, second_leaf] {
            if s.layout.find_leaf(pane).is_none() {
                return Err(OpError::UnknownPane(pane));
            }
        }
        if !ratio.is_finite() {
            return Err(OpError::NoOp);
        }
        let clamped = ratio.clamp(0.1, 0.9);
        let current = s
            .layout
            .ratio_between(first_leaf, second_leaf)
            .ok_or(OpError::NoOp)?;
        if current == clamped {
            return Err(OpError::NoOp);
        }
        s.layout.resize_between(first_leaf, second_leaf, clamped);
        Ok(ChangeSummary::default())
    }

    /// Renames every leaf's profile reference from `old` to `new` across all
    /// sessions (both trimmed; byte-wise match). A blank `new` is
    /// `InvalidProfileName` (wins over every `NoOp`); `old == new` after
    /// trim, or no leaf on `old` (a blank `old` matches nothing), is `NoOp`.
    /// Leaves already on `new` are left alone and not reported.
    pub fn rename_profile(&mut self, old: &str, new: &str) -> Result<ChangeSummary, OpError> {
        let (old, new) = (old.trim(), new.trim());
        if new.is_empty() {
            return Err(OpError::InvalidProfileName);
        }
        if old == new {
            return Err(OpError::NoOp);
        }
        let mut reprofile = Vec::new();
        for (sid, session) in self.sessions.iter_mut() {
            for pane in session.layout.rename_profile(old, new) {
                reprofile.push((*sid, pane));
            }
        }
        if reprofile.is_empty() {
            return Err(OpError::NoOp);
        }
        Ok(ChangeSummary {
            reprofile,
            ..Default::default()
        })
    }

    /// Returns the multiset of every pane id across all sessions' layouts.
    pub fn pane_ids(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        for s in self.sessions.values() {
            out.extend(s.layout.leaves());
        }
        out
    }

    /// The window and session holding `pane`, or `None` if no session lists it.
    pub fn locate_pane(&self, pane: PaneId) -> Option<(WindowId, SessionId)> {
        let session = self
            .sessions
            .values()
            .find(|s| s.layout.find_leaf(pane).is_some())?;
        let window = self
            .windows
            .iter()
            .find(|w| w.sessions.contains(&session.id))?;
        Some((window.id, session.id))
    }

    /// The index of a window by id, or `None`.
    fn window_index(&self, id: WindowId) -> Option<usize> {
        self.windows.iter().position(|w| w.id == id)
    }

    /// The index of the window that currently holds `session`, or `None`.
    fn window_of(&self, session: SessionId) -> Option<usize> {
        self.windows
            .iter()
            .position(|w| w.sessions.contains(&session))
    }

    /// Creates a new window with one fresh single-pane session, set active.
    pub fn new_window(&mut self) -> Result<ChangeSummary, OpError> {
        let sid = self.ids.new_session();
        let wid = self.ids.new_window();
        let layout = PanedModel::with_root(self.ids.new_pane());
        self.sessions.insert(sid, Session::new(sid, layout));
        self.windows.push(Window {
            id: wid,
            sessions: vec![sid],
            active: sid,
        });
        Ok(ChangeSummary {
            created_windows: vec![wid],
            created_sessions: vec![sid],
            ..Default::default()
        })
    }

    /// Inserts a fresh single-pane session into `window` at `index`
    /// (clamped `[0, len]`); it becomes active.
    ///
    /// The initial pane is `TerminalLeaf::with_profile(id, profile)`
    /// (trimmed; blank → `None`), `context: None`; the session starts with
    /// `context: None, maximized: None`. When the profile is `Some`, the
    /// reconciler spawns the shell under that named profile; when `None`,
    /// the global `default_profile` is used.
    pub fn new_session_in_window(
        &mut self,
        window: WindowId,
        index: usize,
        profile: Option<String>,
    ) -> Result<ChangeSummary, OpError> {
        let widx = self
            .window_index(window)
            .ok_or(OpError::UnknownWindow(window))?;
        let sid = self.ids.new_session();
        let layout =
            PanedModel::with_root_leaf(TerminalLeaf::with_profile(self.ids.new_pane(), profile));
        self.sessions.insert(sid, Session::new(sid, layout));
        self.windows[widx].insert_session(sid, index);
        Ok(ChangeSummary {
            created_sessions: vec![sid],
            restrip: vec![window],
            ..Default::default()
        })
    }

    /// Splits `pane` in `session`, adding one new leaf (`ids.new_pane()`)
    /// adjacent to it. An add, not a move — conservation does not apply.
    ///
    /// A maximized session is restored first (`remaximize`), so a split is
    /// never refused for it. The new leaf has `context: None` and the trimmed
    /// `profile`, inheriting the parent's when blank/`None`.
    pub fn split_pane(
        &mut self,
        session: SessionId,
        pane: PaneId,
        direction: SplitDirection,
        profile: Option<String>,
    ) -> Result<ChangeSummary, OpError> {
        let session_ref = self
            .sessions
            .get(&session)
            .ok_or(OpError::UnknownSession(session))?;
        // Validate before minting: a refused split must not advance the id
        // allocator, so a refusal leaves the workspace untouched.
        if !session_ref.layout.leaves().contains(&pane) {
            return Err(OpError::UnknownPane(pane));
        }
        let new_id = self.ids.new_pane();
        let s = self
            .sessions
            .get_mut(&session)
            .expect("presence checked above");
        let restored = s.maximized.take().is_some();
        let id = s
            .layout
            .split_with_id(pane, direction, new_id, profile)
            .expect("target is a present leaf, validated above");
        Ok(ChangeSummary {
            new_pane: Some((session, id)),
            relayout: vec![session],
            remaximize: if restored { vec![session] } else { vec![] },
            ..Default::default()
        })
    }

    /// Repositions `source` next to `target` within `session`. Delegates to
    /// `PanedModel::move_pane`. Refuses (no mutation) on `source == target`
    /// (`SelfTarget`), an unknown id, or a maximized session (`Maximized`). The
    /// moved leaf keeps its attributes.
    pub fn move_pane_within(
        &mut self,
        session: SessionId,
        source: PaneId,
        target: PaneId,
        quadrant: DragQuadrant,
    ) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(OpError::UnknownSession(session))?;
        if source == target {
            return Err(OpError::SelfTarget);
        }
        if s.layout.find(source).is_none() {
            return Err(OpError::UnknownPane(source));
        }
        if s.layout.find(target).is_none() {
            return Err(OpError::UnknownPane(target));
        }
        if s.maximized.is_some() {
            return Err(OpError::Maximized(session));
        }
        let moved = s.layout.move_pane(source, target, quadrant);
        debug_assert!(
            moved,
            "validated preconditions guarantee move_pane succeeds"
        );
        Ok(ChangeSummary {
            relayout: vec![session],
            ..Default::default()
        })
    }

    /// Maximizes `pane` in `session`: `maximized = Some(pane)` and focus moves to it.
    /// Retargeting from another maximized pane is one op. `OnlyPane` for a
    /// single-pane session; `NoOp` if already maximized on `pane`. Structure is
    /// untouched.
    pub fn maximize_pane(
        &mut self,
        session: SessionId,
        pane: PaneId,
    ) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(OpError::UnknownSession(session))?;
        if s.layout.find(pane).is_none() {
            return Err(OpError::UnknownPane(pane));
        }
        if s.maximized == Some(pane) {
            return Err(OpError::NoOp);
        }
        if s.layout.leaves().len() < 2 {
            return Err(OpError::OnlyPane(session));
        }
        s.maximized = Some(pane);
        s.layout.set_focus(pane);
        Ok(ChangeSummary {
            remaximize: vec![session],
            ..Default::default()
        })
    }

    /// Clears the session's maximize; focus is unchanged. `NoOp` if not maximized.
    pub fn unmaximize(&mut self, session: SessionId) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(OpError::UnknownSession(session))?;
        if s.maximized.is_none() {
            return Err(OpError::NoOp);
        }
        s.maximized = None;
        Ok(ChangeSummary {
            remaximize: vec![session],
            ..Default::default()
        })
    }

    /// `unmaximize` if `pane` is the maximized pane, else `maximize_pane` (maximize or
    /// retarget). Never `NoOp` with valid ids; `OnlyPane` for a single-pane session.
    pub fn toggle_maximize(
        &mut self,
        session: SessionId,
        pane: PaneId,
    ) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get(&session)
            .ok_or(OpError::UnknownSession(session))?;
        if s.layout.find(pane).is_none() {
            return Err(OpError::UnknownPane(pane));
        }
        if s.maximized == Some(pane) {
            self.unmaximize(session)
        } else {
            self.maximize_pane(session, pane)
        }
    }

    /// Moves the session's focus to `pane` with no structural change. While
    /// maximized, only the maximized pane may hold focus: another target is
    /// `Maximized(session)`; the maximized pane itself (already focused) is `NoOp`.
    pub fn focus_pane(
        &mut self,
        session: SessionId,
        pane: PaneId,
    ) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(OpError::UnknownSession(session))?;
        if s.layout.find(pane).is_none() {
            return Err(OpError::UnknownPane(pane));
        }
        if s.maximized.is_some_and(|z| z != pane) {
            return Err(OpError::Maximized(session));
        }
        if s.layout.focused() == pane {
            return Err(OpError::NoOp);
        }
        s.layout.set_focus(pane);
        Ok(ChangeSummary {
            refocus: vec![session],
            ..Default::default()
        })
    }

    /// Makes `session` the active tab of `window`. `UnknownSession` if the
    /// session is not a tab of that window; `NoOp` if already active.
    pub fn activate_session(
        &mut self,
        window: WindowId,
        session: SessionId,
    ) -> Result<ChangeSummary, OpError> {
        let widx = self
            .window_index(window)
            .ok_or(OpError::UnknownWindow(window))?;
        let w = &mut self.windows[widx];
        if !w.sessions.contains(&session) {
            return Err(OpError::UnknownSession(session));
        }
        if w.active == session {
            return Err(OpError::NoOp);
        }
        w.active = session;
        Ok(ChangeSummary {
            restrip: vec![window],
            ..Default::default()
        })
    }

    /// Grafts every pane of `source` into `target_session` at
    /// `target_pane`/`quadrant`, then removes `source` (its window loses the
    /// tab — active reassigned per the active-tab rule, or the window removed if
    /// now empty). Conservation holds over the pane ids handed in.
    ///
    /// Refused with `Maximized(target)` while the target is maximized; a maximized
    /// source dissolves and its maximized state is discarded. Before the graft every leaf
    /// of `source` whose context is `None` receives `source.context`
    /// (push-down); leaves keep their own. Leaf profiles are normalized on
    /// entry.
    pub fn graft_session_into_pane(
        &mut self,
        source: SessionId,
        target_session: SessionId,
        target_pane: PaneId,
        quadrant: DragQuadrant,
    ) -> Result<ChangeSummary, OpError> {
        if source == target_session {
            return Err(OpError::SelfTarget);
        }
        if !self.sessions.contains_key(&source) {
            return Err(OpError::UnknownSession(source));
        }
        {
            let target = self
                .sessions
                .get(&target_session)
                .ok_or(OpError::UnknownSession(target_session))?;
            if target.layout.find(target_pane).is_none() {
                return Err(OpError::UnknownPane(target_pane));
            }
            if target.maximized.is_some() {
                return Err(OpError::Maximized(target_session));
            }
            let src = self
                .sessions
                .get(&source)
                .expect("source presence checked above");
            if !target
                .layout
                .can_insert_subtree(src.layout.root(), target_pane)
            {
                return Err(OpError::InvalidSubtree);
            }
        };

        // ---- commit: every refusal returned above; nothing below can fail ----
        let source_win = self
            .window_of(source)
            .expect("every session belongs to a window");
        // Dissolution push-down: the source's grouping context has nowhere
        // else to live, so every departing leaf without its own receives it.
        let mut src = self
            .sessions
            .remove(&source)
            .expect("source presence checked above");
        if let Some(ctx) = src.context.take() {
            src.layout.fill_missing_contexts(&ctx);
        }
        let subtree = src.layout.root().clone();
        {
            let target = self
                .sessions
                .get_mut(&target_session)
                .expect("target validated present");
            target
                .layout
                .insert_subtree(
                    subtree,
                    target_pane,
                    quadrant.split_direction(),
                    quadrant.is_first(),
                )
                .expect("can_insert_subtree validated this graft");
        }
        let source_win_id = self.windows[source_win].id;
        let emptied = self.windows[source_win].remove_session(source);
        let mut summary = ChangeSummary {
            removed_sessions: vec![source],
            relayout: vec![target_session],
            ..Default::default()
        };
        if emptied {
            self.windows.remove(source_win);
            summary.removed_windows.push(source_win_id);
        } else {
            summary.restrip.push(source_win_id);
        }
        // A pane crossing a session boundary can leave either side in a
        // shape that no longer matches what it displays: grafting merges a whole session into a pane of another.
        self.renormalize_contexts(&[target_session], &mut summary);
        Ok(summary)
    }

    /// Tears `pane` (a leaf) out of `session` into a new single-pane session
    /// (`context: None, maximized: None`) inserted into `dest_window` at clamped
    /// `index`, made active. The leaf travels as a struct (id, profile and
    /// pane context conserved); an inherited session context stays behind.
    /// Refuses a sole leaf (`NoOp`) and a hidden pane of a maximized session
    /// (`Maximized`); tearing off the maximized pane un-maximizes the source (`remaximize`).
    pub fn tear_off_pane_to_new_session(
        &mut self,
        session: SessionId,
        pane: PaneId,
        dest_window: WindowId,
        index: usize,
    ) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get(&session)
            .ok_or(OpError::UnknownSession(session))?;
        if s.layout.find(pane).is_none() {
            return Err(OpError::UnknownPane(pane));
        }
        let dest_widx = self
            .window_index(dest_window)
            .ok_or(OpError::UnknownWindow(dest_window))?;
        if s.maximized.is_some_and(|z| z != pane) {
            return Err(OpError::Maximized(session));
        }
        if s.layout.pane_count() < 2 {
            return Err(OpError::NoOp);
        }

        // ---- commit ----
        let new_sid = self.ids.new_session();
        let mut summary = ChangeSummary {
            created_sessions: vec![new_sid],
            relayout: vec![session],
            restrip: vec![dest_window],
            ..Default::default()
        };
        let leaf = {
            let s = self.sessions.get_mut(&session).expect("validated present");
            let leaf = s
                .layout
                .remove_leaf(pane)
                .expect("pane is present and not the sole leaf");
            if s.maximized == Some(pane) {
                s.maximized = None;
                summary.remaximize.push(session);
            }
            leaf
        };
        self.sessions.insert(
            new_sid,
            Session::new(new_sid, PanedModel::with_root_leaf(leaf)),
        );
        self.windows[dest_widx].insert_session(new_sid, index);
        // A pane crossing a session boundary can leave either side in a
        // shape that no longer matches what it displays: the source lost a pane and the new session holds it.
        self.renormalize_contexts(&[session, new_sid], &mut summary);
        Ok(summary)
    }

    /// Tears `pane` (a leaf) out of `session` into a fresh single-pane
    /// session (`context: None, maximized: None`) in a fresh window (that
    /// session active). The leaf travels as a struct. Refuses a sole leaf
    /// (`NoOp`, as the tab-bar tear-off) and a hidden pane of a maximized
    /// session (`Maximized`); tearing off the maximized pane un-maximizes the source.
    pub fn tear_off_pane_to_new_window(
        &mut self,
        session: SessionId,
        pane: PaneId,
    ) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get(&session)
            .ok_or(OpError::UnknownSession(session))?;
        if s.layout.find(pane).is_none() {
            return Err(OpError::UnknownPane(pane));
        }
        if s.maximized.is_some_and(|z| z != pane) {
            return Err(OpError::Maximized(session));
        }
        if s.layout.pane_count() < 2 {
            return Err(OpError::NoOp);
        }

        // ---- commit ----
        let new_sid = self.ids.new_session();
        let new_wid = self.ids.new_window();
        let mut summary = ChangeSummary {
            created_windows: vec![new_wid],
            created_sessions: vec![new_sid],
            relayout: vec![session],
            ..Default::default()
        };
        let leaf = {
            let s = self.sessions.get_mut(&session).expect("validated present");
            let leaf = s
                .layout
                .remove_leaf(pane)
                .expect("pane is present and not the sole leaf");
            if s.maximized == Some(pane) {
                s.maximized = None;
                summary.remaximize.push(session);
            }
            leaf
        };
        self.sessions.insert(
            new_sid,
            Session::new(new_sid, PanedModel::with_root_leaf(leaf)),
        );
        self.windows.push(Window {
            id: new_wid,
            sessions: vec![new_sid],
            active: new_sid,
        });
        // A pane crossing a session boundary can leave either side in a
        // shape that no longer matches what it displays: the source lost a pane and the new session holds it.
        self.renormalize_contexts(&[session, new_sid], &mut summary);
        Ok(summary)
    }

    /// Moves leaf `pane` from `source` to `target_session`, next to
    /// `target_pane`; focus in the target = `pane`. The leaf travels as a
    /// struct. Preconditions, all checked before any mutation: both sessions
    /// known; `source != target_session` (`SelfTarget`); `pane` a leaf of
    /// `source` and `target_pane` a leaf of the target (`UnknownPane`);
    /// target not maximized (`Maximized(target)`); source not maximized on another
    /// pane (`Maximized(source)`). Moving the maximized pane un-maximizes the source.
    /// When `pane` is the source's sole leaf the source **dissolves**: its
    /// context is pushed down into the leaf if the leaf has none, its maximized state is
    /// discarded, and the window cascade is that of `close_session`.
    pub fn move_pane_to_session(
        &mut self,
        source: SessionId,
        pane: PaneId,
        target_session: SessionId,
        target_pane: PaneId,
        quadrant: DragQuadrant,
    ) -> Result<ChangeSummary, OpError> {
        let src = self
            .sessions
            .get(&source)
            .ok_or(OpError::UnknownSession(source))?;
        let tgt = self
            .sessions
            .get(&target_session)
            .ok_or(OpError::UnknownSession(target_session))?;
        if source == target_session {
            return Err(OpError::SelfTarget);
        }
        if src.layout.find(pane).is_none() {
            return Err(OpError::UnknownPane(pane));
        }
        if tgt.layout.find(target_pane).is_none() {
            return Err(OpError::UnknownPane(target_pane));
        }
        if tgt.maximized.is_some() {
            return Err(OpError::Maximized(target_session));
        }
        if src.maximized.is_some_and(|z| z != pane) {
            return Err(OpError::Maximized(source));
        }
        let dissolving = src.layout.pane_count() == 1;

        // ---- commit: every refusal returned above; nothing below can fail ----
        let mut summary = ChangeSummary {
            relayout: vec![target_session],
            ..Default::default()
        };
        let leaf = if dissolving {
            let (removed, cascade) = self.detach_session_cascade(source);
            summary.removed_sessions = cascade.removed_sessions;
            summary.removed_windows = cascade.removed_windows;
            summary.restrip = cascade.restrip;
            let mut leaf = removed
                .layout
                .into_sole_leaf()
                .expect("a dissolving source holds exactly one leaf");
            if leaf.context.is_none() {
                leaf.context = removed.context;
            }
            leaf
        } else {
            let s = self.sessions.get_mut(&source).expect("validated present");
            let leaf = s
                .layout
                .remove_leaf(pane)
                .expect("pane is present and not the sole leaf");
            if s.maximized == Some(pane) {
                s.maximized = None;
                summary.remaximize.push(source);
            }
            summary.relayout.push(source);
            leaf
        };
        self.sessions
            .get_mut(&target_session)
            .expect("target validated present")
            .layout
            .insert_leaf(
                leaf,
                target_pane,
                quadrant.split_direction(),
                quadrant.is_first(),
            )
            .expect("target pane present; the moved id is unique across the workspace");
        // A pane crossing a session boundary can leave either side in a
        // shape that no longer matches what it displays: one session lost a pane and another gained it.
        self.renormalize_contexts(&[source, target_session], &mut summary);
        Ok(summary)
    }

    /// Moves `session` to `dest_window` at `index`. A same-window move is a pure
    /// reorder (clamp `[0, len-1]`; refuse if the target equals the current
    /// position). A cross-window move removes it from its window (source active
    /// reassigned per the active-tab reassignment rule, or source window removed
    /// if now empty) and inserts it (clamp `[0, len]`), made active.
    ///
    /// Never maximize-gated; the session travels intact (`layout`, `meta`,
    /// `context`, `maximized`); emits no `relayout`.
    pub fn move_session_to_window(
        &mut self,
        session: SessionId,
        dest_window: WindowId,
        index: usize,
    ) -> Result<ChangeSummary, OpError> {
        let src_widx = self
            .window_of(session)
            .ok_or(OpError::UnknownSession(session))?;
        let dest_widx = self
            .window_index(dest_window)
            .ok_or(OpError::UnknownWindow(dest_window))?;
        let src_win_id = self.windows[src_widx].id;

        if src_widx == dest_widx {
            let w = &mut self.windows[src_widx];
            let cur = w
                .sessions
                .iter()
                .position(|&s| s == session)
                .expect("membership");
            let target = index.min(w.sessions.len() - 1);
            if target == cur {
                return Err(OpError::NoOp);
            }
            w.sessions.remove(cur);
            w.sessions.insert(target, session);
            return Ok(ChangeSummary {
                restrip: vec![src_win_id],
                ..Default::default()
            });
        }

        let mut summary = ChangeSummary::default();
        let emptied = self.windows[src_widx].remove_session(session);
        if emptied {
            self.windows.remove(src_widx);
            summary.removed_windows.push(src_win_id);
        } else {
            summary.restrip.push(src_win_id);
        }
        let dest_widx = self
            .window_index(dest_window)
            .expect("dest window still present");
        let dest_len = self.windows[dest_widx].sessions.len();
        self.windows[dest_widx].insert_session(session, index.min(dest_len));
        summary.restrip.push(dest_window);
        Ok(summary)
    }

    /// Tears `session` out into a brand-new window (its old window's active
    /// reassigned per the active-tab reassignment rule). Refuses if the session
    /// already is its window's only tab. This is the gesture that maps to
    /// libadwaita's real `create-window`.
    ///
    /// Never maximize-gated; the session travels intact (`layout`, `meta`,
    /// `context`, `maximized`); emits no `relayout`.
    pub fn tear_off_session_to_new_window(
        &mut self,
        session: SessionId,
    ) -> Result<ChangeSummary, OpError> {
        let src_widx = self
            .window_of(session)
            .ok_or(OpError::UnknownSession(session))?;
        if self.windows[src_widx].sessions.len() < 2 {
            return Err(OpError::NoOp);
        }
        let new_wid = self.ids.new_window();
        let src_win_id = self.windows[src_widx].id;
        let emptied = self.windows[src_widx].remove_session(session);
        debug_assert!(
            !emptied,
            "a window with >= 2 tabs cannot empty by losing one"
        );
        self.windows.push(Window {
            id: new_wid,
            sessions: vec![session],
            active: session,
        });
        Ok(ChangeSummary {
            created_windows: vec![new_wid],
            restrip: vec![src_win_id],
            ..Default::default()
        })
    }

    /// Removes `pane` and collapses the split. If it was the last leaf, the
    /// session is removed (its window's active reassigned per the active-tab
    /// reassignment rule, or the window removed if now empty; an empty workspace
    /// is the quit state).
    ///
    /// Never maximize-gated. If `pane` was the maximized pane, or the close leaves
    /// the maximized pane alone, the session un-maximizes (`remaximize`). A last-leaf
    /// close removes the session (no `remaximize`).
    pub fn close_pane(
        &mut self,
        session: SessionId,
        pane: PaneId,
    ) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get(&session)
            .ok_or(OpError::UnknownSession(session))?;
        if s.layout.find(pane).is_none() {
            return Err(OpError::UnknownPane(pane));
        }
        if s.layout.pane_count() >= 2 {
            let s = self.sessions.get_mut(&session).expect("validated present");
            s.layout.close(pane);
            let mut summary = ChangeSummary {
                relayout: vec![session],
                ..Default::default()
            };
            // Exception 1 of the maximize gate: closing the maximized pane un-maximizes;
            // closing a hidden pane keeps the maximized state unless the maximized pane is
            // now alone (auto-unmaximize). Only a real change emits `remaximize`.
            if s.maximized.is_some() && (s.maximized == Some(pane) || s.layout.pane_count() == 1) {
                s.maximized = None;
                summary.remaximize.push(session);
            }
            // Losing the pane that disagreed can leave the survivors in
            // agreement, and one colour on every pane is a session colour.
            if normalize_session_contexts(s) {
                summary.recontext.push(session);
            }
            return Ok(summary);
        }
        Ok(self.detach_session_cascade(session).1)
    }

    /// Removes an entire session, cascading window/active bookkeeping.
    pub fn close_session(&mut self, session: SessionId) -> Result<ChangeSummary, OpError> {
        if self.window_of(session).is_none() {
            return Err(OpError::UnknownSession(session));
        }
        Ok(self.detach_session_cascade(session).1)
    }

    /// Removes an entire window and every session it holds.
    pub fn close_window(&mut self, window: WindowId) -> Result<ChangeSummary, OpError> {
        let widx = self
            .window_index(window)
            .ok_or(OpError::UnknownWindow(window))?;
        let removed = self.windows.remove(widx);
        for sid in &removed.sessions {
            self.sessions.remove(sid);
        }
        Ok(ChangeSummary {
            removed_windows: vec![window],
            removed_sessions: removed.sessions,
            ..Default::default()
        })
    }

    /// Removes `session` from the map and from its window (reassigning
    /// active or removing the window), returning the removed `Session` and
    /// the removal summary. Shared by every session-removing path.
    fn detach_session_cascade(&mut self, session: SessionId) -> (Session, ChangeSummary) {
        let widx = self
            .window_of(session)
            .expect("caller verified the session exists");
        let removed = self
            .sessions
            .remove(&session)
            .expect("caller verified the session exists");
        let win_id = self.windows[widx].id;
        let emptied = self.windows[widx].remove_session(session);
        let mut summary = ChangeSummary {
            removed_sessions: vec![session],
            ..Default::default()
        };
        if emptied {
            self.windows.remove(widx);
            summary.removed_windows.push(win_id);
        } else {
            summary.restrip.push(win_id);
        }
        (removed, summary)
    }

    /// Sets a session's title override (empty/whitespace normalizes to `None`).
    /// Metadata only; the auto-title stays view-side.
    pub fn set_custom_title(
        &mut self,
        session: SessionId,
        title: Option<String>,
    ) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(OpError::UnknownSession(session))?;
        s.meta.set_custom_title(title);
        Ok(ChangeSummary {
            retitle: vec![session],
            ..Default::default()
        })
    }

    /// Sets or clears the pane-level context of `pane` in `session`. Refuses
    /// a non-finite colour with `InvalidContext` and a same-value write
    /// (bit-exact, `None`→`None` included) with `NoOp`. Nothing else changes.
    pub fn set_pane_context(
        &mut self,
        session: SessionId,
        pane: PaneId,
        context: Option<ContextTag>,
    ) -> Result<ChangeSummary, OpError> {
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(OpError::UnknownSession(session))?;
        let leaf = s.layout.find_leaf(pane).ok_or(OpError::UnknownPane(pane))?;
        if context.as_ref().is_some_and(|c| !c.color.is_finite()) {
            return Err(OpError::InvalidContext);
        }
        if leaf.context == context {
            return Err(OpError::NoOp);
        }
        // The pane already shows this colour, inherited from the session.
        // Writing it onto the pane would change nothing on screen and would
        // dissolve the session colour for no reason.
        if leaf.context.is_none() && context.is_some() && s.context == context {
            return Err(OpError::NoOp);
        }

        s.layout.set_context(pane, context);
        let normalized = normalize_session_contexts(s);

        if normalized {
            // Every pane's resolved colour may have moved, not just this one.
            return Ok(ChangeSummary {
                recontext: vec![session],
                ..Default::default()
            });
        }
        Ok(ChangeSummary {
            recontext_panes: vec![(session, pane)],
            ..Default::default()
        })
    }

    /// Assigns or clears the session-level (grouping) context. `Some(c)`
    /// **absorbs**: every leaf of the session loses its own context in the
    /// same op; a non-finite `c` is refused with `InvalidContext`; the same
    /// value with no lingering pane context is `NoOp`. `None` never touches
    /// pane contexts and is `NoOp` when already `None`. Multiple sessions may
    /// share a colour.
    pub fn set_session_context(
        &mut self,
        session_id: SessionId,
        context: Option<ContextTag>,
    ) -> Result<ChangeSummary, OpError> {
        let session = self
            .sessions
            .get_mut(&session_id)
            .ok_or(OpError::UnknownSession(session_id))?;
        match context {
            Some(tag) => {
                if !tag.color.is_finite() {
                    return Err(OpError::InvalidContext);
                }
                let no_pane_context = session
                    .layout
                    .leaf_refs()
                    .iter()
                    .all(|l| l.context.is_none());
                if session.context.as_ref() == Some(&tag) && no_pane_context {
                    return Err(OpError::NoOp);
                }
                session.context = Some(tag);
                session.layout.clear_all_contexts();
            }
            None => {
                if session.context.is_none() {
                    return Err(OpError::NoOp);
                }
                session.context = None;
            }
        }
        Ok(ChangeSummary {
            recontext: vec![session_id],
            ..Default::default()
        })
    }

    /// Runs [`normalize_session_contexts`] over `sessions`, recording the ones
    /// that changed in `summary.recontext`.
    ///
    /// Ids that no longer exist are skipped: an op that dissolves a session
    /// still names it here, and naming it is cheaper than every caller working
    /// out whether it survived.
    fn renormalize_contexts(&mut self, sessions: &[SessionId], summary: &mut ChangeSummary) {
        for &id in sessions {
            let Some(session) = self.sessions.get_mut(&id) else {
                continue;
            };
            if normalize_session_contexts(session) && !summary.recontext.contains(&id) {
                summary.recontext.push(id);
            }
        }
    }

    /// Structural equality: window order, and for each window its `sessions`
    /// order + `active`; and for each session its layout (`structurally_eq`,
    /// focus and leaf contexts included), metadata, context and maximized.
    /// Allocator state is excluded.
    /// This is the "did not change" comparator the property harness uses for
    /// the no-mutation guarantee.
    pub fn structurally_eq(&self, other: &Workspace) -> bool {
        if self.windows.len() != other.windows.len() {
            return false;
        }
        for (a, b) in self.windows.iter().zip(&other.windows) {
            if a.id != b.id || a.sessions != b.sessions || a.active != b.active {
                return false;
            }
        }
        if self.sessions.len() != other.sessions.len() {
            return false;
        }
        for (id, sa) in &self.sessions {
            match other.sessions.get(id) {
                Some(sb) => {
                    if !sa.layout.structurally_eq(&sb.layout)
                        || sa.meta != sb.meta
                        || sa.context != sb.context
                        || sa.maximized != sb.maximized
                    {
                        return false;
                    }
                }
                None => return false,
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{ContextColorSpec, ContextTag};
    use crate::ids::IdSource;
    use crate::types::{DragQuadrant, SplitDirection};

    /// A finite harmonized tag at the given hue.
    fn ctx_tag(hue: f32) -> ContextTag {
        ContextTag {
            color: ContextColorSpec::Harmonized { hue, chroma: 48.0 },
        }
    }

    #[test]
    fn locate_pane_finds_the_window_and_session_until_closed() {
        let mut ws = Workspace::new(IdSource::counter());
        let (w, s) = (ws.windows()[0].id, ws.windows()[0].sessions[0]);
        let p = ws.session(s).expect("seed session").layout.focused();
        assert_eq!(ws.locate_pane(p), Some((w, s)));
        let (_, q) = ws
            .split_pane(s, p, SplitDirection::Horizontal, None)
            .expect("split")
            .new_pane
            .expect("a split mints a pane");
        assert_eq!(ws.locate_pane(q), Some((w, s)));
        ws.close_pane(s, q).expect("close");
        assert_eq!(ws.locate_pane(q), None);
    }

    /// A tag with a NaN hue — never storable.
    fn nan_tag() -> ContextTag {
        ctx_tag(f32::NAN)
    }

    /// Reads the ratio of the split separating `a` from `b`.
    fn ratio_of(ws: &Workspace, session: SessionId, a: PaneId, b: PaneId) -> f64 {
        ws.session(session)
            .expect("session")
            .layout
            .ratio_between(a, b)
            .expect("a split separates the two panes")
    }

    /// A session split once, returning its id and its two leaves in order.
    fn split_once(ws: &mut Workspace, direction: SplitDirection) -> (SessionId, PaneId, PaneId) {
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).expect("session").layout.focused();
        let b = ws
            .split_pane(s0, a, direction, None)
            .expect("split")
            .new_pane
            .expect("new pane")
            .1;
        (s0, a, b)
    }

    #[test]
    fn resize_split_writes_the_separating_split_ratio() {
        let mut ws = Workspace::new(IdSource::counter());
        let (s0, a, b) = split_once(&mut ws, SplitDirection::Horizontal);
        assert_eq!(ratio_of(&ws, s0, a, b), 0.5, "splits start at 0.5");

        let summary = ws.resize_split(s0, a, b, 0.72).expect("resize");
        assert_eq!(summary, ChangeSummary::default(), "no view work is implied");
        assert_eq!(ratio_of(&ws, s0, a, b), 0.72);
    }

    /// The point of naming a split by one leaf per side: a divider between two
    /// nested splits has no direct child leaf at all, and must still resize.
    #[test]
    fn resize_split_names_a_divider_between_two_nested_splits() {
        let mut ws = Workspace::new(IdSource::counter());
        let (s0, a, b) = split_once(&mut ws, SplitDirection::Horizontal);
        // (a / c) | (b / d): neither side of the root divider is a leaf.
        let c = ws
            .split_pane(s0, a, SplitDirection::Vertical, None)
            .expect("split a")
            .new_pane
            .expect("new pane")
            .1;
        ws.split_pane(s0, b, SplitDirection::Vertical, None)
            .expect("split b");

        ws.resize_split(s0, a, b, 0.72).expect("resize the root");
        assert_eq!(ratio_of(&ws, s0, a, b), 0.72);
        assert_eq!(
            ratio_of(&ws, s0, a, c),
            0.5,
            "a nested divider is a different split and is untouched"
        );
    }

    #[test]
    fn resize_split_clamps_to_the_model_range() {
        let mut ws = Workspace::new(IdSource::counter());
        let (s0, a, b) = split_once(&mut ws, SplitDirection::Horizontal);

        ws.resize_split(s0, a, b, 0.01).expect("clamped low");
        assert_eq!(ratio_of(&ws, s0, a, b), 0.1);
        ws.resize_split(s0, a, b, 42.0).expect("clamped high");
        assert_eq!(ratio_of(&ws, s0, a, b), 0.9);
    }

    #[test]
    fn resize_split_refuses_an_unchanged_ratio() {
        let mut ws = Workspace::new(IdSource::counter());
        let (s0, a, b) = split_once(&mut ws, SplitDirection::Horizontal);

        assert_eq!(
            ws.resize_split(s0, a, b, 0.5),
            Err(OpError::NoOp),
            "same ratio"
        );
        ws.resize_split(s0, a, b, 0.3).expect("changed");
        let before = ws.clone();
        assert_eq!(
            ws.resize_split(s0, a, b, 0.3),
            Err(OpError::NoOp),
            "same ratio again"
        );
        assert!(ws.structurally_eq(&before), "a refusal mutates nothing");
    }

    #[test]
    fn resize_split_refuses_a_clamped_noop_and_a_non_finite_ratio() {
        let mut ws = Workspace::new(IdSource::counter());
        let (s0, a, b) = split_once(&mut ws, SplitDirection::Horizontal);
        ws.resize_split(s0, a, b, 0.1).expect("to the low clamp");

        let before = ws.clone();
        assert_eq!(
            ws.resize_split(s0, a, b, -3.0),
            Err(OpError::NoOp),
            "clamps onto the value already stored"
        );
        assert_eq!(ws.resize_split(s0, a, b, f64::NAN), Err(OpError::NoOp));
        assert_eq!(ws.resize_split(s0, a, b, f64::INFINITY), Err(OpError::NoOp));
        assert!(ws.structurally_eq(&before), "a refusal mutates nothing");
    }

    #[test]
    fn resize_split_refuses_unknown_ids_and_an_unsplit_session() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let before = ws.clone();

        assert_eq!(
            ws.resize_split(s0, a, a, 0.7),
            Err(OpError::NoOp),
            "a sole root pane has no divider"
        );
        let ghost = PaneId(uuid::Uuid::from_u128(9999));
        assert_eq!(
            ws.resize_split(s0, ghost, a, 0.7),
            Err(OpError::UnknownPane(ghost))
        );
        assert_eq!(
            ws.resize_split(s0, a, ghost, 0.7),
            Err(OpError::UnknownPane(ghost))
        );
        let no_session = SessionId(uuid::Uuid::from_u128(8888));
        assert_eq!(
            ws.resize_split(no_session, a, a, 0.7),
            Err(OpError::UnknownSession(no_session))
        );
        assert!(ws.structurally_eq(&before));
    }

    /// The pair is ordered: `(second, first)` names no split, so a swapped
    /// pair refuses rather than resizing the wrong divider.
    #[test]
    fn resize_split_refuses_a_reversed_pair() {
        let mut ws = Workspace::new(IdSource::counter());
        let (s0, a, b) = split_once(&mut ws, SplitDirection::Horizontal);
        let before = ws.clone();

        assert_eq!(ws.resize_split(s0, b, a, 0.7), Err(OpError::NoOp));
        assert!(ws.structurally_eq(&before));
    }

    #[test]
    fn resize_split_is_not_maximize_gated_and_leaves_other_sessions_alone() {
        let mut ws = Workspace::new(IdSource::counter());
        let (s0, a, b) = split_once(&mut ws, SplitDirection::Horizontal);

        let w0 = ws.windows()[0].id;
        let other = ws
            .new_session_in_window(w0, 1, None)
            .unwrap()
            .created_sessions[0];
        let oa = ws.session(other).unwrap().layout.focused();
        let ob = ws
            .split_pane(other, oa, SplitDirection::Vertical, None)
            .unwrap()
            .new_pane
            .expect("new pane")
            .1;

        ws.maximize_pane(s0, b).expect("maximize");
        ws.resize_split(s0, a, b, 0.25)
            .expect("a ratio change is invisible while maximized, so it is allowed");
        assert_eq!(ratio_of(&ws, s0, a, b), 0.25);
        assert_eq!(
            ws.session(s0).unwrap().maximized,
            Some(b),
            "maximize untouched"
        );
        assert_eq!(ratio_of(&ws, other, oa, ob), 0.5, "other session untouched");
    }

    #[test]
    fn change_summary_default_is_empty() {
        let s = ChangeSummary::default();
        assert!(s.created_windows.is_empty());
        assert!(s.removed_windows.is_empty());
        assert!(s.created_sessions.is_empty());
        assert!(s.removed_sessions.is_empty());
        assert!(s.relayout.is_empty());
        assert!(s.restrip.is_empty());
        assert!(s.retitle.is_empty());
        assert!(s.recontext.is_empty());
        assert!(s.recontext_panes.is_empty());
        assert!(s.reprofile.is_empty());
        assert!(s.remaximize.is_empty());
        assert!(s.refocus.is_empty());
        assert_eq!(s.new_pane, None);
    }

    #[test]
    fn change_summary_deserializes_missing_fields_as_empty() {
        let s: ChangeSummary = serde_json::from_str("{}").expect("all fields default");
        assert_eq!(s, ChangeSummary::default());
        let sid = SessionId(uuid::Uuid::from_u128(1));
        let pid = PaneId(uuid::Uuid::from_u128(2));
        let with_pane = ChangeSummary {
            new_pane: Some((sid, pid)),
            reprofile: vec![(sid, pid)],
            ..Default::default()
        };
        let json = serde_json::to_string(&with_pane).unwrap();
        let back: ChangeSummary = serde_json::from_str(&json).unwrap();
        assert_eq!(back, with_pane);
    }

    #[test]
    fn op_error_displays_a_reason() {
        assert_eq!(
            OpError::SelfTarget.to_string(),
            "operation target is its own source"
        );
        assert!(!OpError::NoOp.to_string().is_empty());
        assert!(!OpError::InvalidSubtree.to_string().is_empty());
        let sid = SessionId(uuid::Uuid::from_u128(5));
        assert!(OpError::Maximized(sid).to_string().contains("maximized"));
        assert!(!OpError::InvalidProfileName.to_string().is_empty());
        assert!(!OpError::InvalidContext.to_string().is_empty());
    }

    #[test]
    fn workspace_rename_profile_updates_all_sessions() {
        let mut ws = Workspace::new(IdSource::counter());
        ws.new_window().unwrap();
        ws.new_window().unwrap();
        let sids: Vec<_> = ws.session_ids();
        let mut expected = Vec::new();
        for sid in &sids {
            let focused = ws.session(*sid).unwrap().layout.focused();
            ws.set_pane_profile(*sid, focused, Some("old".to_string()))
                .unwrap();
            expected.push((*sid, focused));
        }
        let summary = ws.rename_profile("old", "new").expect("rename");
        assert_eq!(summary.reprofile.len(), sids.len());
        assert_eq!(sorted(summary.reprofile.clone()), sorted(expected));
        for sid in &sids {
            let focused = ws.session(*sid).unwrap().layout.focused();
            let leaf = ws.session(*sid).unwrap().layout.find_leaf(focused).unwrap();
            assert_eq!(leaf.profile.as_deref(), Some("new"));
        }
    }

    #[test]
    fn rename_profile_blank_new_is_invalid_even_when_nothing_would_match() {
        let mut ws = Workspace::new(IdSource::counter());
        let before = ws.clone();
        assert_eq!(
            ws.rename_profile("dev", "  "),
            Err(OpError::InvalidProfileName)
        );
        assert_eq!(ws.rename_profile("", ""), Err(OpError::InvalidProfileName));
        assert_eq!(
            ws.rename_profile("  ", "\t"),
            Err(OpError::InvalidProfileName)
        );
        assert!(ws.structurally_eq(&before));
    }

    #[test]
    fn rename_profile_same_name_or_no_match_is_noop() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        ws.set_pane_profile(s0, a, Some("dev".to_string())).unwrap();
        let before = ws.clone();
        assert_eq!(
            ws.rename_profile("dev", " dev "),
            Err(OpError::NoOp),
            "same after trim"
        );
        assert_eq!(
            ws.rename_profile("ops", "x"),
            Err(OpError::NoOp),
            "no leaf on old"
        );
        assert_eq!(
            ws.rename_profile("", "x"),
            Err(OpError::NoOp),
            "blank old matches nothing"
        );
        assert!(ws.structurally_eq(&before));
    }

    #[test]
    fn rename_profile_merges_onto_an_existing_name_and_reports_only_renamed_leaves() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let b = ws
            .split_pane(s0, a, SplitDirection::Horizontal, None)
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        ws.set_pane_profile(s0, a, Some("old".to_string())).unwrap();
        ws.set_pane_profile(s0, b, Some("new".to_string())).unwrap();
        let summary = ws.rename_profile(" old", "new ").expect("merge allowed");
        assert_eq!(summary.reprofile, vec![(s0, a)], "only the renamed leaf");
        let s = ws.session(s0).unwrap();
        assert_eq!(
            s.layout.find_leaf(a).unwrap().profile.as_deref(),
            Some("new")
        );
        assert_eq!(
            s.layout.find_leaf(b).unwrap().profile.as_deref(),
            Some("new")
        );
    }

    #[test]
    fn set_pane_profile_reports_reprofile_and_normalizes() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let summary = ws
            .set_pane_profile(s0, a, Some(" dev ".to_string()))
            .expect("set");
        assert_eq!(summary.reprofile, vec![(s0, a)]);
        assert!(summary.relayout.is_empty());
        assert_eq!(
            ws.session(s0)
                .unwrap()
                .layout
                .find_leaf(a)
                .unwrap()
                .profile
                .as_deref(),
            Some("dev")
        );
        let summary = ws
            .set_pane_profile(s0, a, Some("".to_string()))
            .expect("blank normalizes to None, which is a change");
        assert_eq!(summary.reprofile, vec![(s0, a)]);
        assert_eq!(
            ws.session(s0).unwrap().layout.find_leaf(a).unwrap().profile,
            None
        );
    }

    #[test]
    fn set_pane_profile_same_value_after_trim_is_noop() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        assert_eq!(ws.set_pane_profile(s0, a, None), Err(OpError::NoOp));
        assert_eq!(
            ws.set_pane_profile(s0, a, Some("  ".to_string())),
            Err(OpError::NoOp)
        );
        ws.set_pane_profile(s0, a, Some("dev".to_string())).unwrap();
        let before = ws.clone();
        assert_eq!(
            ws.set_pane_profile(s0, a, Some("  dev ".to_string())),
            Err(OpError::NoOp)
        );
        assert!(ws.structurally_eq(&before));
        assert!(
            ws.set_pane_profile(s0, a, Some("Dev".to_string())).is_ok(),
            "byte-wise: case differs"
        );
    }

    #[test]
    fn set_pane_profile_unknown_ids_refused_and_config_agnostic() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let fake = PaneId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.set_pane_profile(s0, fake, Some("dev".to_string())),
            Err(OpError::UnknownPane(fake))
        );
        let fake_sid = SessionId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.set_pane_profile(fake_sid, a, Some("dev".to_string())),
            Err(OpError::UnknownSession(fake_sid))
        );
        assert!(
            ws.set_pane_profile(s0, a, Some("no-such-profile".to_string()))
                .is_ok(),
            "the core never validates names against the config"
        );
    }

    /// Maximizes the sole pane of a session, a state `maximize_pane` refuses
    /// to create: the ops that meet it anyway stay defensive about it.
    fn force_sole_maximized(ws: &mut Workspace, session: SessionId, pane: PaneId) {
        let s = ws.sessions.get_mut(&session).unwrap();
        s.maximized = Some(pane);
        s.layout.set_focus(pane);
    }

    /// One window, one session with leaves `[a, b]`, focused `b`.
    fn two_pane_workspace() -> (Workspace, SessionId, PaneId, PaneId) {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let b = ws
            .split_pane(s0, a, SplitDirection::Horizontal, None)
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        (ws, s0, a, b)
    }

    #[test]
    fn maximize_pane_sets_maximized_and_focus_and_reports_remaximize() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        assert_eq!(ws.session(s0).unwrap().layout.focused(), b);
        let summary = ws.maximize_pane(s0, a).expect("maximize");
        assert_eq!(summary.remaximize, vec![s0]);
        assert!(summary.refocus.is_empty() && summary.relayout.is_empty());
        let s = ws.session(s0).unwrap();
        assert_eq!(s.maximized, Some(a));
        assert_eq!(
            s.layout.focused(),
            a,
            "maximize_pane focuses the maximized pane"
        );
        assert_eq!(s.layout.pane_count(), 2, "structure untouched");
    }

    #[test]
    fn maximize_pane_retargets_in_one_op_and_same_target_is_noop() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        ws.maximize_pane(s0, a).unwrap();
        let before = ws.clone();
        assert_eq!(ws.maximize_pane(s0, a), Err(OpError::NoOp));
        assert!(ws.structurally_eq(&before));
        let summary = ws.maximize_pane(s0, b).expect("retarget");
        assert_eq!(summary.remaximize, vec![s0]);
        assert_eq!(ws.session(s0).unwrap().maximized, Some(b));
        assert_eq!(ws.session(s0).unwrap().layout.focused(), b);
    }

    #[test]
    fn maximize_pane_on_a_single_pane_session_is_refused_without_mutation() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let before = ws.clone();
        assert_eq!(ws.maximize_pane(s0, a), Err(OpError::OnlyPane(s0)));
        assert_eq!(ws.toggle_maximize(s0, a), Err(OpError::OnlyPane(s0)));
        assert!(ws.structurally_eq(&before));
        assert_eq!(ws.session(s0).unwrap().maximized, None);
    }

    #[test]
    fn maximize_pane_on_a_leaf_of_another_session_is_unknown_pane() {
        let (mut ws, s0, a, _b) = two_pane_workspace();
        let w = ws.windows()[0].id;
        let s1 = ws
            .new_session_in_window(w, 1, None)
            .unwrap()
            .created_sessions[0];
        assert_eq!(ws.maximize_pane(s1, a), Err(OpError::UnknownPane(a)));
        assert_eq!(ws.session(s1).unwrap().maximized, None);
        assert_eq!(ws.session(s0).unwrap().maximized, None);
        let fake = SessionId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.maximize_pane(fake, a),
            Err(OpError::UnknownSession(fake))
        );
    }

    #[test]
    fn unmaximize_clears_and_keeps_focus_and_noops_when_not_maximized() {
        let (mut ws, s0, a, _b) = two_pane_workspace();
        assert_eq!(ws.unmaximize(s0), Err(OpError::NoOp));
        ws.maximize_pane(s0, a).unwrap();
        let summary = ws.unmaximize(s0).expect("unmaximize");
        assert_eq!(summary.remaximize, vec![s0]);
        assert_eq!(ws.session(s0).unwrap().maximized, None);
        assert_eq!(
            ws.session(s0).unwrap().layout.focused(),
            a,
            "focus unchanged"
        );
        let fake = SessionId(uuid::Uuid::new_v4());
        assert_eq!(ws.unmaximize(fake), Err(OpError::UnknownSession(fake)));
    }

    #[test]
    fn toggle_maximize_never_noops_with_valid_ids() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        assert_eq!(ws.toggle_maximize(s0, a).unwrap().remaximize, vec![s0]);
        assert_eq!(ws.session(s0).unwrap().maximized, Some(a));
        assert_eq!(
            ws.toggle_maximize(s0, b).unwrap().remaximize,
            vec![s0],
            "retargets"
        );
        assert_eq!(ws.session(s0).unwrap().maximized, Some(b));
        assert_eq!(
            ws.toggle_maximize(s0, b).unwrap().remaximize,
            vec![s0],
            "un-maximizes"
        );
        assert_eq!(ws.session(s0).unwrap().maximized, None);
        let fake = PaneId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.toggle_maximize(s0, fake),
            Err(OpError::UnknownPane(fake))
        );
    }

    #[test]
    fn focus_pane_moves_focus_without_structure_change_and_noops_when_focused() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        let summary = ws.focus_pane(s0, a).expect("focus");
        assert_eq!(summary.refocus, vec![s0]);
        assert!(summary.relayout.is_empty());
        assert_eq!(ws.session(s0).unwrap().layout.focused(), a);
        assert_eq!(ws.focus_pane(s0, a), Err(OpError::NoOp));
        assert_eq!(ws.focus_pane(s0, b).unwrap().refocus, vec![s0]);
        let fake = PaneId(uuid::Uuid::new_v4());
        assert_eq!(ws.focus_pane(s0, fake), Err(OpError::UnknownPane(fake)));
        let fake_sid = SessionId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.focus_pane(fake_sid, a),
            Err(OpError::UnknownSession(fake_sid))
        );
    }

    #[test]
    fn focus_pane_while_maximized_refuses_hidden_panes_and_noops_on_the_maximized_one() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        ws.maximize_pane(s0, a).unwrap();
        let before = ws.clone();
        assert_eq!(ws.focus_pane(s0, b), Err(OpError::Maximized(s0)));
        assert!(ws.structurally_eq(&before));
        assert_eq!(ws.focus_pane(s0, a), Err(OpError::NoOp));
        let fake = PaneId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.focus_pane(s0, fake),
            Err(OpError::UnknownPane(fake)),
            "Maximized is reported only when every id is valid"
        );
    }

    #[test]
    fn activate_session_sets_active_and_reports_restrip() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let s1 = ws
            .new_session_in_window(w, 1, None)
            .unwrap()
            .created_sessions[0];
        assert_eq!(ws.window(w).unwrap().active, s1);
        let summary = ws.activate_session(w, s0).expect("activate");
        assert_eq!(summary.restrip, vec![w]);
        assert_eq!(ws.window(w).unwrap().active, s0);
        assert_eq!(ws.activate_session(w, s0), Err(OpError::NoOp));
    }

    #[test]
    fn activate_session_refuses_unknown_window_and_non_member_session() {
        let mut ws = Workspace::new(IdSource::counter());
        let w0 = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let created = ws.new_window().unwrap();
        let (w1, s1) = (created.created_windows[0], created.created_sessions[0]);
        let before = ws.clone();
        assert_eq!(
            ws.activate_session(w0, s1),
            Err(OpError::UnknownSession(s1)),
            "in another window"
        );
        let fake_w = WindowId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.activate_session(fake_w, s0),
            Err(OpError::UnknownWindow(fake_w))
        );
        assert!(ws.structurally_eq(&before));
        assert_eq!(ws.window(w1).unwrap().active, s1);
    }

    #[test]
    fn split_pane_while_maximized_restores_the_layout_then_splits() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        ws.maximize_pane(s0, a).unwrap();
        let split = ws
            .split_pane(s0, a, SplitDirection::Vertical, None)
            .unwrap();
        let (_, new) = split.new_pane.unwrap();
        assert_eq!(split.remaximize, vec![s0], "the restore is reported");
        assert_eq!(split.relayout, vec![s0]);
        let session = ws.session(s0).unwrap();
        assert_eq!(session.maximized, None);
        assert_eq!(session.layout.leaves(), vec![a, new, b]);

        // A hidden pane may be split too: same restore.
        ws.maximize_pane(s0, a).unwrap();
        let split = ws
            .split_pane(s0, b, SplitDirection::Vertical, None)
            .unwrap();
        assert_eq!(split.remaximize, vec![s0]);
        assert_eq!(ws.session(s0).unwrap().maximized, None);
    }

    #[test]
    fn split_pane_unknown_pane_leaves_a_maximized_session_alone() {
        let (mut ws, s0, a, _b) = two_pane_workspace();
        ws.maximize_pane(s0, a).unwrap();
        let before = ws.clone();
        let ids_before = serde_json::to_string(&ws.ids).unwrap();
        let fake = PaneId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.split_pane(s0, fake, SplitDirection::Vertical, None),
            Err(OpError::UnknownPane(fake))
        );
        assert!(ws.structurally_eq(&before));
        assert_eq!(ws.session(s0).unwrap().maximized, Some(a));
        assert_eq!(serde_json::to_string(&ws.ids).unwrap(), ids_before);
    }

    #[test]
    fn split_pane_without_maximize_reports_no_remaximize() {
        let (mut ws, s0, a, _b) = two_pane_workspace();
        let split = ws
            .split_pane(s0, a, SplitDirection::Vertical, None)
            .unwrap();
        assert!(split.remaximize.is_empty());
    }

    #[test]
    fn move_pane_within_refused_while_maximized() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        ws.maximize_pane(s0, a).unwrap();
        let before = ws.clone();
        assert_eq!(
            ws.move_pane_within(s0, a, b, DragQuadrant::Right),
            Err(OpError::Maximized(s0))
        );
        assert_eq!(
            ws.move_pane_within(s0, a, a, DragQuadrant::Right),
            Err(OpError::SelfTarget),
            "SelfTarget is an id check and precedes Maximized"
        );
        assert!(ws.structurally_eq(&before));
    }

    #[test]
    fn move_pane_within_conserves_leaf_attributes() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        ws.set_pane_profile(s0, a, Some("dev".to_string())).unwrap();
        ws.set_pane_context(s0, a, Some(ctx_tag(25.0))).unwrap();
        ws.move_pane_within(s0, a, b, DragQuadrant::Bottom).unwrap();
        let leaf = ws.session(s0).unwrap().layout.find_leaf(a).unwrap();
        assert_eq!(leaf.profile.as_deref(), Some("dev"));
        assert_eq!(leaf.context, Some(ctx_tag(25.0)));
    }

    #[test]
    fn ops_on_other_sessions_are_never_maximize_gated() {
        let (mut ws, s0, a, _b) = two_pane_workspace();
        let w = ws.windows()[0].id;
        let s1 = ws
            .new_session_in_window(w, 1, None)
            .unwrap()
            .created_sessions[0];
        let p1 = ws.session(s1).unwrap().layout.focused();
        ws.maximize_pane(s0, a).unwrap();
        assert!(ws
            .split_pane(s1, p1, SplitDirection::Horizontal, None)
            .is_ok());
        assert!(
            ws.set_custom_title(s0, Some("t".to_string())).is_ok(),
            "attributes never gated"
        );
        assert!(ws.set_pane_profile(s0, a, Some("dev".to_string())).is_ok());
        assert!(ws.set_session_context(s0, Some(ctx_tag(25.0))).is_ok());
        assert!(ws.activate_session(w, s0).is_ok());
        assert_eq!(
            ws.session(s0).unwrap().maximized,
            Some(a),
            "maximize survives all of it"
        );
    }

    /// `[a, [b, c]]` focused `c`.
    fn three_pane_workspace() -> (Workspace, SessionId, PaneId, PaneId, PaneId) {
        let (mut ws, s0, a, b) = two_pane_workspace();
        let c = ws
            .split_pane(s0, b, SplitDirection::Vertical, None)
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        (ws, s0, a, b, c)
    }

    #[test]
    fn close_maximized_pane_with_siblings_unmaximizes_and_reports_remaximize() {
        let (mut ws, s0, a, _b, _c) = three_pane_workspace();
        ws.maximize_pane(s0, a).unwrap();
        let summary = ws.close_pane(s0, a).expect("close z");
        assert_eq!(summary.relayout, vec![s0]);
        assert_eq!(summary.remaximize, vec![s0]);
        assert_eq!(ws.session(s0).unwrap().maximized, None);
        assert_eq!(ws.session(s0).unwrap().layout.pane_count(), 2);
    }

    #[test]
    fn close_hidden_pane_keeps_maximize_when_two_or_more_leaves_remain() {
        let (mut ws, s0, a, b, c) = three_pane_workspace();
        ws.maximize_pane(s0, a).unwrap();
        let summary = ws.close_pane(s0, b).expect("close hidden");
        assert_eq!(summary.relayout, vec![s0]);
        assert!(summary.remaximize.is_empty(), "maximize unchanged");
        let s = ws.session(s0).unwrap();
        assert_eq!(s.maximized, Some(a));
        assert_eq!(s.layout.focused(), a, "focus stays on z");
        assert_eq!(s.layout.leaves(), vec![a, c]);
    }

    #[test]
    fn close_last_hidden_pane_auto_unmaximizes() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        ws.maximize_pane(s0, a).unwrap();
        let summary = ws.close_pane(s0, b).expect("close the only hidden pane");
        assert_eq!(summary.relayout, vec![s0]);
        assert_eq!(summary.remaximize, vec![s0], "auto-unmaximize is reported");
        assert_eq!(ws.session(s0).unwrap().maximized, None);
        assert_eq!(ws.session(s0).unwrap().layout.leaves(), vec![a]);
    }

    #[test]
    fn close_maximized_last_leaf_removes_the_session_without_remaximize() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        force_sole_maximized(&mut ws, s0, a);
        let summary = ws.close_pane(s0, a).expect("close last leaf");
        assert_eq!(summary.removed_sessions, vec![s0]);
        assert_eq!(summary.removed_windows, vec![w]);
        assert!(
            summary.remaximize.is_empty(),
            "the session no longer exists"
        );
        assert!(ws.session(s0).is_none());
    }

    #[test]
    fn new_builds_one_window_one_session_one_pane_active() {
        let ws = Workspace::new(IdSource::counter());
        assert_eq!(ws.windows().len(), 1);
        let w = &ws.windows()[0];
        assert_eq!(w.sessions.len(), 1);
        assert_eq!(w.active, w.sessions[0]);
        let s = ws.session(w.sessions[0]).expect("session present");
        assert_eq!(s.layout.pane_count(), 1);
        assert_eq!(s.meta.custom_title, None);
    }

    #[test]
    fn new_window_appends_a_fresh_window_and_session() {
        let mut ws = Workspace::new(IdSource::counter());
        let summary = ws.new_window().expect("new window");
        assert_eq!(ws.windows().len(), 2);
        assert_eq!(summary.created_windows.len(), 1);
        assert_eq!(summary.created_sessions.len(), 1);
        let wid = summary.created_windows[0];
        let w = ws.window(wid).expect("created window present");
        assert_eq!(w.sessions, vec![summary.created_sessions[0]]);
        assert_eq!(w.active, summary.created_sessions[0]);
    }

    #[test]
    fn new_session_in_window_inserts_clamped_and_activates() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let summary = ws
            .new_session_in_window(w, 99, None)
            .expect("insert clamped to end");
        assert_eq!(summary.created_sessions.len(), 1);
        assert_eq!(summary.restrip, vec![w]);
        let new = summary.created_sessions[0];
        assert_eq!(ws.window(w).unwrap().sessions, vec![s0, new]);
        assert_eq!(ws.window(w).unwrap().active, new);
    }

    #[test]
    fn new_session_in_window_unknown_window_refused() {
        let mut ws = Workspace::new(IdSource::counter());
        let before = ws.session_ids().len();
        let fake = WindowId(uuid::Uuid::new_v4());
        let err = ws
            .new_session_in_window(fake, 0, None)
            .expect_err("unknown window");
        assert_eq!(err, OpError::UnknownWindow(fake));
        assert_eq!(
            ws.session_ids().len(),
            before,
            "no session created on refusal"
        );
    }

    #[test]
    fn split_creates_a_leaf_with_no_context_even_under_a_session_context() {
        let (mut ws, s0, a, _b) = two_pane_workspace();
        ws.set_session_context(s0, Some(ctx_tag(25.0))).unwrap();
        let (owner, n) = ws
            .split_pane(s0, a, SplitDirection::Vertical, None)
            .unwrap()
            .new_pane
            .unwrap();
        assert_eq!(owner, s0);
        let s = ws.session(s0).unwrap();
        assert_eq!(s.layout.find_leaf(n).unwrap().context, None);
        assert_eq!(
            s.layout.find_leaf(a).unwrap().context,
            None,
            "the pane it split from carries no colour of its own either"
        );
        let spec = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        assert_eq!(
            s.resolve_context(n),
            Some(crate::context::ResolvedContext::Session(&spec)),
            "falls under the session context through resolution"
        );
    }

    #[test]
    fn split_pane_blank_profile_inherits_parent_and_explicit_is_trimmed() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        ws.set_pane_profile(s0, a, Some("parent".to_string()))
            .unwrap();
        let n = ws
            .split_pane(s0, a, SplitDirection::Horizontal, Some("  ".to_string()))
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        assert_eq!(
            ws.session(s0)
                .unwrap()
                .layout
                .find_leaf(n)
                .unwrap()
                .profile
                .as_deref(),
            Some("parent")
        );
        let m = ws
            .split_pane(
                s0,
                n,
                SplitDirection::Horizontal,
                Some(" child ".to_string()),
            )
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        assert_eq!(
            ws.session(s0)
                .unwrap()
                .layout
                .find_leaf(m)
                .unwrap()
                .profile
                .as_deref(),
            Some("child")
        );
    }

    #[test]
    fn new_session_in_window_normalizes_the_initial_profile() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s1 = ws
            .new_session_in_window(w, 1, Some("  ".to_string()))
            .unwrap()
            .created_sessions[0];
        let s = ws.session(s1).unwrap();
        let leaf = s.layout.find_leaf(s.layout.focused()).unwrap();
        assert_eq!(leaf.profile, None, "blank → None");
        assert_eq!(leaf.context, None);
        assert_eq!(s.context, None);
        assert_eq!(s.maximized, None);
        let s2 = ws
            .new_session_in_window(w, 2, Some(" ops ".to_string()))
            .unwrap()
            .created_sessions[0];
        let s = ws.session(s2).unwrap();
        assert_eq!(
            s.layout
                .find_leaf(s.layout.focused())
                .unwrap()
                .profile
                .as_deref(),
            Some("ops")
        );
    }

    #[test]
    fn split_pane_adds_a_leaf_and_reports_new_pane() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let root = ws.session(s0).unwrap().layout.focused();
        let summary = ws
            .split_pane(s0, root, SplitDirection::Horizontal, None)
            .expect("split");
        let (owner, np) = summary.new_pane.expect("new pane reported");
        assert_eq!(owner, s0, "new_pane names the owning session");
        assert_eq!(summary.relayout, vec![s0]);
        assert_eq!(ws.session(s0).unwrap().layout.pane_count(), 2);
        assert!(ws.session(s0).unwrap().layout.leaves().contains(&np));
        assert_eq!(ws.session(s0).unwrap().layout.focused(), np);
    }

    #[test]
    fn split_pane_unknown_session_refused() {
        let mut ws = Workspace::new(IdSource::counter());
        let fake = SessionId(uuid::Uuid::new_v4());
        let err = ws
            .split_pane(
                fake,
                PaneId(uuid::Uuid::new_v4()),
                SplitDirection::Horizontal,
                None,
            )
            .expect_err("unknown session");
        assert_eq!(err, OpError::UnknownSession(fake));
    }

    #[test]
    fn split_pane_unknown_pane_refused() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let fake = PaneId(uuid::Uuid::new_v4());
        let err = ws
            .split_pane(s0, fake, SplitDirection::Horizontal, None)
            .expect_err("unknown pane");
        assert_eq!(err, OpError::UnknownPane(fake));
    }

    #[test]
    fn split_pane_refusal_leaves_the_allocator_untouched() {
        // A refused split must not advance the id allocator. `IdSource` is a
        // serialized field, so the whole-workspace serialization round-trips
        // identically only when nothing — allocator included — mutated.
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let before = serde_json::to_string(&ws).expect("serialize before");
        ws.split_pane(
            s0,
            PaneId(uuid::Uuid::new_v4()),
            SplitDirection::Horizontal,
            None,
        )
        .expect_err("unknown pane");
        let after = serde_json::to_string(&ws).expect("serialize after");
        assert_eq!(
            before, after,
            "a refused split must not mutate the workspace, allocator included"
        );
    }

    #[test]
    fn move_pane_within_repositions_and_follows_focus() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let b = ws
            .split_pane(s0, a, SplitDirection::Horizontal, None)
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        let summary = ws
            .move_pane_within(s0, a, b, DragQuadrant::Right)
            .expect("move");
        assert_eq!(summary.relayout, vec![s0]);
        assert_eq!(ws.session(s0).unwrap().layout.pane_count(), 2);
        assert_eq!(
            ws.session(s0).unwrap().layout.focused(),
            a,
            "focus follows the moved pane"
        );
    }

    #[test]
    fn move_pane_within_self_refused_no_mutation() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let _b = ws
            .split_pane(s0, a, SplitDirection::Horizontal, None)
            .unwrap();
        let root_before = ws.session(s0).unwrap().layout.root().clone();
        let err = ws
            .move_pane_within(s0, a, a, DragQuadrant::Right)
            .expect_err("self move");
        assert_eq!(err, OpError::SelfTarget);
        assert!(ws
            .session(s0)
            .unwrap()
            .layout
            .root()
            .structurally_eq(&root_before));
    }

    #[test]
    fn move_pane_within_unknown_target_refused() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let _b = ws
            .split_pane(s0, a, SplitDirection::Horizontal, None)
            .unwrap();
        let fake = PaneId(uuid::Uuid::new_v4());
        let err = ws
            .move_pane_within(s0, a, fake, DragQuadrant::Right)
            .expect_err("unknown target");
        assert_eq!(err, OpError::UnknownPane(fake));
    }

    fn sorted<T: Ord>(mut v: Vec<T>) -> Vec<T> {
        v.sort();
        v
    }

    #[test]
    fn pane_ids_reports_every_live_pane_across_sessions() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let p0 = ws.session(s0).unwrap().layout.focused();
        // s0 grows to two leaves; a second session contributes a third.
        let p1 = ws
            .split_pane(s0, p0, SplitDirection::Horizontal, None)
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        let s1 = ws
            .new_session_in_window(w, 1, None)
            .unwrap()
            .created_sessions[0];
        let p2 = ws.session(s1).unwrap().layout.focused();
        let ids = sorted(ws.pane_ids());
        assert_eq!(ids.len(), 3, "one entry per live leaf across every session");
        assert_eq!(
            ids,
            sorted(vec![p0, p1, p2]),
            "exactly the live pane ids — none dropped, none invented"
        );
    }

    #[test]
    fn move_pane_within_succeeds_on_a_three_pane_session() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let b = ws
            .split_pane(s0, a, SplitDirection::Horizontal, None)
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        let c = ws
            .split_pane(s0, b, SplitDirection::Vertical, None)
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        assert_eq!(ws.session(s0).unwrap().layout.pane_count(), 3);
        let before = sorted(ws.pane_ids());
        // A valid multi-pane move must be accepted: the `pane_count() < 2` guard
        // can never fire once source and target are distinct existing leaves, so
        // a flipped comparison would wrongly refuse this three-pane move.
        let summary = ws
            .move_pane_within(s0, a, c, DragQuadrant::Bottom)
            .expect("a distinct move in a three-pane session must succeed");
        assert_eq!(summary.relayout, vec![s0]);
        assert_eq!(ws.session(s0).unwrap().layout.pane_count(), 3);
        assert_eq!(
            ws.session(s0).unwrap().layout.focused(),
            a,
            "focus follows the moved pane"
        );
        assert_eq!(
            sorted(ws.pane_ids()),
            before,
            "the move conserves every pane id"
        );
    }

    #[test]
    fn graft_merges_source_into_target_and_removes_source() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let s1 = ws
            .new_session_in_window(w, 1, None)
            .unwrap()
            .created_sessions[0];
        let s1_pane = ws.session(s1).unwrap().layout.focused();
        let target_pane = ws.session(s0).unwrap().layout.focused();
        let before = sorted(ws.pane_ids());

        let summary = ws
            .graft_session_into_pane(s1, s0, target_pane, DragQuadrant::Right)
            .expect("graft");
        assert_eq!(summary.removed_sessions, vec![s1]);
        assert_eq!(summary.relayout, vec![s0]);
        assert_eq!(summary.restrip, vec![w], "window kept because s0 remains");
        assert!(summary.removed_windows.is_empty());
        assert!(ws.session(s1).is_none(), "source session removed");
        assert!(ws.session(s0).unwrap().layout.leaves().contains(&s1_pane));
        assert_eq!(ws.window(w).unwrap().sessions, vec![s0]);
        assert_eq!(
            ws.window(w).unwrap().active,
            s0,
            "active reassigned after s1 left"
        );
        assert_eq!(
            sorted(ws.pane_ids()),
            before,
            "pane ids conserved across the move"
        );
    }

    #[test]
    fn graft_emptying_source_window_removes_it() {
        let mut ws = Workspace::new(IdSource::counter());
        // Window A holds only s0; window B holds only s1.
        let s0 = ws.windows()[0].sessions[0];
        let wb = ws.new_window().unwrap();
        let s1 = wb.created_sessions[0];
        let win_b = wb.created_windows[0];
        let target = ws.session(s0).unwrap().layout.focused();

        let summary = ws
            .graft_session_into_pane(s1, s0, target, DragQuadrant::Left)
            .expect("graft");
        assert_eq!(summary.removed_sessions, vec![s1]);
        assert_eq!(summary.removed_windows, vec![win_b]);
        assert!(ws.window(win_b).is_none());
    }

    #[test]
    fn graft_into_self_refused_no_mutation() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let pane = ws.session(s0).unwrap().layout.focused();
        let root_before = ws.session(s0).unwrap().layout.root().clone();
        let err = ws
            .graft_session_into_pane(s0, s0, pane, DragQuadrant::Left)
            .expect_err("self graft");
        assert_eq!(err, OpError::SelfTarget);
        assert!(ws
            .session(s0)
            .unwrap()
            .layout
            .root()
            .structurally_eq(&root_before));
        assert_eq!(ws.session_ids().len(), 1);
    }

    #[test]
    fn graft_missing_target_pane_refused() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let s1 = ws
            .new_session_in_window(w, 1, None)
            .unwrap()
            .created_sessions[0];
        let fake = PaneId(uuid::Uuid::new_v4());
        let err = ws
            .graft_session_into_pane(s1, s0, fake, DragQuadrant::Right)
            .expect_err("missing pane");
        assert_eq!(err, OpError::UnknownPane(fake));
        assert!(ws.session(s1).is_some(), "no mutation on refusal");
        assert_eq!(ws.session_ids().len(), 2);
    }

    /// Two sessions in one window: `s0 = [a, b]`, `s1 = [c]`.
    fn two_session_workspace() -> (
        Workspace,
        WindowId,
        SessionId,
        SessionId,
        PaneId,
        PaneId,
        PaneId,
    ) {
        let (mut ws, s0, a, b) = two_pane_workspace();
        let w = ws.windows()[0].id;
        let s1 = ws
            .new_session_in_window(w, 1, None)
            .unwrap()
            .created_sessions[0];
        let c = ws.session(s1).unwrap().layout.focused();
        (ws, w, s0, s1, a, b, c)
    }

    #[test]
    fn graft_pushes_source_context_down_into_unset_leaves_only() {
        let (mut ws, _w, s0, s1, a, b, c) = two_session_workspace();
        ws.set_session_context(s0, Some(ctx_tag(25.0))).unwrap();
        ws.set_pane_context(s0, b, Some(ctx_tag(145.0))).unwrap();
        ws.set_session_context(s1, Some(ctx_tag(205.0))).unwrap();
        let summary = ws
            .graft_session_into_pane(s0, s1, c, DragQuadrant::Right)
            .expect("graft");
        assert_eq!(summary.removed_sessions, vec![s0]);
        assert_eq!(summary.relayout, vec![s1]);
        let t = ws.session(s1).unwrap();
        // The source dissolved its colour onto its own leaves before the merge,
        // and the arrivals then disagreed with the target's colour, which
        // dissolved in turn onto the leaf that was inheriting it. Every pane
        // still shows what it showed; only the storage moved.
        assert_eq!(
            t.layout.find_leaf(a).unwrap().context,
            Some(ctx_tag(25.0)),
            "pushed down"
        );
        assert_eq!(
            t.layout.find_leaf(b).unwrap().context,
            Some(ctx_tag(145.0)),
            "own kept"
        );
        assert_eq!(
            t.layout.find_leaf(c).unwrap().context,
            Some(ctx_tag(205.0)),
            "the target leaf keeps showing its session's colour, now its own"
        );
        assert_eq!(
            t.context, None,
            "the target session can no longer claim one colour for all three"
        );
        let spec_a = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        assert_eq!(
            t.resolve_context(a),
            Some(crate::context::ResolvedContext::Pane(&spec_a)),
            "arrives at pane scope in the target"
        );
    }

    #[test]
    fn graft_from_a_contextless_source_pushes_nothing() {
        let (mut ws, _w, s0, s1, a, _b, c) = two_session_workspace();
        ws.set_session_context(s1, Some(ctx_tag(205.0))).unwrap();
        ws.graft_session_into_pane(s0, s1, c, DragQuadrant::Left)
            .unwrap();
        let t = ws.session(s1).unwrap();
        assert_eq!(t.layout.find_leaf(a).unwrap().context, None);
        let spec = ContextColorSpec::Harmonized {
            hue: 205.0,
            chroma: 48.0,
        };
        assert_eq!(
            t.resolve_context(a),
            Some(crate::context::ResolvedContext::Session(&spec)),
            "an Unset leaf may gain the target's session colour"
        );
    }

    #[test]
    fn graft_onto_a_maximized_target_is_refused_before_any_mutation() {
        let (mut ws, _w, s0, s1, _a, _b, c) = two_session_workspace();
        force_sole_maximized(&mut ws, s1, c);
        let before = ws.clone();
        assert_eq!(
            ws.graft_session_into_pane(s0, s1, c, DragQuadrant::Right),
            Err(OpError::Maximized(s1))
        );
        assert!(ws.structurally_eq(&before));
        assert!(ws.session(s0).is_some(), "no stray removal");
    }

    #[test]
    fn graft_from_a_maximized_source_is_allowed_and_discards_its_maximize() {
        let (mut ws, _w, s0, s1, a, b, c) = two_session_workspace();
        ws.maximize_pane(s0, a).unwrap();
        let summary = ws
            .graft_session_into_pane(s0, s1, c, DragQuadrant::Right)
            .expect("maximized source dissolves");
        assert!(summary.remaximize.is_empty());
        let t = ws.session(s1).unwrap();
        assert_eq!(t.maximized, None);
        assert_eq!(sorted(t.layout.leaves()), sorted(vec![a, b, c]));
    }

    #[test]
    fn graft_conserves_profiles_of_every_moved_leaf() {
        let (mut ws, _w, s0, s1, a, b, c) = two_session_workspace();
        ws.set_pane_profile(s0, a, Some("dev".to_string())).unwrap();
        ws.set_pane_profile(s0, b, Some("ops".to_string())).unwrap();
        ws.graft_session_into_pane(s0, s1, c, DragQuadrant::Top)
            .unwrap();
        let t = ws.session(s1).unwrap();
        assert_eq!(
            t.layout.find_leaf(a).unwrap().profile.as_deref(),
            Some("dev")
        );
        assert_eq!(
            t.layout.find_leaf(b).unwrap().profile.as_deref(),
            Some("ops")
        );
    }

    #[test]
    fn tear_off_pane_creates_new_session_keeping_the_pane_id() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let root = ws.session(s0).unwrap().layout.focused();
        let new_pane = ws
            .split_pane(s0, root, SplitDirection::Horizontal, None)
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        let before = sorted(ws.pane_ids());

        let summary = ws
            .tear_off_pane_to_new_session(s0, new_pane, w, 1)
            .expect("tear off");
        let ns = summary.created_sessions[0];
        assert_eq!(summary.relayout, vec![s0]);
        assert_eq!(summary.restrip, vec![w]);
        assert_eq!(ws.session(ns).unwrap().layout.leaves(), vec![new_pane]);
        assert!(!ws.session(s0).unwrap().layout.leaves().contains(&new_pane));
        assert_eq!(ws.window(w).unwrap().sessions, vec![s0, ns]);
        assert_eq!(ws.window(w).unwrap().active, ns);
        assert_eq!(sorted(ws.pane_ids()), before, "pane id conserved");
    }

    #[test]
    fn tear_off_pane_conserves_the_leaf_attributes_and_its_colour_becomes_the_sessions() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        let w = ws.windows()[0].id;
        ws.set_session_context(s0, Some(ctx_tag(25.0))).unwrap();
        ws.set_pane_profile(s0, b, Some("dev".to_string())).unwrap();
        ws.set_pane_context(s0, b, Some(ctx_tag(145.0))).unwrap();
        let ns = ws
            .tear_off_pane_to_new_session(s0, b, w, 1)
            .expect("tear off")
            .created_sessions[0];
        let n = ws.session(ns).unwrap();
        assert_eq!(n.maximized, None);
        let leaf = n.layout.find_leaf(b).unwrap();
        assert_eq!(leaf.profile.as_deref(), Some("dev"));
        // The colour travels with the pane, and in a session of one pane that
        // is the session's colour — which is what makes a later split inherit
        // it. Nothing on screen changes.
        assert_eq!(n.context, Some(ctx_tag(145.0)), "own colour travels");
        assert_eq!(leaf.context, None, "and is held once, by the session");
        assert_eq!(ws.session(s0).unwrap().layout.leaves(), vec![a]);
        assert_eq!(
            ws.session(s0).unwrap().context,
            Some(ctx_tag(25.0)),
            "the pane left behind still shows the colour it was showing"
        );
    }

    #[test]
    fn tear_off_pane_without_own_context_leaves_the_session_context_behind() {
        let (mut ws, s0, _a, b) = two_pane_workspace();
        let w = ws.windows()[0].id;
        ws.set_session_context(s0, Some(ctx_tag(25.0))).unwrap();
        let ns = ws
            .tear_off_pane_to_new_session(s0, b, w, 1)
            .unwrap()
            .created_sessions[0];
        let n = ws.session(ns).unwrap();
        assert_eq!(n.layout.find_leaf(b).unwrap().context, None);
        assert_eq!(
            n.resolve_context(b),
            Some(crate::context::ResolvedContext::Unset)
        );
    }

    #[test]
    fn tear_off_maximized_pane_unmaximizes_source_and_reports_remaximize() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        let w = ws.windows()[0].id;
        ws.maximize_pane(s0, b).unwrap();
        let summary = ws
            .tear_off_pane_to_new_session(s0, b, w, 1)
            .expect("tear off z");
        assert_eq!(summary.relayout, vec![s0]);
        assert_eq!(summary.remaximize, vec![s0]);
        assert_eq!(summary.restrip, vec![w]);
        assert_eq!(ws.session(s0).unwrap().maximized, None);
        assert_eq!(ws.session(s0).unwrap().layout.focused(), a);
        let ns = summary.created_sessions[0];
        assert_eq!(
            ws.session(ns).unwrap().maximized,
            None,
            "new session un-maximized"
        );
    }

    #[test]
    fn tear_off_hidden_pane_is_refused_while_maximized() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        let w = ws.windows()[0].id;
        ws.maximize_pane(s0, a).unwrap();
        let before = ws.clone();
        assert_eq!(
            ws.tear_off_pane_to_new_session(s0, b, w, 1),
            Err(OpError::Maximized(s0))
        );
        assert!(ws.structurally_eq(&before));
        assert_eq!(
            serde_json::to_string(&ws.ids).unwrap(),
            serde_json::to_string(&before.ids).unwrap()
        );
        let fake_w = WindowId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.tear_off_pane_to_new_session(s0, b, fake_w, 1),
            Err(OpError::UnknownWindow(fake_w)),
            "id checks precede Maximized"
        );
    }

    #[test]
    fn tear_off_only_pane_refused() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let pane = ws.session(s0).unwrap().layout.focused();
        let err = ws
            .tear_off_pane_to_new_session(s0, pane, w, 0)
            .expect_err("lone pane");
        assert_eq!(err, OpError::NoOp);
        assert_eq!(ws.session_ids().len(), 1);
    }

    #[test]
    fn tear_off_pane_to_new_window_creates_window_and_session_with_the_leaf() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        let w0 = ws.windows()[0].id;
        ws.set_pane_profile(s0, b, Some("dev".to_string())).unwrap();
        ws.set_pane_context(s0, b, Some(ctx_tag(145.0))).unwrap();
        let before = sorted(ws.pane_ids());
        let summary = ws.tear_off_pane_to_new_window(s0, b).expect("tear off");
        assert_eq!(summary.created_windows.len(), 1);
        assert_eq!(summary.created_sessions.len(), 1);
        assert_eq!(summary.relayout, vec![s0]);
        assert!(
            summary.restrip.is_empty(),
            "the created window is copied whole"
        );
        assert!(summary.remaximize.is_empty());
        let (nw, ns) = (summary.created_windows[0], summary.created_sessions[0]);
        assert_eq!(ws.window(nw).unwrap().sessions, vec![ns]);
        assert_eq!(ws.window(nw).unwrap().active, ns);
        assert_eq!(ws.window(w0).unwrap().sessions, vec![s0]);
        let n = ws.session(ns).unwrap();
        assert_eq!(n.maximized, None);
        assert_eq!(n.layout.leaves(), vec![b]);
        assert_eq!(
            n.layout.find_leaf(b).unwrap().profile.as_deref(),
            Some("dev")
        );
        assert_eq!(
            n.context,
            Some(ctx_tag(145.0)),
            "the lone pane's colour is the new session's colour"
        );
        assert_eq!(n.layout.find_leaf(b).unwrap().context, None);
        assert_eq!(ws.session(s0).unwrap().layout.leaves(), vec![a]);
        assert_eq!(sorted(ws.pane_ids()), before, "pane ids conserved");
    }

    #[test]
    fn tear_off_pane_to_new_window_sole_leaf_is_noop() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let before = ws.clone();
        assert_eq!(ws.tear_off_pane_to_new_window(s0, a), Err(OpError::NoOp));
        assert!(ws.structurally_eq(&before));
        assert_eq!(ws.windows().len(), 1);
    }

    #[test]
    fn tear_off_pane_to_new_window_maximize_rules() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        ws.maximize_pane(s0, a).unwrap();
        let before = ws.clone();
        assert_eq!(
            ws.tear_off_pane_to_new_window(s0, b),
            Err(OpError::Maximized(s0))
        );
        assert!(ws.structurally_eq(&before));
        let summary = ws.tear_off_pane_to_new_window(s0, a).expect("z may leave");
        assert_eq!(summary.remaximize, vec![s0]);
        assert_eq!(ws.session(s0).unwrap().maximized, None);
        let ns = summary.created_sessions[0];
        assert_eq!(ws.session(ns).unwrap().maximized, None);
        let fake = PaneId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.tear_off_pane_to_new_window(s0, fake),
            Err(OpError::UnknownPane(fake))
        );
        let fake_sid = SessionId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.tear_off_pane_to_new_window(fake_sid, a),
            Err(OpError::UnknownSession(fake_sid))
        );
    }

    #[test]
    fn move_pane_to_session_moves_the_leaf_and_focuses_it_in_the_target() {
        let (mut ws, _w, s0, s1, a, b, c) = two_session_workspace();
        ws.set_pane_profile(s0, b, Some("dev".to_string())).unwrap();
        ws.set_session_context(s0, Some(ctx_tag(25.0))).unwrap();
        ws.set_pane_context(s0, b, Some(ctx_tag(145.0))).unwrap();
        let before = sorted(ws.pane_ids());
        let summary = ws
            .move_pane_to_session(s0, b, s1, c, DragQuadrant::Right)
            .expect("move");
        assert_eq!(sorted(summary.relayout.clone()), sorted(vec![s0, s1]));
        assert!(summary.removed_sessions.is_empty() && summary.remaximize.is_empty());
        assert_eq!(ws.session(s0).unwrap().layout.leaves(), vec![a]);
        let t = ws.session(s1).unwrap();
        assert_eq!(t.layout.leaves(), vec![c, b]);
        assert_eq!(t.layout.focused(), b);
        let leaf = t.layout.find_leaf(b).unwrap();
        assert_eq!(leaf.profile.as_deref(), Some("dev"));
        assert_eq!(leaf.context, Some(ctx_tag(145.0)), "own context conserved");
        assert_eq!(
            ws.session(s0).unwrap().context,
            Some(ctx_tag(25.0)),
            "the pane left behind still shows the colour it was showing"
        );
        assert_eq!(sorted(ws.pane_ids()), before);
    }

    #[test]
    fn move_pane_to_session_precondition_order_and_non_mutation() {
        let (mut ws, _w, s0, s1, a, b, c) = two_session_workspace();
        let before = ws.clone();
        let fake_s = SessionId(uuid::Uuid::new_v4());
        let fake_p = PaneId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.move_pane_to_session(fake_s, a, s1, c, DragQuadrant::Right),
            Err(OpError::UnknownSession(fake_s))
        );
        assert_eq!(
            ws.move_pane_to_session(s0, a, fake_s, c, DragQuadrant::Right),
            Err(OpError::UnknownSession(fake_s))
        );
        assert_eq!(
            ws.move_pane_to_session(s0, a, s0, b, DragQuadrant::Right),
            Err(OpError::SelfTarget)
        );
        assert_eq!(
            ws.move_pane_to_session(s0, fake_p, s1, c, DragQuadrant::Right),
            Err(OpError::UnknownPane(fake_p))
        );
        assert_eq!(
            ws.move_pane_to_session(s0, a, s1, fake_p, DragQuadrant::Right),
            Err(OpError::UnknownPane(fake_p))
        );
        assert_eq!(
            ws.move_pane_to_session(s0, a, s1, a, DragQuadrant::Right),
            Err(OpError::UnknownPane(a)),
            "target pane must be a leaf of the target session"
        );
        assert!(ws.structurally_eq(&before));
    }

    #[test]
    fn move_pane_to_session_maximize_rules() {
        let (mut ws, _w, s0, s1, a, b, c) = two_session_workspace();
        force_sole_maximized(&mut ws, s1, c);
        let before = ws.clone();
        assert_eq!(
            ws.move_pane_to_session(s0, a, s1, c, DragQuadrant::Right),
            Err(OpError::Maximized(s1)),
            "maximized target"
        );
        assert!(ws.structurally_eq(&before));
        ws.unmaximize(s1).unwrap();
        ws.maximize_pane(s0, a).unwrap();
        let before = ws.clone();
        assert_eq!(
            ws.move_pane_to_session(s0, b, s1, c, DragQuadrant::Right),
            Err(OpError::Maximized(s0)),
            "hidden pane may not leave"
        );
        assert!(ws.structurally_eq(&before));
        let summary = ws
            .move_pane_to_session(s0, a, s1, c, DragQuadrant::Right)
            .expect("the maximized pane may leave");
        assert_eq!(summary.remaximize, vec![s0]);
        assert_eq!(ws.session(s0).unwrap().maximized, None);
        assert_eq!(ws.session(s0).unwrap().layout.leaves(), vec![b]);
        assert_eq!(ws.session(s1).unwrap().maximized, None);
    }

    #[test]
    fn move_sole_pane_to_session_dissolves_source_with_push_down() {
        let (mut ws, w, s0, s1, a, b, c) = two_session_workspace();
        ws.set_session_context(s1, Some(ctx_tag(25.0))).unwrap();
        ws.set_session_context(s0, Some(ctx_tag(205.0))).unwrap();
        // s1 = [c] is the sole-leaf source; move c into s0 next to a.
        let summary = ws
            .move_pane_to_session(s1, c, s0, a, DragQuadrant::Left)
            .expect("dissolving move is allowed");
        assert_eq!(summary.removed_sessions, vec![s1]);
        assert_eq!(
            summary.relayout,
            vec![s0],
            "no relayout for a removed session"
        );
        assert_eq!(summary.restrip, vec![w], "window survives with s0");
        assert!(summary.removed_windows.is_empty() && summary.remaximize.is_empty());
        assert!(ws.session(s1).is_none());
        assert_eq!(ws.window(w).unwrap().sessions, vec![s0]);
        assert_eq!(ws.window(w).unwrap().active, s0);
        let t = ws.session(s0).unwrap();
        assert_eq!(t.layout.leaves(), vec![c, a, b]);
        assert_eq!(t.layout.focused(), c);
        assert_eq!(
            t.layout.find_leaf(c).unwrap().context,
            Some(ctx_tag(25.0)),
            "pushed down"
        );
        let spec = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        assert_eq!(
            t.resolve_context(c),
            Some(crate::context::ResolvedContext::Pane(&spec)),
            "effective colour before == effective colour after"
        );
    }

    #[test]
    fn move_sole_pane_keeps_its_own_context_over_the_dissolved_session_one() {
        let (mut ws, _w, s0, s1, a, _b, c) = two_session_workspace();
        ws.set_session_context(s1, Some(ctx_tag(25.0))).unwrap();
        ws.set_pane_context(s1, c, Some(ctx_tag(145.0))).unwrap();
        ws.move_pane_to_session(s1, c, s0, a, DragQuadrant::Top)
            .unwrap();
        assert_eq!(
            ws.session(s0).unwrap().layout.find_leaf(c).unwrap().context,
            Some(ctx_tag(145.0))
        );
    }

    #[test]
    fn move_sole_pane_from_a_lone_window_removes_that_window() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let created = ws.new_window().unwrap();
        let (w1, s1) = (created.created_windows[0], created.created_sessions[0]);
        let c = ws.session(s1).unwrap().layout.focused();
        force_sole_maximized(&mut ws, s1, c);
        let summary = ws
            .move_pane_to_session(s1, c, s0, a, DragQuadrant::Bottom)
            .expect("maximized sole leaf may leave; source dissolves");
        assert_eq!(summary.removed_sessions, vec![s1]);
        assert_eq!(summary.removed_windows, vec![w1]);
        assert!(summary.remaximize.is_empty(), "the source no longer exists");
        assert!(ws.window(w1).is_none());
        assert_eq!(ws.session(s0).unwrap().maximized, None);
        assert_eq!(ws.windows().len(), 1);
    }

    #[test]
    fn move_session_same_window_reorders() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let s1 = ws
            .new_session_in_window(w, 1, None)
            .unwrap()
            .created_sessions[0];
        // s1 is active after insert; reordering s0 must not steal focus.
        assert_eq!(ws.window(w).unwrap().active, s1);
        let summary = ws.move_session_to_window(s0, w, 1).expect("reorder");
        assert_eq!(summary.restrip, vec![w]);
        assert!(summary.removed_windows.is_empty());
        assert_eq!(ws.window(w).unwrap().sessions, vec![s1, s0]);
        assert_eq!(
            ws.window(w).unwrap().active,
            s1,
            "a same-window reorder must not change the active tab"
        );
    }

    #[test]
    fn move_session_same_window_noop_refused() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let _s1 = ws.new_session_in_window(w, 1, None).unwrap();
        let err = ws
            .move_session_to_window(s0, w, 0)
            .expect_err("clamped to current position");
        assert_eq!(err, OpError::NoOp);
    }

    #[test]
    fn move_session_cross_window_moves_and_reassigns() {
        let mut ws = Workspace::new(IdSource::counter());
        let w0 = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let s1 = ws
            .new_session_in_window(w0, 1, None)
            .unwrap()
            .created_sessions[0];
        let created = ws.new_window().unwrap();
        let w1 = created.created_windows[0];
        let s2 = created.created_sessions[0];
        let summary = ws.move_session_to_window(s1, w1, 0).expect("cross move");
        assert!(summary.restrip.contains(&w0));
        assert!(summary.restrip.contains(&w1));
        assert_eq!(ws.window(w0).unwrap().sessions, vec![s0]);
        assert_eq!(
            ws.window(w0).unwrap().active,
            s0,
            "active reassigned after s1 left"
        );
        assert_eq!(ws.window(w1).unwrap().sessions, vec![s1, s2]);
        assert_eq!(
            ws.window(w1).unwrap().active,
            s1,
            "arriving session is active"
        );
    }

    #[test]
    fn move_lone_session_cross_window_removes_source_window() {
        let mut ws = Workspace::new(IdSource::counter());
        let w0 = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let w1 = ws.new_window().unwrap().created_windows[0];
        let summary = ws.move_session_to_window(s0, w1, 0).expect("move lone");
        assert_eq!(summary.removed_windows, vec![w0]);
        assert!(ws.window(w0).is_none());
        assert!(ws.window(w1).unwrap().sessions.contains(&s0));
    }

    #[test]
    fn tear_off_session_creates_new_window() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let s1 = ws
            .new_session_in_window(w, 1, None)
            .unwrap()
            .created_sessions[0];
        let summary = ws
            .tear_off_session_to_new_window(s1)
            .expect("tear off session");
        let nw = summary.created_windows[0];
        assert_eq!(summary.restrip, vec![w]);
        assert_eq!(ws.window(nw).unwrap().sessions, vec![s1]);
        assert_eq!(ws.window(nw).unwrap().active, s1);
        assert_eq!(ws.window(w).unwrap().sessions, vec![s0]);
        assert_eq!(ws.window(w).unwrap().active, s0);
    }

    #[test]
    fn tear_off_lone_session_refused() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let err = ws
            .tear_off_session_to_new_window(s0)
            .expect_err("already its own window");
        assert_eq!(err, OpError::NoOp);
        assert_eq!(ws.windows().len(), 1);
    }

    #[test]
    fn session_attributes_conserved_over_session_moves() {
        let (mut ws, s0, a, _b) = two_pane_workspace();
        let w0 = ws.windows()[0].id;
        // `new_window` seeds `w1` with its own initial session `sn`.
        let created = ws.new_window().unwrap();
        let (w1, sn) = (created.created_windows[0], created.created_sessions[0]);
        ws.set_session_context(s0, Some(ctx_tag(25.0))).unwrap();
        ws.set_pane_profile(s0, a, Some("dev".to_string())).unwrap();
        ws.maximize_pane(s0, a).unwrap();
        ws.set_custom_title(s0, Some("t".to_string())).unwrap();
        let before = ws.session(s0).unwrap().clone();

        let summary = ws
            .move_session_to_window(s0, w1, 0)
            .expect("cross-window move");
        assert!(
            summary.relayout.is_empty()
                && summary.remaximize.is_empty()
                && summary.recontext.is_empty()
        );
        assert_eq!(summary.removed_windows, vec![w0], "lone session emptied w0");
        let after = ws.session(s0).unwrap();
        assert!(after.layout.structurally_eq(&before.layout));
        assert_eq!(after.meta, before.meta);
        assert_eq!(after.context, before.context);
        assert_eq!(after.maximized, before.maximized);

        let s1 = ws
            .new_session_in_window(w1, 0, None)
            .unwrap()
            .created_sessions[0];
        let summary = ws.tear_off_session_to_new_window(s0).expect("tear off");
        assert!(summary.relayout.is_empty() && summary.remaximize.is_empty());
        let after = ws.session(s0).unwrap();
        assert!(after.layout.structurally_eq(&before.layout));
        assert_eq!(after.maximized, Some(a));
        assert_eq!(after.context, Some(ctx_tag(25.0)));
        assert_eq!(ws.window(w1).unwrap().sessions, vec![s1, sn]);
    }

    #[test]
    fn close_pane_collapses_the_split() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let root = ws.session(s0).unwrap().layout.focused();
        let p2 = ws
            .split_pane(s0, root, SplitDirection::Vertical, None)
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        let summary = ws.close_pane(s0, p2).expect("close");
        assert_eq!(summary.relayout, vec![s0]);
        assert!(summary.removed_sessions.is_empty());
        assert_eq!(ws.session(s0).unwrap().layout.pane_count(), 1);
    }

    #[test]
    fn close_last_pane_removes_session_and_window_to_empty_workspace() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let pane = ws.session(s0).unwrap().layout.focused();
        let summary = ws.close_pane(s0, pane).expect("close last leaf");
        assert_eq!(summary.removed_sessions, vec![s0]);
        assert_eq!(summary.removed_windows, vec![w]);
        assert!(ws.session(s0).is_none());
        assert!(
            ws.windows().is_empty(),
            "zero windows is the valid quit state"
        );
    }

    #[test]
    fn close_session_reassigns_when_siblings_remain() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let s1 = ws
            .new_session_in_window(w, 1, None)
            .unwrap()
            .created_sessions[0];
        let summary = ws.close_session(s1).expect("close");
        assert_eq!(summary.removed_sessions, vec![s1]);
        assert_eq!(summary.restrip, vec![w]);
        assert!(summary.removed_windows.is_empty());
        assert_eq!(ws.window(w).unwrap().sessions, vec![s0]);
        assert_eq!(ws.window(w).unwrap().active, s0);
    }

    #[test]
    fn close_window_cascades_its_sessions() {
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let s1 = ws
            .new_session_in_window(w, 1, None)
            .unwrap()
            .created_sessions[0];
        let summary = ws.close_window(w).expect("close window");
        assert_eq!(summary.removed_windows, vec![w]);
        assert!(summary.removed_sessions.contains(&s0));
        assert!(summary.removed_sessions.contains(&s1));
        assert!(ws.windows().is_empty());
        assert!(ws.session_ids().is_empty());
    }

    #[test]
    fn close_pane_unknown_refused() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let fake = PaneId(uuid::Uuid::new_v4());
        let err = ws.close_pane(s0, fake).expect_err("unknown pane");
        assert_eq!(err, OpError::UnknownPane(fake));
    }

    #[test]
    fn set_custom_title_sets_override_and_reports_retitle() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let summary = ws
            .set_custom_title(s0, Some("Build".to_string()))
            .expect("retitle");
        assert_eq!(summary.retitle, vec![s0]);
        assert_eq!(
            ws.session(s0).unwrap().meta.custom_title,
            Some("Build".to_string())
        );
    }

    #[test]
    fn set_custom_title_blank_normalizes_to_none() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        ws.set_custom_title(s0, Some("x".to_string())).unwrap();
        ws.set_custom_title(s0, Some("   ".to_string())).unwrap();
        assert_eq!(ws.session(s0).unwrap().meta.custom_title, None);
    }

    #[test]
    fn set_custom_title_unknown_session_refused() {
        let mut ws = Workspace::new(IdSource::counter());
        let fake = SessionId(uuid::Uuid::new_v4());
        let err = ws
            .set_custom_title(fake, Some("x".to_string()))
            .expect_err("unknown");
        assert_eq!(err, OpError::UnknownSession(fake));
    }

    #[test]
    fn workspace_structurally_eq_reflexive_and_sensitive() {
        let mut base = Workspace::new(IdSource::counter());
        let w = base.windows[0].id;
        base.new_session_in_window(w, 1, None).expect("second tab");
        assert!(base.structurally_eq(&base));

        let mut a = base.clone();
        a.windows[0].active = base.windows[0].sessions[0];
        assert!(!base.structurally_eq(&a), "active change detected");

        let mut b = base.clone();
        b.windows[0].sessions.swap(0, 1);
        assert!(!base.structurally_eq(&b), "tab-order change detected");

        let mut c = base.clone();
        c.new_window().expect("extra window");
        assert!(!base.structurally_eq(&c), "window-count change detected");

        let mut d = base.clone();
        let sid = d.windows[0].sessions[0];
        let pane = d.session(sid).unwrap().layout.focused();
        d.split_pane(sid, pane, SplitDirection::Horizontal, None)
            .expect("split");
        assert!(!base.structurally_eq(&d), "layout change detected");

        let mut e = base.clone();
        let sid = e.windows[0].sessions[0];
        e.set_custom_title(sid, Some("x".to_string()))
            .expect("retitle");
        assert!(!base.structurally_eq(&e), "metadata change detected");

        let mut f = base.clone();
        let sid = f.windows[0].sessions[0];
        let pane = f.session(sid).unwrap().layout.focused();
        f.sessions.get_mut(&sid).unwrap().maximized = Some(pane);
        assert!(!base.structurally_eq(&f), "maximized change detected");

        let mut g = base.clone();
        let sid = g.windows[0].sessions[0];
        let pane = g.session(sid).unwrap().layout.focused();
        g.sessions
            .get_mut(&sid)
            .unwrap()
            .layout
            .set_context(pane, Some(ctx_tag(25.0)));
        assert!(!base.structurally_eq(&g), "leaf context change detected");
    }

    #[test]
    fn workspace_serde_roundtrip_is_structurally_equal() {
        let (mut ws, s0, a, b) = two_pane_workspace();
        let w = ws.windows()[0].id;
        let s1 = ws
            .new_session_in_window(w, 1, Some("ops".to_string()))
            .unwrap()
            .created_sessions[0];
        ws.set_session_context(s0, Some(ctx_tag(25.0))).unwrap();
        ws.set_pane_context(s0, b, Some(ctx_tag(145.0))).unwrap();
        ws.set_pane_profile(s0, a, Some("dev".to_string())).unwrap();
        ws.maximize_pane(s0, b).unwrap();
        ws.activate_session(w, s0).unwrap();
        ws.set_custom_title(s1, Some("t".to_string())).unwrap();
        let json = serde_json::to_string(&ws).expect("serialize");
        let back: Workspace = serde_json::from_str(&json).expect("deserialize");
        assert!(
            ws.structurally_eq(&back),
            "serde must preserve structure, maximize and contexts"
        );
        assert_eq!(back.session(s0).unwrap().maximized, Some(b));
        assert_eq!(
            back.session(s0)
                .unwrap()
                .layout
                .find_leaf(b)
                .unwrap()
                .context,
            Some(ctx_tag(145.0))
        );
        assert_eq!(back.window(w).unwrap().active, s0);
    }

    #[test]
    fn set_session_context_assigns_and_clears() {
        let mut ws = Workspace::new(IdSource::counter());
        let sid = ws.windows()[0].active;
        let summary = ws
            .set_session_context(sid, Some(ctx_tag(25.0)))
            .expect("set");
        assert_eq!(summary.recontext, vec![sid]);
        assert_eq!(ws.session(sid).unwrap().context, Some(ctx_tag(25.0)));
        let summary = ws.set_session_context(sid, None).expect("clear");
        assert_eq!(summary.recontext, vec![sid]);
        assert!(ws.session(sid).unwrap().context.is_none());
    }

    #[test]
    fn session_absorbs_pane_context_unit() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let b = ws
            .split_pane(s0, a, SplitDirection::Horizontal, None)
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        ws.set_pane_context(s0, a, Some(ctx_tag(145.0))).unwrap();
        ws.set_pane_context(s0, b, Some(ctx_tag(205.0))).unwrap();
        let summary = ws
            .set_session_context(s0, Some(ctx_tag(25.0)))
            .expect("absorb");
        assert_eq!(summary.recontext, vec![s0]);
        assert!(
            summary.recontext_panes.is_empty(),
            "recontext covers the leaves"
        );
        let s = ws.session(s0).unwrap();
        assert!(s.layout.leaf_refs().iter().all(|l| l.context.is_none()));
        assert!(s
            .context_view()
            .panes
            .iter()
            .all(|(_, r)| matches!(r, crate::context::ResolvedContext::Session(_))));
    }

    #[test]
    fn set_session_context_same_value_is_noop_unless_pane_contexts_linger() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        ws.set_session_context(s0, Some(ctx_tag(25.0))).unwrap();
        let before = ws.clone();
        assert_eq!(
            ws.set_session_context(s0, Some(ctx_tag(25.0))),
            Err(OpError::NoOp)
        );
        assert!(ws.structurally_eq(&before));
        ws.set_pane_context(s0, a, Some(ctx_tag(145.0))).unwrap();
        let summary = ws
            .set_session_context(s0, Some(ctx_tag(25.0)))
            .expect("a lingering pane context makes the absorb a real change");
        assert_eq!(summary.recontext, vec![s0]);
        assert_eq!(
            ws.session(s0).unwrap().layout.find_leaf(a).unwrap().context,
            None
        );
    }

    #[test]
    fn set_session_context_none_clears_the_colour_and_noops_when_already_none() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        assert_eq!(ws.set_session_context(s0, None), Err(OpError::NoOp));
        ws.set_session_context(s0, Some(ctx_tag(25.0))).unwrap();
        ws.set_session_context(s0, None).expect("clear");
        let s = ws.session(s0).unwrap();
        assert_eq!(s.context, None);
        assert!(
            s.layout.leaf_refs().iter().all(|l| l.context.is_none()),
            "nothing is left behind on the panes"
        );
    }

    #[test]
    fn set_session_context_non_finite_is_refused_without_mutation() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        ws.set_pane_context(s0, a, Some(ctx_tag(145.0))).unwrap();
        let before = ws.clone();
        assert_eq!(
            ws.set_session_context(s0, Some(nan_tag())),
            Err(OpError::InvalidContext)
        );
        assert!(ws.structurally_eq(&before), "no absorb on refusal");
    }

    #[test]
    fn set_session_context_unknown_session_errors() {
        let mut ws = Workspace::new(IdSource::counter());
        let fake_sid = SessionId(uuid::Uuid::new_v4());
        let ctx = ContextTag {
            color: ContextColorSpec::Harmonized {
                hue: 25.0,
                chroma: 48.0,
            },
        };
        let result = ws.set_session_context(fake_sid, Some(ctx));
        assert!(result.is_err());
    }

    #[test]
    fn multiple_sessions_can_share_context_color() {
        let mut ws = Workspace::new(IdSource::counter());
        let wid = ws.windows()[0].id;
        let sid1 = ws.windows()[0].active;
        let cs = ws.new_session_in_window(wid, 1, None).unwrap();
        let sid2 = cs.created_sessions[0];

        let ctx = ContextTag {
            color: ContextColorSpec::Harmonized {
                hue: 25.0,
                chroma: 48.0,
            },
        };
        ws.set_session_context(sid1, Some(ctx.clone())).unwrap();
        ws.set_session_context(sid2, Some(ctx.clone())).unwrap();

        assert_eq!(ws.session(sid1).unwrap().context, Some(ctx.clone()));
        assert_eq!(ws.session(sid2).unwrap().context, Some(ctx));
    }

    #[test]
    fn set_pane_context_sets_one_leaf_and_reports_recontext_panes() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let b = ws
            .split_pane(s0, a, SplitDirection::Horizontal, None)
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        let summary = ws
            .set_pane_context(s0, a, Some(ctx_tag(25.0)))
            .expect("set");
        assert_eq!(summary.recontext_panes, vec![(s0, a)]);
        assert!(summary.recontext.is_empty() && summary.relayout.is_empty());
        let s = ws.session(s0).unwrap();
        assert_eq!(s.layout.find_leaf(a).unwrap().context, Some(ctx_tag(25.0)));
        assert_eq!(
            s.layout.find_leaf(b).unwrap().context,
            None,
            "sibling untouched"
        );
        assert_eq!(s.context, None, "session context untouched");
        let cleared = ws.set_pane_context(s0, a, None).expect("clear");
        assert_eq!(cleared.recontext_panes, vec![(s0, a)]);
        assert_eq!(
            ws.session(s0).unwrap().layout.find_leaf(a).unwrap().context,
            None
        );
    }

    #[test]
    fn set_pane_context_same_value_is_noop_including_none_to_none() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        assert_eq!(ws.set_pane_context(s0, a, None), Err(OpError::NoOp));
        ws.set_pane_context(s0, a, Some(ctx_tag(25.0))).unwrap();
        let before = ws.clone();
        assert_eq!(
            ws.set_pane_context(s0, a, Some(ctx_tag(25.0))),
            Err(OpError::NoOp)
        );
        assert!(ws.structurally_eq(&before));
    }

    #[test]
    fn set_pane_context_non_finite_is_refused_without_mutation() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let before = ws.clone();
        assert_eq!(
            ws.set_pane_context(s0, a, Some(nan_tag())),
            Err(OpError::InvalidContext)
        );
        assert!(ws.structurally_eq(&before));
    }

    #[test]
    fn set_pane_context_unknown_ids_refused() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let fake_pane = PaneId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.set_pane_context(s0, fake_pane, Some(ctx_tag(25.0))),
            Err(OpError::UnknownPane(fake_pane))
        );
        assert_eq!(
            ws.set_pane_context(s0, PaneId::nil(), Some(ctx_tag(25.0))),
            Err(OpError::UnknownPane(PaneId::nil()))
        );
        let fake_sid = SessionId(uuid::Uuid::new_v4());
        assert_eq!(
            ws.set_pane_context(fake_sid, fake_pane, None),
            Err(OpError::UnknownSession(fake_sid))
        );
    }

    #[test]
    fn set_pane_context_under_a_session_context_dissolves_it_and_conserves_what_is_shown() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        let b = ws
            .split_pane(s0, a, SplitDirection::Horizontal, None)
            .unwrap()
            .new_pane
            .unwrap()
            .1;
        ws.set_session_context(s0, Some(ctx_tag(25.0))).unwrap();
        let summary = ws
            .set_pane_context(s0, b, Some(ctx_tag(145.0)))
            .expect("set");
        assert_eq!(
            summary.recontext,
            vec![s0],
            "a dissolve is session-scoped news, not one pane's"
        );
        let s = ws.session(s0).unwrap();
        assert_eq!(s.context, None, "the session no longer claims a colour");
        let view = s.context_view();
        assert!(view.session.is_none());
        // Both panes show exactly what they showed before, now stated per pane.
        assert!(matches!(
            view.panes[0].1,
            crate::context::ResolvedContext::Pane(_)
        ));
        assert_eq!(s.layout.find_leaf(a).unwrap().context, Some(ctx_tag(25.0)));
        assert_eq!(s.layout.find_leaf(b).unwrap().context, Some(ctx_tag(145.0)));
    }

    // `DragQuadrant` and `SplitDirection` are already imported by the split-op
    // test block; `IdSource` by the lifecycle test block. Only `proptest` is new.
    use proptest::prelude::*;

    /// A generated command; selectors are resolved modulo the live collections.
    #[derive(Debug, Clone)]
    enum GenOp {
        NewWindow,
        NewSessionInWindow(usize, usize, u8),
        Split(usize, usize, bool, u8),
        MovePaneWithin(usize, usize, usize, DragQuadrant),
        Graft(usize, usize, usize, DragQuadrant),
        TearOffPane(usize, usize, usize, usize),
        MoveSession(usize, usize, usize),
        TearOffSession(usize),
        ClosePane(usize, usize),
        CloseSession(usize),
        CloseWindow(usize),
        SetTitle(usize),
        SetPaneContext(usize, usize, u8),
        SetSessionContext(usize, u8),
        SetPaneProfile(usize, usize, u8),
        RenameProfile(u8, u8),
        Maximize(usize, usize),
        Unmaximize(usize),
        ToggleMaximize(usize, usize),
        FocusPane(usize, usize),
        MovePaneToSession(usize, usize, usize, usize, DragQuadrant),
        TearOffPaneToNewWindow(usize, usize),
        ActivateSession(usize, usize),
    }

    /// The fixed profile vocabulary: one blank, one padded, two real names.
    const PROFILE_VOCAB: [&str; 4] = ["", "  padded  ", "dev", "ops"];

    /// `colour % 4` → `Some(a)`, `Some(b)`, `None`, `Some(NaN)` — so absorb,
    /// retarget, shadowing, clear and `InvalidContext` are all generated.
    fn gen_context(colour: u8) -> Option<ContextTag> {
        match colour % 4 {
            0 => Some(ctx_tag(25.0)),
            1 => Some(ctx_tag(145.0)),
            2 => None,
            _ => Some(nan_tag()),
        }
    }

    /// `idx % 5`: the four vocabulary entries, then `None` (clearing).
    fn gen_profile(idx: u8) -> Option<String> {
        PROFILE_VOCAB
            .get(usize::from(idx % 5))
            .map(|s| s.to_string())
    }

    fn arb_quadrant() -> impl Strategy<Value = DragQuadrant> {
        prop_oneof![
            Just(DragQuadrant::Left),
            Just(DragQuadrant::Right),
            Just(DragQuadrant::Top),
            Just(DragQuadrant::Bottom),
        ]
    }

    fn arb_op() -> impl Strategy<Value = GenOp> {
        // Weights bias generation toward growth so the folded workspace reaches
        // the multi-window / multi-session / multi-pane shapes that exercise
        // graft, cross-session moves, tear-offs and the maximize gate. Close ops
        // keep a small non-zero weight so refusals and cascades stay covered.
        prop_oneof![
            4 => Just(GenOp::NewWindow),
            5 => (0usize..6, 0usize..6, any::<u8>())
                .prop_map(|(w, i, n)| GenOp::NewSessionInWindow(w, i, n)),
            6 => (0usize..6, 0usize..6, any::<bool>(), any::<u8>())
                .prop_map(|(s, p, v, n)| GenOp::Split(s, p, v, n)),
            2 => (0usize..6, 0usize..6, 0usize..6, arb_quadrant())
                .prop_map(|(s, a, b, q)| GenOp::MovePaneWithin(s, a, b, q)),
            2 => (0usize..6, 0usize..6, 0usize..6, arb_quadrant())
                .prop_map(|(a, b, c, q)| GenOp::Graft(a, b, c, q)),
            2 => (0usize..6, 0usize..6, 0usize..6, 0usize..6)
                .prop_map(|(s, p, w, i)| GenOp::TearOffPane(s, p, w, i)),
            2 => (0usize..6, 0usize..6, 0usize..6).prop_map(|(s, w, i)| GenOp::MoveSession(s, w, i)),
            2 => (0usize..6).prop_map(GenOp::TearOffSession),
            1 => (0usize..6, 0usize..6).prop_map(|(s, p)| GenOp::ClosePane(s, p)),
            1 => (0usize..6).prop_map(GenOp::CloseSession),
            1 => (0usize..6).prop_map(GenOp::CloseWindow),
            1 => (0usize..6).prop_map(GenOp::SetTitle),
            2 => (0usize..6, 0usize..6, any::<u8>()).prop_map(|(s, p, c)| GenOp::SetPaneContext(s, p, c)),
            2 => (0usize..6, any::<u8>()).prop_map(|(s, c)| GenOp::SetSessionContext(s, c)),
            2 => (0usize..6, 0usize..6, any::<u8>()).prop_map(|(s, p, n)| GenOp::SetPaneProfile(s, p, n)),
            1 => (any::<u8>(), any::<u8>()).prop_map(|(o, n)| GenOp::RenameProfile(o, n)),
            3 => (0usize..6, 0usize..6).prop_map(|(s, p)| GenOp::Maximize(s, p)),
            1 => (0usize..6).prop_map(GenOp::Unmaximize),
            1 => (0usize..6, 0usize..6).prop_map(|(s, p)| GenOp::ToggleMaximize(s, p)),
            2 => (0usize..6, 0usize..6).prop_map(|(s, p)| GenOp::FocusPane(s, p)),
            2 => (0usize..6, 0usize..6, 0usize..6, 0usize..6, arb_quadrant())
                .prop_map(|(a, p, b, tp, q)| GenOp::MovePaneToSession(a, p, b, tp, q)),
            1 => (0usize..6, 0usize..6).prop_map(|(s, p)| GenOp::TearOffPaneToNewWindow(s, p)),
            1 => (0usize..6, 0usize..6).prop_map(|(w, s)| GenOp::ActivateSession(w, s)),
        ]
    }

    /// The seven move variants only — for conservation.
    fn arb_move_op() -> impl Strategy<Value = GenOp> {
        prop_oneof![
            (0usize..6, 0usize..6, 0usize..6, arb_quadrant())
                .prop_map(|(s, a, b, q)| GenOp::MovePaneWithin(s, a, b, q)),
            (0usize..6, 0usize..6, 0usize..6, arb_quadrant())
                .prop_map(|(a, b, c, q)| GenOp::Graft(a, b, c, q)),
            (0usize..6, 0usize..6, 0usize..6, 0usize..6)
                .prop_map(|(s, p, w, i)| GenOp::TearOffPane(s, p, w, i)),
            (0usize..6, 0usize..6, 0usize..6).prop_map(|(s, w, i)| GenOp::MoveSession(s, w, i)),
            (0usize..6).prop_map(GenOp::TearOffSession),
            (0usize..6, 0usize..6, 0usize..6, 0usize..6, arb_quadrant())
                .prop_map(|(a, p, b, tp, q)| GenOp::MovePaneToSession(a, p, b, tp, q)),
            (0usize..6, 0usize..6).prop_map(|(s, p)| GenOp::TearOffPaneToNewWindow(s, p)),
        ]
    }

    /// Picks an element modulo the slice length, or `None` if empty.
    fn pick<T: Copy>(items: &[T], sel: usize) -> Option<T> {
        if items.is_empty() {
            None
        } else {
            Some(items[sel % items.len()])
        }
    }

    /// The leaf ids of `sid`, or empty if unknown.
    fn leaves_of(ws: &Workspace, sid: SessionId) -> Vec<PaneId> {
        ws.session(sid)
            .map(|s| s.layout.leaves())
            .unwrap_or_default()
    }

    /// Resolves a `GenOp`'s selectors against the live workspace and runs the
    /// corresponding real operation. Refusals bubble up (they are valid).
    fn apply(ws: &mut Workspace, op: &GenOp) -> Result<ChangeSummary, OpError> {
        let sids = ws.session_ids();
        let wids: Vec<WindowId> = ws.windows().iter().map(|w| w.id).collect();
        match op.clone() {
            GenOp::NewWindow => ws.new_window(),
            GenOp::NewSessionInWindow(w, i, n) => match pick(&wids, w) {
                Some(wid) => ws.new_session_in_window(wid, i, gen_profile(n)),
                None => Err(OpError::NoOp),
            },
            GenOp::Split(s, p, v, n) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let pane = pick(&leaves_of(ws, sid), p).ok_or(OpError::NoOp)?;
                let dir = if v {
                    SplitDirection::Vertical
                } else {
                    SplitDirection::Horizontal
                };
                ws.split_pane(sid, pane, dir, gen_profile(n))
            }
            GenOp::MovePaneWithin(s, a, b, q) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let panes = leaves_of(ws, sid);
                let src = pick(&panes, a).ok_or(OpError::NoOp)?;
                let tgt = pick(&panes, b).ok_or(OpError::NoOp)?;
                ws.move_pane_within(sid, src, tgt, q)
            }
            GenOp::Graft(a, b, c, q) => {
                let src = pick(&sids, a).ok_or(OpError::NoOp)?;
                let tgt = pick(&sids, b).ok_or(OpError::NoOp)?;
                let tp = pick(&leaves_of(ws, tgt), c).ok_or(OpError::NoOp)?;
                ws.graft_session_into_pane(src, tgt, tp, q)
            }
            GenOp::TearOffPane(s, p, w, i) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let pane = pick(&leaves_of(ws, sid), p).ok_or(OpError::NoOp)?;
                let wid = pick(&wids, w).ok_or(OpError::NoOp)?;
                ws.tear_off_pane_to_new_session(sid, pane, wid, i)
            }
            GenOp::MoveSession(s, w, i) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let wid = pick(&wids, w).ok_or(OpError::NoOp)?;
                ws.move_session_to_window(sid, wid, i)
            }
            GenOp::TearOffSession(s) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                ws.tear_off_session_to_new_window(sid)
            }
            GenOp::ClosePane(s, p) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let pane = pick(&leaves_of(ws, sid), p).ok_or(OpError::NoOp)?;
                ws.close_pane(sid, pane)
            }
            GenOp::CloseSession(s) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                ws.close_session(sid)
            }
            GenOp::CloseWindow(w) => {
                let wid = pick(&wids, w).ok_or(OpError::NoOp)?;
                ws.close_window(wid)
            }
            GenOp::SetTitle(s) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                ws.set_custom_title(sid, Some("t".to_string()))
            }
            GenOp::SetPaneContext(s, p, c) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let pane = pick(&leaves_of(ws, sid), p).ok_or(OpError::NoOp)?;
                ws.set_pane_context(sid, pane, gen_context(c))
            }
            GenOp::SetSessionContext(s, c) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                ws.set_session_context(sid, gen_context(c))
            }
            GenOp::SetPaneProfile(s, p, n) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let pane = pick(&leaves_of(ws, sid), p).ok_or(OpError::NoOp)?;
                ws.set_pane_profile(sid, pane, gen_profile(n))
            }
            GenOp::RenameProfile(o, n) => ws.rename_profile(
                PROFILE_VOCAB[usize::from(o % 4)],
                PROFILE_VOCAB[usize::from(n % 4)],
            ),
            GenOp::Maximize(s, p) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let pane = pick(&leaves_of(ws, sid), p).ok_or(OpError::NoOp)?;
                ws.maximize_pane(sid, pane)
            }
            GenOp::Unmaximize(s) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                ws.unmaximize(sid)
            }
            GenOp::ToggleMaximize(s, p) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let pane = pick(&leaves_of(ws, sid), p).ok_or(OpError::NoOp)?;
                ws.toggle_maximize(sid, pane)
            }
            GenOp::FocusPane(s, p) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let pane = pick(&leaves_of(ws, sid), p).ok_or(OpError::NoOp)?;
                ws.focus_pane(sid, pane)
            }
            GenOp::MovePaneToSession(a, p, b, tp, q) => {
                let src = pick(&sids, a).ok_or(OpError::NoOp)?;
                let pane = pick(&leaves_of(ws, src), p).ok_or(OpError::NoOp)?;
                let tgt = pick(&sids, b).ok_or(OpError::NoOp)?;
                let tpane = pick(&leaves_of(ws, tgt), tp).ok_or(OpError::NoOp)?;
                ws.move_pane_to_session(src, pane, tgt, tpane, q)
            }
            GenOp::TearOffPaneToNewWindow(s, p) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let pane = pick(&leaves_of(ws, sid), p).ok_or(OpError::NoOp)?;
                ws.tear_off_pane_to_new_window(sid, pane)
            }
            GenOp::ActivateSession(w, s) => {
                let wid = pick(&wids, w).ok_or(OpError::NoOp)?;
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                ws.activate_session(wid, sid)
            }
        }
    }

    /// The sessions a generated op reads or writes once its selectors are
    /// resolved: the named source/target session(s), and every session of a
    /// named *existing* window (`TearOffSession`/`TearOffPaneToNewWindow`
    /// create theirs). `RenameProfile` rewrites leaf profiles only, so it
    /// touches no session's maximize or focus and resolves to nothing here.
    fn resolved_sessions(ws: &Workspace, op: &GenOp) -> Vec<SessionId> {
        let sids = ws.session_ids();
        let wids: Vec<WindowId> = ws.windows().iter().map(|w| w.id).collect();
        let window_sessions = |w: usize| -> Vec<SessionId> {
            pick(&wids, w)
                .and_then(|wid| ws.window(wid))
                .map(|win| win.sessions.clone())
                .unwrap_or_default()
        };
        let one = |s: usize| -> Vec<SessionId> { pick(&sids, s).into_iter().collect() };
        match op.clone() {
            GenOp::NewWindow => Vec::new(),
            GenOp::NewSessionInWindow(w, ..) | GenOp::CloseWindow(w) => window_sessions(w),
            GenOp::Split(s, ..)
            | GenOp::MovePaneWithin(s, ..)
            | GenOp::TearOffSession(s)
            | GenOp::ClosePane(s, _)
            | GenOp::CloseSession(s)
            | GenOp::SetTitle(s)
            | GenOp::SetPaneContext(s, ..)
            | GenOp::SetSessionContext(s, _)
            | GenOp::SetPaneProfile(s, ..)
            | GenOp::Maximize(s, _)
            | GenOp::Unmaximize(s)
            | GenOp::ToggleMaximize(s, _)
            | GenOp::FocusPane(s, _)
            | GenOp::TearOffPaneToNewWindow(s, _) => one(s),
            GenOp::Graft(a, b, ..) | GenOp::MovePaneToSession(a, _, b, ..) => {
                let mut v = one(a);
                v.extend(one(b));
                v
            }
            GenOp::TearOffPane(s, _, w, _) | GenOp::MoveSession(s, w, _) => {
                let mut v = one(s);
                v.extend(window_sessions(w));
                v
            }
            GenOp::ActivateSession(w, s) => {
                let mut v = window_sessions(w);
                v.extend(one(s));
                v
            }
            GenOp::RenameProfile(..) => Vec::new(),
        }
    }

    /// Builds a workspace by folding a generated command sequence over a
    /// non-trivial seed (refusals are ignored — they keep the state valid).
    ///
    /// The seed grows the fresh single-pane workspace into two windows, the
    /// first holding two sessions and a two-pane layout with a session
    /// context and one pane context (so even an empty sequence exercises
    /// both scopes and the `Pane`-under-`Session` row of the resolver).
    fn build_workspace(ops: &[GenOp]) -> Workspace {
        let mut ws = Workspace::new(IdSource::counter());
        let w0 = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let p0 = ws
            .session(s0)
            .expect("seed session present")
            .layout
            .focused();
        let p1 = ws
            .split_pane(s0, p0, SplitDirection::Horizontal, None)
            .expect("seed split")
            .new_pane
            .expect("a split mints a pane")
            .1;
        ws.set_session_context(s0, Some(ctx_tag(25.0)))
            .expect("seed session context");
        ws.set_pane_context(s0, p1, Some(ctx_tag(145.0)))
            .expect("seed pane context");
        let _ = ws.new_session_in_window(w0, 1, None);
        let _ = ws.new_window();
        for op in ops {
            let _ = apply(&mut ws, op);
        }
        ws
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn pane_id_conservation_over_moves(
            setup in prop::collection::vec(arb_op(), 0..24),
            mv in arb_move_op(),
        ) {
            let mut ws = build_workspace(&setup);
            let before = sorted(ws.pane_ids());
            let _ = apply(&mut ws, &mv);
            let after = sorted(ws.pane_ids());
            prop_assert_eq!(before, after, "a move must neither drop nor duplicate a pane id");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn refused_ops_do_not_mutate(
            setup in prop::collection::vec(arb_op(), 0..24),
            op in arb_op(),
        ) {
            let mut ws = build_workspace(&setup);
            let before = ws.clone();
            let ids_before = serde_json::to_string(&ws.ids).expect("allocator serializes");
            if let Err(err) = apply(&mut ws, &op) {
                prop_assert!(
                    ws.structurally_eq(&before),
                    "a refused op ({:?}) must leave the workspace structurally equal",
                    err
                );
                prop_assert_eq!(
                    serde_json::to_string(&ws.ids).expect("allocator serializes"),
                    ids_before,
                    "a refusal ({:?}) never advances the allocator",
                    err
                );
            }
        }
    }

    /// Recursively asserts every split ratio in a pane tree stays inside the
    /// `[0.1, 0.9]` clamp the model promises. A ratio that escaped — including
    /// `NaN`, which fails the range check — is a tree-validity violation an op
    /// must never introduce.
    fn assert_ratios_within_clamp(node: &crate::session_model::PaneNode) {
        use crate::session_model::PaneNode;
        if let PaneNode::Split {
            ratio,
            first,
            second,
            ..
        } = node
        {
            assert!(
                (0.1..=0.9).contains(ratio),
                "split ratio {ratio} escaped the clamp [0.1, 0.9]"
            );
            assert_ratios_within_clamp(first);
            assert_ratios_within_clamp(second);
        }
    }

    /// Asserts every structural invariant of the 2026-07-27 set plus
    /// maximize-target-is-live-leaf, maximized-pane-is-focused, context-is-finite,
    /// no-blank-profile-name, no-nil-or-duplicate-pane-id, unique-window-id
    /// and session-key-matches-id. Tolerates zero windows (the valid quit
    /// state).
    fn check_invariants(ws: &Workspace) {
        use std::collections::HashSet;
        let mut seen: HashSet<SessionId> = HashSet::new();
        let mut counted = 0usize;
        for w in ws.windows() {
            assert!(!w.sessions.is_empty(), "no window may be observed empty");
            assert!(w.sessions.contains(&w.active), "active must be a member");
            for &s in &w.sessions {
                assert!(
                    seen.insert(s),
                    "single-window-membership: {s:?} appears twice"
                );
                counted += 1;
            }
        }
        assert_eq!(
            counted,
            ws.session_ids().len(),
            "every session mapped, none orphaned"
        );
        for s in ws.session_ids() {
            assert!(seen.contains(&s), "session {s:?} in map but no window");
            let sess = ws.session(s).expect("listed");
            let f = sess.layout.focused();
            assert!(sess.layout.find(f).is_some(), "focus points at a live pane");
            assert!(sess.layout.leaves().contains(&f), "focus is a leaf");
            // Tree validity: every split ratio must stay within the model's
            // promised clamp, so no op leaves a session with a collapsed or
            // out-of-range pane split.
            assert_ratios_within_clamp(sess.layout.root());
            // Canonical context form: a session colour and pane colours are two
            // ways of saying the same thing, so a session is never observed
            // holding both, and never holding the long form of something the
            // short form covers. See `normalize_session_contexts`.
            let leaf_contexts: Vec<_> = sess
                .layout
                .leaf_refs()
                .iter()
                .map(|l| l.context.clone())
                .collect();
            if sess.context.is_some() {
                assert!(
                    leaf_contexts.iter().all(Option::is_none),
                    "canonical-context: {s:?} holds a session colour and pane colours at once"
                );
            } else {
                let first = leaf_contexts.first().cloned().flatten();
                assert!(
                    first.is_none() || !leaf_contexts.iter().all(|c| *c == first),
                    "canonical-context: every pane of {s:?} agrees, so it should be a session colour"
                );
            }
        }
        let mut window_ids: HashSet<WindowId> = HashSet::new();
        for w in ws.windows() {
            assert!(
                window_ids.insert(w.id),
                "unique-window-id: {:?} appears twice",
                w.id
            );
        }
        for (key, sess) in &ws.sessions {
            assert_eq!(sess.id, *key, "session-key-matches-id");
        }
        let mut pane_ids: HashSet<PaneId> = HashSet::new();
        for s in ws.session_ids() {
            let sess = ws.session(s).expect("listed");
            if let Some(z) = sess.maximized {
                assert!(
                    sess.layout.find(z).is_some(),
                    "maximize-target-is-live-leaf: {z}"
                );
                assert_eq!(sess.layout.focused(), z, "maximized-pane-is-focused");
            }
            if let Some(c) = &sess.context {
                assert!(c.color.is_finite(), "context-is-finite (session {s:?})");
            }
            for leaf in sess.layout.leaf_refs() {
                assert!(!leaf.id.is_nil(), "no-nil-or-duplicate-pane-id: nil leaf");
                assert!(
                    pane_ids.insert(leaf.id),
                    "no-nil-or-duplicate-pane-id: {} twice",
                    leaf.id
                );
                if let Some(p) = &leaf.profile {
                    assert!(
                        !p.is_empty() && p == p.trim(),
                        "no-blank-profile-name: {p:?}"
                    );
                }
                if let Some(c) = &leaf.context {
                    assert!(c.color.is_finite(), "context-is-finite (leaf {})", leaf.id);
                }
            }
        }
    }

    /// Runs `check_invariants` and reports whether it panicked.
    fn invariants_violated(ws: &Workspace) -> bool {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_invariants(ws))).is_err()
    }

    /// Re-reads a session layout through JSON with one textual edit, to
    /// inject states the typed API normalizes away (blank profile, nil or
    /// duplicate id).
    fn corrupt_layout(ws: &mut Workspace, sid: SessionId, from: &str, to: &str) {
        let s = ws.sessions.get_mut(&sid).expect("present");
        let json = serde_json::to_string(&s.layout).expect("serialize");
        assert!(
            json.contains(from),
            "corruption target {from:?} must appear"
        );
        s.layout = serde_json::from_str(&json.replace(from, to)).expect("corrupted layout parses");
    }

    #[test]
    fn check_invariants_detects_each_new_invariant_violation() {
        let (base, s0, a, b) = two_pane_workspace();
        assert!(!invariants_violated(&base));

        let mut maximize_dangling = base.clone();
        maximize_dangling.sessions.get_mut(&s0).unwrap().maximized =
            Some(PaneId(uuid::Uuid::from_u128(999)));
        assert!(
            invariants_violated(&maximize_dangling),
            "maximize-target-is-live-leaf"
        );

        let mut maximize_unfocused = base.clone();
        maximize_unfocused.sessions.get_mut(&s0).unwrap().maximized = Some(a);
        assert_eq!(base.session(s0).unwrap().layout.focused(), b);
        assert!(
            invariants_violated(&maximize_unfocused),
            "maximized-pane-is-focused"
        );

        let mut blank = base.clone();
        corrupt_layout(
            &mut blank,
            s0,
            &format!("\"id\":\"{a}\""),
            &format!("\"id\":\"{a}\",\"profile\":\" x \""),
        );
        assert!(
            invariants_violated(&blank),
            "no-blank-profile-name (padded)"
        );

        let mut empty = base.clone();
        corrupt_layout(
            &mut empty,
            s0,
            &format!("\"id\":\"{a}\""),
            &format!("\"id\":\"{a}\",\"profile\":\"\""),
        );
        assert!(invariants_violated(&empty), "no-blank-profile-name (empty)");

        let mut nil = base.clone();
        corrupt_layout(&mut nil, s0, &a.to_string(), &PaneId::nil().to_string());
        assert!(invariants_violated(&nil), "no-nil pane id");

        let mut dup = base.clone();
        corrupt_layout(
            &mut dup,
            s0,
            &format!("\"id\":\"{a}\""),
            &format!("\"id\":\"{b}\""),
        );
        assert!(invariants_violated(&dup), "no-duplicate pane id");

        let mut nan_session = base.clone();
        nan_session.sessions.get_mut(&s0).unwrap().context = Some(nan_tag());
        assert!(
            invariants_violated(&nan_session),
            "context-is-finite (session)"
        );

        let mut nan_leaf = base.clone();
        nan_leaf
            .sessions
            .get_mut(&s0)
            .unwrap()
            .layout
            .set_context(a, Some(nan_tag()));
        assert!(invariants_violated(&nan_leaf), "context-is-finite (leaf)");

        let mut dup_window = base.clone();
        dup_window.new_window().unwrap();
        dup_window.windows[1].id = dup_window.windows[0].id;
        assert!(invariants_violated(&dup_window), "unique-window-id");

        let mut key_mismatch = base.clone();
        let moved = key_mismatch.sessions.remove(&s0).unwrap();
        let other_key = SessionId(uuid::Uuid::from_u128(999));
        key_mismatch.sessions.insert(other_key, moved);
        key_mismatch.windows[0].sessions[0] = other_key;
        key_mismatch.windows[0].active = other_key;
        assert!(invariants_violated(&key_mismatch), "session-key-matches-id");
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn invariants_hold_after_every_op(ops in prop::collection::vec(arb_op(), 0..40)) {
            let mut ws = Workspace::new(IdSource::counter());
            check_invariants(&ws);
            for op in &ops {
                let _ = apply(&mut ws, op);
                check_invariants(&ws);
            }
        }
    }

    /// Reconstructs the changed regions of a mirror (initially = pre-state) by
    /// copying, from `post`, exactly what the summary names — nothing else. If
    /// the summary omits a modelled change, the mirror keeps the pre-state there
    /// and diverges from `post`, failing the property.
    ///
    /// Mirror rules: `recontext` copies the session context and every leaf
    /// context; `recontext_panes`/`reprofile` copy that leaf's attribute;
    /// `remaximize` copies `maximized` and `focused`; `refocus` copies `focused`;
    /// `created_windows` copies the whole `Window`; `new_pane` is not applied
    /// (the leaf arrives through `relayout`).
    fn apply_summary(mirror: &mut Workspace, post: &Workspace, s: &ChangeSummary) {
        for wid in &s.removed_windows {
            mirror.windows.retain(|w| w.id != *wid);
        }
        for sid in &s.removed_sessions {
            mirror.sessions.remove(sid);
        }
        for wid in &s.created_windows {
            if let Some(w) = post.windows.iter().find(|w| w.id == *wid) {
                mirror.windows.push(w.clone());
            }
        }
        for sid in &s.created_sessions {
            if let Some(sess) = post.sessions.get(sid) {
                mirror.sessions.insert(*sid, sess.clone());
            }
        }
        for sid in &s.relayout {
            if let (Some(dst), Some(src)) = (mirror.sessions.get_mut(sid), post.sessions.get(sid)) {
                dst.layout = src.layout.clone();
            }
        }
        for wid in &s.restrip {
            if let Some(src) = post.windows.iter().find(|w| w.id == *wid) {
                if let Some(dst) = mirror.windows.iter_mut().find(|w| w.id == *wid) {
                    dst.sessions = src.sessions.clone();
                    dst.active = src.active;
                }
            }
        }
        for sid in &s.retitle {
            if let (Some(dst), Some(src)) = (mirror.sessions.get_mut(sid), post.sessions.get(sid)) {
                dst.meta.custom_title = src.meta.custom_title.clone();
            }
        }
        for sid in &s.recontext {
            if let (Some(dst), Some(src)) = (mirror.sessions.get_mut(sid), post.sessions.get(sid)) {
                dst.context = src.context.clone();
                for leaf in src.layout.leaf_refs() {
                    dst.layout.set_context(leaf.id, leaf.context.clone());
                }
            }
        }
        for (sid, pid) in &s.recontext_panes {
            if let (Some(dst), Some(src)) = (mirror.sessions.get_mut(sid), post.sessions.get(sid)) {
                if let Some(leaf) = src.layout.find_leaf(*pid) {
                    dst.layout.set_context(*pid, leaf.context.clone());
                }
            }
        }
        for (sid, pid) in &s.reprofile {
            if let (Some(dst), Some(src)) = (mirror.sessions.get_mut(sid), post.sessions.get(sid)) {
                if let Some(leaf) = src.layout.find_leaf(*pid) {
                    dst.layout.set_profile(*pid, leaf.profile.clone());
                }
            }
        }
        for sid in &s.remaximize {
            if let (Some(dst), Some(src)) = (mirror.sessions.get_mut(sid), post.sessions.get(sid)) {
                dst.maximized = src.maximized;
                dst.layout.set_focus(src.layout.focused());
            }
        }
        for sid in &s.refocus {
            if let (Some(dst), Some(src)) = (mirror.sessions.get_mut(sid), post.sessions.get(sid)) {
                dst.layout.set_focus(src.layout.focused());
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn summary_reproduces_model_state(
            setup in prop::collection::vec(arb_op(), 0..24),
            op in arb_op(),
        ) {
            let pre = build_workspace(&setup);
            let mut post = pre.clone();
            let summary = match apply(&mut post, &op) {
                Ok(s) => s,
                Err(_) => return Ok(()),
            };
            let mut mirror = pre.clone();
            apply_summary(&mut mirror, &post, &summary);
            prop_assert!(
                mirror.structurally_eq(&post),
                "the summary must name every modelled change"
            );
            if let Some((sid, pane)) = summary.new_pane {
                prop_assert!(
                    post.session(sid).is_some_and(|s| s.layout.find(pane).is_some()),
                    "new_pane must name a live leaf of its session"
                );
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn graft_into_self_is_always_refused(
            setup in prop::collection::vec(arb_op(), 0..24),
            s_sel in 0usize..6,
            p_sel in 0usize..6,
            q in arb_quadrant(),
        ) {
            let mut ws = build_workspace(&setup);
            let sids = ws.session_ids();
            prop_assume!(!sids.is_empty());
            let sid = sids[s_sel % sids.len()];
            let panes = ws.session(sid).expect("listed").layout.leaves();
            let pane = panes[p_sel % panes.len()];
            let before = ws.clone();
            let res = ws.graft_session_into_pane(sid, sid, pane, q);
            prop_assert_eq!(res, Err(OpError::SelfTarget));
            prop_assert!(ws.structurally_eq(&before), "a self-graft must not mutate");
        }
    }

    use std::collections::BTreeMap;

    /// One leaf's identity and attributes, as conserved over a move.
    type LeafRow = (PaneId, Option<String>, Option<ContextTag>);

    /// Every leaf across every session as a multiset (sorted by pane id, so a
    /// duplicated id shows up as an extra row rather than being collapsed).
    fn leaf_rows(ws: &Workspace) -> Vec<LeafRow> {
        let mut out: Vec<LeafRow> = ws
            .sessions()
            .flat_map(|s| {
                s.layout
                    .leaf_refs()
                    .into_iter()
                    .map(|leaf| (leaf.id, leaf.profile.clone(), leaf.context.clone()))
                    .collect::<Vec<_>>()
            })
            .collect();
        out.sort_by_key(|row| row.0);
        out
    }

    /// Every pane in the workspace with the colour it actually shows: its own
    /// if it has one, else its session's.
    ///
    /// This is the level the context properties are stated at. Where a colour
    /// is *stored* is an implementation choice the model normalizes at will —
    /// what must not move on its own is what the user sees.
    fn displayed_rows(ws: &Workspace) -> Vec<(PaneId, Option<ContextTag>)> {
        let mut out: Vec<(PaneId, Option<ContextTag>)> = ws
            .sessions()
            .flat_map(|s| {
                s.layout
                    .leaf_refs()
                    .into_iter()
                    .map(|leaf| (leaf.id, leaf.context.clone().or_else(|| s.context.clone())))
                    .collect::<Vec<_>>()
            })
            .collect();
        out.sort_by_key(|row| row.0);
        out
    }

    /// If `op` would dissolve a session — a graft, or a `MovePaneToSession`
    /// of a sole leaf — that session's id, context and leaf ids, resolved
    /// against `ws` before the op runs.
    fn dissolution_candidate(
        ws: &Workspace,
        op: &GenOp,
    ) -> Option<(SessionId, Option<ContextTag>, Vec<PaneId>)> {
        let sids = ws.session_ids();
        let src = match op {
            GenOp::Graft(a, ..) => pick(&sids, *a)?,
            GenOp::MovePaneToSession(a, ..) => {
                let sid = pick(&sids, *a)?;
                if ws.session(sid)?.layout.pane_count() != 1 {
                    return None;
                }
                sid
            }
            _ => return None,
        };
        let s = ws.session(src)?;
        Some((src, s.context.clone(), s.layout.leaves()))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn leaf_attributes_conserved_over_moves(
            setup in prop::collection::vec(arb_op(), 0..24),
            mv in arb_move_op(),
        ) {
            let mut ws = build_workspace(&setup);
            let before = leaf_rows(&ws);
            let candidate = dissolution_candidate(&ws, &mv);
            if apply(&mut ws, &mv).is_err() {
                return Ok(());
            }
            let after = leaf_rows(&ws);
            prop_assert_eq!(
                before.len(),
                after.len(),
                "a move must neither drop nor duplicate a leaf"
            );
            let _ = candidate;
            // Contexts are deliberately excluded here. A move can rewrite where
            // either session keeps its colours — see `normalize_session_contexts`
            // — so leaf-level context storage is not conserved by design. That
            // the storage stays in its one legal shape is checked by the
            // canonical-context invariant on every generated workspace, and
            // what a pane shows across a dissolution by
            // `context_never_lost_on_dissolution`.
            for ((id, profile_before, _), (id_after, profile_after, _)) in
                before.iter().zip(&after)
            {
                prop_assert_eq!(id, id_after, "a move must neither drop nor duplicate a pane id");
                prop_assert_eq!(profile_before, profile_after, "profile of {} conserved", id);
            }
        }
    }

    /// The two ops that can dissolve a session.
    fn arb_dissolving_op() -> impl Strategy<Value = GenOp> {
        prop_oneof![
            (0usize..6, 0usize..6, 0usize..6, arb_quadrant())
                .prop_map(|(a, b, c, q)| GenOp::Graft(a, b, c, q)),
            (0usize..6, 0usize..6, 0usize..6, 0usize..6, arb_quadrant())
                .prop_map(|(a, p, b, tp, q)| GenOp::MovePaneToSession(a, p, b, tp, q)),
        ]
    }

    /// The target session of a graft or cross-session move, resolved
    /// against `ws`.
    fn target_session(ws: &Workspace, op: &GenOp) -> Option<SessionId> {
        let sids = ws.session_ids();
        match op {
            GenOp::Graft(_, b, ..) | GenOp::MovePaneToSession(_, _, b, ..) => pick(&sids, *b),
            _ => None,
        }
    }

    /// The effective colour of every leaf of `sid` in tree order, scope
    /// ignored (`Unset` → `None`).
    fn effective_colours(
        ws: &Workspace,
        sid: SessionId,
    ) -> Vec<(PaneId, Option<ContextColorSpec>)> {
        ws.session(sid)
            .expect("session present")
            .context_view()
            .panes
            .into_iter()
            .map(|(id, resolved)| (id, resolved.color().cloned()))
            .collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn context_never_lost_on_dissolution(
            setup in prop::collection::vec(arb_op(), 0..24),
            op in arb_dissolving_op(),
        ) {
            let mut ws = build_workspace(&setup);
            let Some((src, _, _)) = dissolution_candidate(&ws, &op) else {
                return Ok(());
            };
            let Some(tgt) = target_session(&ws, &op) else {
                return Ok(());
            };
            let before = effective_colours(&ws, src);
            // Read before the op: the merge can dissolve the target's session
            // colour onto its panes, after which the session no longer holds it
            // even though every pane still shows it.
            let target_colour = ws
                .session(tgt)
                .and_then(|s| s.context.as_ref().map(|c| c.color.clone()));
            if apply(&mut ws, &op).is_err() {
                return Ok(());
            }
            prop_assert!(ws.session(src).is_none(), "a successful dissolving op removes its source");
            let after: BTreeMap<PaneId, Option<ContextColorSpec>> =
                effective_colours(&ws, tgt).into_iter().collect();
            for (id, colour_before) in before {
                prop_assert!(after.contains_key(&id), "moved leaf {} must be in the target", id);
                let colour_after = after[&id].clone();
                match colour_before {
                    Some(c) => prop_assert_eq!(colour_after, Some(c), "leaf {} lost its colour", id),
                    None => prop_assert!(
                        colour_after.is_none() || colour_after == target_colour,
                        "an Unset leaf may only gain the colour the target was showing ({})",
                        id
                    ),
                }
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn session_absorbs_pane_context(
            setup in prop::collection::vec(arb_op(), 0..24),
            s in 0usize..6,
            c in any::<u8>(),
        ) {
            let pre = build_workspace(&setup);
            let mut post = pre.clone();
            let sids = post.session_ids();
            let Some(sid) = pick(&sids, s) else {
                return Ok(());
            };
            if apply(&mut post, &GenOp::SetSessionContext(s, c)).is_err() {
                return Ok(());
            }
            let before = pre.session(sid).expect("present before");
            let after = post.session(sid).expect("attribute ops never remove sessions");
            match gen_context(c) {
                Some(_) => prop_assert!(
                    after.layout.leaf_refs().iter().all(|l| l.context.is_none()),
                    "every pane context absorbed"
                ),
                None => prop_assert!(
                    before.layout.root().structurally_eq(after.layout.root()),
                    "clearing the session context never touches leaves"
                ),
            }
        }

        #[test]
        fn pane_context_independence(
            setup in prop::collection::vec(arb_op(), 0..24),
            s in 0usize..6,
            p in 0usize..6,
            c in any::<u8>(),
        ) {
            let pre = build_workspace(&setup);
            let mut post = pre.clone();
            let sids = post.session_ids();
            let Some(sid) = pick(&sids, s) else {
                return Ok(());
            };
            let Some(pane) = pick(&leaves_of(&post, sid), p) else {
                return Ok(());
            };
            if apply(&mut post, &GenOp::SetPaneContext(s, p, c)).is_err() {
                return Ok(());
            }

            // Colouring one pane may rewrite where its whole session keeps its
            // colours — a dissolve writes the session's colour onto its
            // siblings, a fold-up takes theirs away and states it once. Neither
            // is allowed to change what any *other* pane shows.
            let before = displayed_rows(&pre);
            let after = displayed_rows(&post);
            prop_assert_eq!(before.len(), after.len(), "no pane gained or lost");
            for ((id, shown_before), (id_after, shown_after)) in before.iter().zip(&after) {
                prop_assert_eq!(id, id_after, "pane ids conserved and in the same order");
                if *id == pane {
                    continue;
                }
                prop_assert_eq!(
                    shown_before,
                    shown_after,
                    "colouring {:?} changed what {} shows",
                    pane,
                    id
                );
            }

            // And nothing structural moved: same trees, same focus, same maximized pane.
            for id in pre.session_ids() {
                let (a, b) = (pre.session(id), post.session(id));
                let (Some(a), Some(b)) = (a, b) else {
                    return Err(TestCaseError::fail("a context write removed a session"));
                };
                prop_assert!(a.layout.shape_eq(&b.layout), "the tree itself is untouched");
                prop_assert_eq!(a.layout.focused(), b.layout.focused());
                prop_assert_eq!(a.maximized, b.maximized);
                prop_assert_eq!(&a.meta, &b.meta);
            }
        }

        #[test]
        fn split_creates_a_contextless_leaf(
            setup in prop::collection::vec(arb_op(), 0..24),
            s in 0usize..6,
            p in 0usize..6,
            v in any::<bool>(),
            n in any::<u8>(),
        ) {
            let mut ws = build_workspace(&setup);
            let Ok(summary) = apply(&mut ws, &GenOp::Split(s, p, v, n)) else {
                return Ok(());
            };
            let (sid, pane) = summary.new_pane.expect("a split mints a pane");
            let leaf = ws
                .session(sid)
                .and_then(|x| x.layout.find_leaf(pane))
                .expect("new leaf present");
            prop_assert_eq!(leaf.context.clone(), None, "a split never copies a context");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn maximize_is_session_local(
            setup in prop::collection::vec(arb_op(), 0..24),
            op in arb_op(),
        ) {
            let pre = build_workspace(&setup);
            let mut post = pre.clone();
            let touched = resolved_sessions(&post, &op);
            let ok = apply(&mut post, &op).is_ok();
            for before in pre.sessions() {
                if touched.contains(&before.id) {
                    continue;
                }
                let Some(after) = post.session(before.id) else {
                    continue;
                };
                prop_assert_eq!(after.maximized, before.maximized, "maximized of untouched {:?}", before.id);
                prop_assert_eq!(
                    after.layout.focused(),
                    before.layout.focused(),
                    "focus of untouched {:?}",
                    before.id
                );
            }
            if ok && matches!(op, GenOp::Maximize(..) | GenOp::Unmaximize(_) | GenOp::ToggleMaximize(..)) {
                let &[sid] = touched.as_slice() else {
                    return Err(TestCaseError::fail("a maximize op names exactly one session"));
                };
                let after = post.session(sid).expect("maximize ops never remove sessions");
                let mut expected = pre.clone();
                let e = expected.sessions.get_mut(&sid).expect("present");
                e.maximized = after.maximized;
                e.layout.set_focus(after.layout.focused());
                prop_assert!(
                    expected.structurally_eq(&post),
                    "maximize ops change only maximized and focused of their own session"
                );
            }
        }
    }

    use crate::session_model::Shape;

    /// `shape(layout) − {leaf}`: the shape after removing `leaf` and
    /// promoting its sibling, or `None` if the removal is refused.
    fn shape_minus(layout: &PanedModel, leaf: PaneId) -> Option<Shape> {
        let mut minus = layout.clone();
        minus.remove_leaf(leaf).ok().map(|_| minus.shape())
    }

    /// The shapes a session maximized on `maximized` may take after `op`, derived
    /// from what the maximize gate lets that op do: nothing may reshape it,
    /// except the ops that may carry the maximized pane itself out of the
    /// session (`shape − {z}`) and `ClosePane`, which may remove the maximized
    /// pane or any hidden one (`shape − {p}` for every leaf `p`). A split is
    /// not in this list: it restores the session first (checked separately).
    fn permitted_shapes(layout: &PanedModel, maximized: PaneId, op: &GenOp) -> Vec<Shape> {
        let mut out = vec![layout.shape()];
        match op {
            GenOp::TearOffPane(..)
            | GenOp::TearOffPaneToNewWindow(..)
            | GenOp::MovePaneToSession(..) => out.extend(shape_minus(layout, maximized)),
            GenOp::ClosePane(..) => out.extend(
                layout
                    .leaves()
                    .into_iter()
                    .filter_map(|p| shape_minus(layout, p)),
            ),
            _ => {}
        }
        out
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn maximized_session_layout_frozen(
            setup in prop::collection::vec(arb_op(), 0..24),
            op in arb_op(),
        ) {
            let pre = build_workspace(&setup);
            let mut post = pre.clone();
            let frozen: Vec<(SessionId, Vec<Shape>)> = pre
                .sessions()
                .filter_map(|s| {
                    s.maximized
                        .map(|z| (s.id, permitted_shapes(&s.layout, z, &op)))
                })
                .collect();
            match apply(&mut post, &op) {
                Err(OpError::Maximized(sid)) => {
                    prop_assert!(
                        pre.session(sid).is_some_and(|s| s.maximized.is_some()),
                        "Maximized names a session that was maximized"
                    );
                    prop_assert!(pre.structurally_eq(&post), "a Maximized refusal mutates nothing");
                }
                Err(_) => {}
                Ok(summary) => {
                    for (sid, shapes) in frozen {
                        if summary.new_pane.is_some_and(|(split, _)| split == sid) {
                            let after = post.session(sid).expect("a split removes no session");
                            prop_assert_eq!(after.maximized, None, "a split restores the layout first");
                            prop_assert_eq!(
                                after.layout.leaves().len(),
                                pre.session(sid).expect("present").layout.leaves().len() + 1
                            );
                            continue;
                        }
                        if let Some(after) = post.session(sid) {
                            prop_assert!(
                                shapes.contains(&after.layout.shape()),
                                "frozen layout of {:?} changed shape under {:?}",
                                sid,
                                op
                            );
                        }
                    }
                }
            }
        }
    }

    /// Every `(session, pane)` whose leaf profile is exactly `Some(name)`;
    /// empty for a blank `name`.
    fn leaves_on_profile(ws: &Workspace, name: &str) -> Vec<(SessionId, PaneId)> {
        if name.is_empty() {
            return Vec::new();
        }
        ws.sessions()
            .flat_map(|s| {
                s.layout
                    .leaf_refs()
                    .into_iter()
                    .filter(|l| l.profile.as_deref() == Some(name))
                    .map(|l| (s.id, l.id))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn rename_is_idempotent(
            setup in prop::collection::vec(arb_op(), 0..24),
            o in any::<u8>(),
            n in any::<u8>(),
        ) {
            let mut ws = build_workspace(&setup);
            let old = PROFILE_VOCAB[usize::from(o % 4)].trim().to_string();
            let expected = leaves_on_profile(&ws, &old);
            let Ok(summary) = apply(&mut ws, &GenOp::RenameProfile(o, n)) else {
                return Ok(());
            };
            prop_assert_eq!(
                sorted(summary.reprofile),
                sorted(expected),
                "reprofile is exactly the set of leaves that had Some(old)"
            );
            prop_assert_eq!(
                apply(&mut ws, &GenOp::RenameProfile(o, n)),
                Err(OpError::NoOp),
                "an immediately repeated rename is NoOp"
            );
        }
    }

    // -- Session context dissolves on divergence, collapses on uniformity ----
    //
    // The two are inverses, and only make sense as a pair: a session-level
    // colour is shorthand for "every pane shows this", so the moment one pane
    // disagrees the shorthand is false and has to be written out in full; and
    // the moment the panes agree again it can be folded back up.

    /// Splits `s0` until it holds `n` panes, returning them in tree order.
    fn panes_of(ws: &mut Workspace, s0: SessionId, n: usize) -> Vec<PaneId> {
        while ws.session(s0).expect("session").layout.pane_count() < n {
            let last = *ws
                .session(s0)
                .expect("session")
                .layout
                .leaves()
                .last()
                .expect("a leaf");
            ws.split_pane(s0, last, SplitDirection::Horizontal, None)
                .expect("split");
        }
        ws.session(s0).expect("session").layout.leaves()
    }

    /// Colouring one pane of a session that has a colour of its own must
    /// dissolve the session colour onto the panes that were inheriting it.
    ///
    /// The session colour is a claim about every pane. Once one pane disagrees
    /// the claim is false, so it stops being the session's identity and becomes
    /// the explicit colour of the panes that did not change.
    #[test]
    fn colouring_one_pane_dissolves_the_session_context_onto_the_others() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let panes = panes_of(&mut ws, s0, 3);
        ws.set_session_context(s0, Some(ctx_tag(10.0)))
            .expect("session colour");

        ws.set_pane_context(s0, panes[2], Some(ctx_tag(200.0)))
            .expect("diverge");

        let s = ws.session(s0).expect("session");
        assert_eq!(s.context, None, "the session colour must be dissolved");
        assert_eq!(
            s.layout.find_leaf(panes[0]).expect("pane a").context,
            Some(ctx_tag(10.0)),
            "an untouched pane keeps showing the old session colour, now its own"
        );
        assert_eq!(
            s.layout.find_leaf(panes[1]).expect("pane b").context,
            Some(ctx_tag(10.0))
        );
        assert_eq!(
            s.layout.find_leaf(panes[2]).expect("pane c").context,
            Some(ctx_tag(200.0)),
            "the pane the user coloured keeps the colour they chose"
        );
    }

    /// A dissolve reports itself at session scope, since every pane's
    /// resolution changed even though only one pane was named.
    #[test]
    fn a_dissolve_reports_recontext_at_session_scope() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let panes = panes_of(&mut ws, s0, 2);
        ws.set_session_context(s0, Some(ctx_tag(10.0)))
            .expect("session colour");

        let summary = ws
            .set_pane_context(s0, panes[1], Some(ctx_tag(200.0)))
            .expect("diverge");

        assert_eq!(summary.recontext, vec![s0]);
    }

    /// Giving a pane the colour it already shows by inheritance changes
    /// nothing, and must not dissolve the session colour.
    #[test]
    fn recolouring_a_pane_to_the_session_colour_is_a_noop() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let panes = panes_of(&mut ws, s0, 2);
        ws.set_session_context(s0, Some(ctx_tag(10.0)))
            .expect("session colour");

        assert_eq!(
            ws.set_pane_context(s0, panes[1], Some(ctx_tag(10.0))),
            Err(OpError::NoOp)
        );
        assert_eq!(
            ws.session(s0).expect("session").context,
            Some(ctx_tag(10.0)),
            "a no-op must leave the session colour alone"
        );
    }

    /// When the panes all end up agreeing, the colour folds back up into the
    /// session — which is what makes a later pane inherit it again.
    #[test]
    fn panes_agreeing_again_collapse_back_into_a_session_context() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let panes = panes_of(&mut ws, s0, 3);
        ws.set_session_context(s0, Some(ctx_tag(10.0)))
            .expect("session colour");
        ws.set_pane_context(s0, panes[2], Some(ctx_tag(200.0)))
            .expect("diverge");

        ws.set_pane_context(s0, panes[2], Some(ctx_tag(10.0)))
            .expect("agree again");

        let s = ws.session(s0).expect("session");
        assert_eq!(
            s.context,
            Some(ctx_tag(10.0)),
            "one colour on every pane is a session colour"
        );
        assert!(
            s.layout.leaf_refs().iter().all(|l| l.context.is_none()),
            "the pane tags are folded up, not left duplicated"
        );
    }

    /// Clearing a diverged pane leaves it uncoloured: there is no session
    /// colour left to fall back on, so removing a colour removes it.
    #[test]
    fn clearing_a_diverged_pane_leaves_it_uncoloured() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let panes = panes_of(&mut ws, s0, 3);
        ws.set_session_context(s0, Some(ctx_tag(10.0)))
            .expect("session colour");
        ws.set_pane_context(s0, panes[2], Some(ctx_tag(200.0)))
            .expect("diverge");

        ws.set_pane_context(s0, panes[2], None).expect("clear");

        let s = ws.session(s0).expect("session");
        assert_eq!(s.context, None, "no session colour comes back");
        assert_eq!(s.layout.find_leaf(panes[2]).expect("pane c").context, None);
        assert_eq!(
            s.layout.find_leaf(panes[0]).expect("pane a").context,
            Some(ctx_tag(10.0)),
            "the siblings keep theirs"
        );
    }

    /// In a session of one pane, colouring the pane colours the session:
    /// the two are the same statement, and the collapse rule is what makes a
    /// pane split off later inherit the colour.
    #[test]
    fn colouring_the_only_pane_of_a_session_colours_the_session() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let only = ws.session(s0).expect("session").layout.focused();

        ws.set_pane_context(s0, only, Some(ctx_tag(200.0)))
            .expect("colour");

        let s = ws.session(s0).expect("session");
        assert_eq!(s.context, Some(ctx_tag(200.0)));
        assert_eq!(s.layout.find_leaf(only).expect("the pane").context, None);
    }

    /// Recolouring the only pane of a session that already has a colour goes
    /// all the way round: the session colour dissolves onto that pane, and the
    /// pane is then the whole session, so it folds straight back up.
    ///
    /// Found by the canonical-form invariant, which caught a normalizer that
    /// stopped after the dissolve and left the long form in place.
    #[test]
    fn recolouring_the_only_pane_replaces_the_session_colour() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let only = ws.session(s0).expect("session").layout.focused();
        ws.set_session_context(s0, Some(ctx_tag(10.0)))
            .expect("session colour");

        ws.set_pane_context(s0, only, Some(ctx_tag(200.0)))
            .expect("recolour");

        let s = ws.session(s0).expect("session");
        assert_eq!(s.context, Some(ctx_tag(200.0)));
        assert_eq!(s.layout.find_leaf(only).expect("the pane").context, None);
    }

    /// Closing the pane that disagreed leaves the rest in agreement, so the
    /// colour folds back into the session.
    #[test]
    fn closing_the_odd_pane_out_collapses_the_rest() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let panes = panes_of(&mut ws, s0, 3);
        ws.set_session_context(s0, Some(ctx_tag(10.0)))
            .expect("session colour");
        ws.set_pane_context(s0, panes[2], Some(ctx_tag(200.0)))
            .expect("diverge");

        ws.close_pane(s0, panes[2]).expect("close");

        let s = ws.session(s0).expect("session");
        assert_eq!(s.context, Some(ctx_tag(10.0)));
        assert!(s.layout.leaf_refs().iter().all(|l| l.context.is_none()));
    }

    /// A pane with no colour at all blocks the collapse: the panes do not
    /// agree, one of them is simply unclaimed.
    #[test]
    fn an_uncoloured_pane_blocks_the_collapse() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let panes = panes_of(&mut ws, s0, 3);
        ws.set_pane_context(s0, panes[0], Some(ctx_tag(10.0)))
            .expect("colour a");
        ws.set_pane_context(s0, panes[1], Some(ctx_tag(10.0)))
            .expect("colour b");

        let s = ws.session(s0).expect("session");
        assert_eq!(
            s.context, None,
            "the third pane has no colour, so there is nothing to fold up"
        );
        assert_eq!(
            s.layout.find_leaf(panes[0]).expect("pane a").context,
            Some(ctx_tag(10.0))
        );
    }
}
