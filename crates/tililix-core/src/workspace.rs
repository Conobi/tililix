//! The `Workspace` single source of truth and all its operations.

use crate::ids::{SessionId, WindowId};
use crate::types::PaneId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// What the view must re-render after an operation. The view re-reads only the
/// named sessions' layouts and named windows' tab strips; scalar results (a
/// split's new pane) are read from here, never returned separately.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ChangeSummary {
    /// Windows to build a shell for.
    pub created_windows: Vec<WindowId>,
    /// Windows to tear down (an empty workspace may quit).
    pub removed_windows: Vec<WindowId>,
    /// Sessions (tabs) to build.
    pub created_sessions: Vec<SessionId>,
    /// Sessions (tabs) to remove; terminals were already reparented.
    pub removed_sessions: Vec<SessionId>,
    /// Sessions whose pane tree changed → reconcile the layout.
    pub relayout: Vec<SessionId>,
    /// Windows whose tab order and/or `active` changed → reconcile the strip.
    pub restrip: Vec<WindowId>,
    /// Sessions whose `custom_title` override changed.
    pub retitle: Vec<SessionId>,
    /// The new pane id minted by a split.
    pub new_pane: Option<PaneId>,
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(s.new_pane, None);
    }

    #[test]
    fn op_error_displays_a_reason() {
        assert_eq!(OpError::SelfTarget.to_string(), "operation target is its own source");
        assert!(!OpError::NoOp.to_string().is_empty());
        assert!(!OpError::InvalidSubtree.to_string().is_empty());
    }
}
