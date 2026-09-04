//! The `Workspace` single source of truth and all its operations.

use crate::context::ContextTag;
use crate::ids::{IdSource, SessionId, WindowId};
use crate::session::Session;
use crate::session_model::PanedModel;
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
    /// These sessions' `zoomed` changed (to `Some` or to `None`); `focused`
    /// may have too.
    pub rezoom: Vec<SessionId>,
    /// These sessions' `layout.focused` changed with no structural change.
    pub refocus: Vec<SessionId>,
    /// The pane a split minted, with the session that owns it.
    pub new_pane: Option<(SessionId, PaneId)>,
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
    /// The session is zoomed and the op is not among the zoom-gate
    /// exceptions.
    #[error("session {0:?} is zoomed; its layout is frozen")]
    Zoomed(SessionId),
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
    /// When `profile` is `Some`, the initial pane is tagged with that profile
    /// name so the reconciler spawns its shell under the named profile.
    /// When `None`, the global `default_profile` is used.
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
        let layout = PanedModel::with_root_and_profile(self.ids.new_pane(), profile);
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
    /// When `profile` is `Some`, the new leaf is tagged with that profile name
    /// instead of inheriting the parent pane's profile. When `None`, the
    /// parent's profile is inherited (the previous default behavior).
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
        let id = self
            .sessions
            .get_mut(&session)
            .expect("presence checked above")
            .layout
            .split_with_id(pane, direction, new_id, profile)
            .expect("target is a present leaf, validated above");
        Ok(ChangeSummary {
            new_pane: Some((session, id)),
            relayout: vec![session],
            ..Default::default()
        })
    }

    /// Repositions `source` next to `target` within `session`. Delegates to
    /// `PanedModel::move_pane`. Refuses (no mutation) only on `source == target`,
    /// an unknown id, or fewer than two leaves.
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
        if s.layout.pane_count() < 2 {
            return Err(OpError::NoOp);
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

    /// Grafts every pane of `source` into `target_session` at
    /// `target_pane`/`quadrant`, then removes `source` (its window loses the
    /// tab — active reassigned per the active-tab rule, or the window removed if
    /// now empty). The caller has already pruned `source` to live panes; the op
    /// trusts its input tree. Conservation holds over the pane ids handed in.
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
        let subtree = {
            let target = self
                .sessions
                .get(&target_session)
                .ok_or(OpError::UnknownSession(target_session))?;
            if target.layout.find(target_pane).is_none() {
                return Err(OpError::UnknownPane(target_pane));
            }
            let src = self
                .sessions
                .get(&source)
                .expect("source presence checked above");
            let subtree = src.layout.root().clone();
            if !target.layout.can_insert_subtree(&subtree, target_pane) {
                return Err(OpError::InvalidSubtree);
            }
            subtree
        };

        // ---- commit: every refusal returned above; nothing below can fail ----
        let source_win = self
            .window_of(source)
            .expect("every session belongs to a window");
        self.sessions.remove(&source);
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
        Ok(summary)
    }

    /// Tears `pane` (a leaf) out of `session` into a new single-pane session
    /// inserted into `dest_window` at clamped `index`, made active. The pane id
    /// is preserved, so conservation holds. Refuses if `session` has one leaf.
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
        if s.layout.pane_count() < 2 {
            return Err(OpError::NoOp);
        }
        let dest_widx = self
            .window_index(dest_window)
            .ok_or(OpError::UnknownWindow(dest_window))?;

        // ---- commit ----
        let new_sid = self.ids.new_session();
        {
            let s = self.sessions.get_mut(&session).expect("validated present");
            s.layout.close(pane);
        }
        self.sessions
            .insert(new_sid, Session::new(new_sid, PanedModel::with_root(pane)));
        self.windows[dest_widx].insert_session(new_sid, index);
        Ok(ChangeSummary {
            created_sessions: vec![new_sid],
            relayout: vec![session],
            restrip: vec![dest_window],
            ..Default::default()
        })
    }

    /// Moves `session` to `dest_window` at `index`. A same-window move is a pure
    /// reorder (clamp `[0, len-1]`; refuse if the target equals the current
    /// position). A cross-window move removes it from its window (source active
    /// reassigned per the active-tab reassignment rule, or source window removed
    /// if now empty) and inserts it (clamp `[0, len]`), made active.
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
            return Ok(ChangeSummary {
                relayout: vec![session],
                ..Default::default()
            });
        }
        self.remove_session_cascade(session)
    }

    /// Removes an entire session, cascading window/active bookkeeping.
    pub fn close_session(&mut self, session: SessionId) -> Result<ChangeSummary, OpError> {
        if self.window_of(session).is_none() {
            return Err(OpError::UnknownSession(session));
        }
        self.remove_session_cascade(session)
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

    /// Shared tail for the two session-removing closes: drop the session, then
    /// remove it from its window (reassigning active or removing the window).
    fn remove_session_cascade(&mut self, session: SessionId) -> Result<ChangeSummary, OpError> {
        let widx = self
            .window_of(session)
            .expect("caller verified the session exists");
        self.sessions.remove(&session);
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
        Ok(summary)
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
        s.layout.set_context(pane, context);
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

    /// Structural equality: window order, and for each window its `sessions`
    /// order + `active`; and for each session its layout (`structurally_eq`,
    /// focus and leaf contexts included), metadata, context and zoomed.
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
                        || sa.zoomed != sb.zoomed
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

    /// A tag with a NaN hue — never storable.
    fn nan_tag() -> ContextTag {
        ctx_tag(f32::NAN)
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
        assert!(s.rezoom.is_empty());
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
        assert!(OpError::Zoomed(sid).to_string().contains("zoomed"));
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
        f.sessions.get_mut(&sid).unwrap().zoomed = Some(pane);
        assert!(!base.structurally_eq(&f), "zoomed change detected");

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
        let mut ws = Workspace::new(IdSource::counter());
        let w = ws.windows[0].id;
        ws.new_session_in_window(w, 1, None).expect("tab");
        let sid = ws.windows[0].sessions[0];
        let pane = ws.session(sid).unwrap().layout.focused();
        ws.split_pane(sid, pane, SplitDirection::Vertical, None)
            .expect("split");
        let json = serde_json::to_string(&ws).expect("serialize");
        let back: Workspace = serde_json::from_str(&json).expect("deserialize");
        assert!(ws.structurally_eq(&back), "serde must preserve structure");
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
    fn session_absorbs_pane_context() {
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
    fn set_session_context_none_leaves_pane_contexts_untouched_and_noops_when_none() {
        let mut ws = Workspace::new(IdSource::counter());
        let s0 = ws.windows()[0].sessions[0];
        let a = ws.session(s0).unwrap().layout.focused();
        assert_eq!(ws.set_session_context(s0, None), Err(OpError::NoOp));
        ws.set_session_context(s0, Some(ctx_tag(25.0))).unwrap();
        ws.set_pane_context(s0, a, Some(ctx_tag(145.0))).unwrap();
        ws.set_session_context(s0, None).expect("clear");
        assert_eq!(
            ws.session(s0).unwrap().layout.find_leaf(a).unwrap().context,
            Some(ctx_tag(145.0)),
            "clearing the session context never touches pane contexts"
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
    fn set_pane_context_allowed_under_a_session_context_and_shadows_it() {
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
        assert_eq!(summary.recontext_panes, vec![(s0, b)]);
        let s = ws.session(s0).unwrap();
        let view = s.context_view();
        assert!(view.session.is_some(), "session-wide indicator stays");
        assert!(matches!(
            view.panes[0].1,
            crate::context::ResolvedContext::Session(_)
        ));
        assert!(matches!(
            view.panes[1].1,
            crate::context::ResolvedContext::Pane(_)
        ));
    }

    // `DragQuadrant` and `SplitDirection` are already imported by the split-op
    // test block; `IdSource` by the lifecycle test block. Only `proptest` is new.
    use proptest::prelude::*;

    /// A generated command; selectors are resolved modulo the live collections.
    #[derive(Debug, Clone)]
    enum GenOp {
        NewWindow,
        NewSessionInWindow(usize, usize),
        Split(usize, usize, bool),
        MovePaneWithin(usize, usize, usize, DragQuadrant),
        Graft(usize, usize, usize, DragQuadrant),
        TearOffPane(usize, usize, usize, usize),
        MoveSession(usize, usize, usize),
        TearOffSession(usize),
        ClosePane(usize, usize),
        CloseSession(usize),
        CloseWindow(usize),
        SetTitle(usize),
        SetContext(usize),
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
        // the interesting multi-window / multi-session / multi-pane shapes that
        // exercise graft, cross-window moves, and tear-offs. Creation ops carry
        // the heaviest weight; the close ops keep a small but non-zero weight so
        // the non-mutating-refusal and cascade paths stay covered without
        // collapsing most sequences to the empty quit state.
        prop_oneof![
            4 => Just(GenOp::NewWindow),
            5 => (0usize..6, 0usize..6).prop_map(|(w, i)| GenOp::NewSessionInWindow(w, i)),
            6 => (0usize..6, 0usize..6, any::<bool>()).prop_map(|(s, p, v)| GenOp::Split(s, p, v)),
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
            1 => (0usize..6).prop_map(GenOp::SetContext),
        ]
    }

    /// The five move variants only — for conservation.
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

    /// Resolves a `GenOp`'s selectors against the live workspace and runs the
    /// corresponding real operation. Refusals bubble up (they are valid).
    fn apply(ws: &mut Workspace, op: &GenOp) -> Result<ChangeSummary, OpError> {
        let sids = ws.session_ids();
        let wids: Vec<WindowId> = ws.windows().iter().map(|w| w.id).collect();
        match op.clone() {
            GenOp::NewWindow => ws.new_window(),
            GenOp::NewSessionInWindow(w, i) => match pick(&wids, w) {
                Some(wid) => ws.new_session_in_window(wid, i, None),
                None => Err(OpError::NoOp),
            },
            GenOp::Split(s, p, v) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let panes = ws
                    .session(sid)
                    .map(|x| x.layout.leaves())
                    .unwrap_or_default();
                let pane = pick(&panes, p).ok_or(OpError::NoOp)?;
                let dir = if v {
                    SplitDirection::Vertical
                } else {
                    SplitDirection::Horizontal
                };
                ws.split_pane(sid, pane, dir, None)
            }
            GenOp::MovePaneWithin(s, a, b, q) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let panes = ws
                    .session(sid)
                    .map(|x| x.layout.leaves())
                    .unwrap_or_default();
                let src = pick(&panes, a).ok_or(OpError::NoOp)?;
                let tgt = pick(&panes, b).ok_or(OpError::NoOp)?;
                ws.move_pane_within(sid, src, tgt, q)
            }
            GenOp::Graft(a, b, c, q) => {
                let src = pick(&sids, a).ok_or(OpError::NoOp)?;
                let tgt = pick(&sids, b).ok_or(OpError::NoOp)?;
                let panes = ws
                    .session(tgt)
                    .map(|x| x.layout.leaves())
                    .unwrap_or_default();
                let tp = pick(&panes, c).ok_or(OpError::NoOp)?;
                ws.graft_session_into_pane(src, tgt, tp, q)
            }
            GenOp::TearOffPane(s, p, w, i) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let panes = ws
                    .session(sid)
                    .map(|x| x.layout.leaves())
                    .unwrap_or_default();
                let pane = pick(&panes, p).ok_or(OpError::NoOp)?;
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
                let panes = ws
                    .session(sid)
                    .map(|x| x.layout.leaves())
                    .unwrap_or_default();
                let pane = pick(&panes, p).ok_or(OpError::NoOp)?;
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
            GenOp::SetContext(s) => {
                let sid = pick(&sids, s).ok_or(OpError::NoOp)?;
                let ctx = crate::context::ContextTag {
                    color: crate::context::ContextColorSpec::Harmonized {
                        hue: 25.0,
                        chroma: 48.0,
                    },
                };
                ws.set_session_context(sid, Some(ctx))
            }
        }
    }

    /// Builds a workspace by folding a generated command sequence over a
    /// non-trivial seed (refusals are ignored — they keep the state valid).
    ///
    /// The seed grows the fresh single-pane workspace into two windows, the
    /// first holding two sessions and a two-pane layout, so even a short or
    /// empty command sequence starts from a shape that exercises graft,
    /// cross-window `move_session_to_window`, and tear-offs. Folded ops may
    /// still tear this down (that is how refusals and cascade removals stay
    /// covered), but the large majority of outputs remain non-trivial.
    fn build_workspace(ops: &[GenOp]) -> Workspace {
        let mut ws = Workspace::new(IdSource::counter());
        let w0 = ws.windows()[0].id;
        let s0 = ws.windows()[0].sessions[0];
        let p0 = ws
            .session(s0)
            .expect("seed session present")
            .layout
            .focused();
        let _ = ws.split_pane(s0, p0, SplitDirection::Horizontal, None);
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
            if apply(&mut ws, &op).is_err() {
                prop_assert!(
                    ws.structurally_eq(&before),
                    "a refused op must leave the workspace structurally equal"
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

    /// Asserts every structural invariant. Tolerates zero windows (the valid
    /// quit state).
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
        }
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
}
