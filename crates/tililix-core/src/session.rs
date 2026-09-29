//! A session: one pane-tree layout plus its typed, extensible metadata.

use crate::context::ContextTag;
use crate::ids::SessionId;
use crate::session_model::PanedModel;
use crate::types::PaneId;
use serde::{Deserialize, Serialize};

/// Per-session attributes, following the override pattern
/// `effective = override ?? default`. `custom_title` is the first field; a
/// future `theme_override` slots in identically.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionMetadata {
    /// The user's title override. `None` means the view supplies the live
    /// OSC-derived auto-title.
    pub custom_title: Option<String>,
}

impl SessionMetadata {
    /// Sets the title override, normalizing an empty/whitespace-only string to
    /// `None`. Non-blank input is stored verbatim (arbitrary unicode, padding
    /// included).
    pub fn set_custom_title(&mut self, title: Option<String>) {
        self.custom_title = title.filter(|t| !t.trim().is_empty());
    }

    /// Resolves the displayed title: the override if set, else `auto`.
    pub fn effective_title(&self, auto: &str) -> String {
        self.custom_title
            .clone()
            .unwrap_or_else(|| auto.to_string())
    }
}

/// A session pairs a GTK-free pane layout with its metadata, grouping context
/// and maximize target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    /// This session's stable identifier.
    pub id: SessionId,
    /// The pane tree (structure + focus).
    pub layout: PanedModel,
    /// Typed per-session attributes.
    pub meta: SessionMetadata,
    /// Session-level (grouping) context. Setting it absorbs every pane
    /// context. `None` = no session-wide indicator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextTag>,
    /// The pane shown alone while the session is maximized. Always a live leaf
    /// of `layout` and always the focused leaf. Declared last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximized: Option<PaneId>,
}

impl Session {
    /// Creates a session with the given id and layout, default metadata, no
    /// context and no maximized pane.
    pub fn new(id: SessionId, layout: PanedModel) -> Self {
        Self {
            id,
            layout,
            meta: SessionMetadata::default(),
            context: None,
            maximized: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::SessionId;
    use crate::session_model::PanedModel;
    use crate::types::PaneId;

    #[test]
    fn metadata_defaults_to_no_custom_title() {
        assert_eq!(SessionMetadata::default().custom_title, None);
    }

    #[test]
    fn set_custom_title_normalizes_blank_to_none_but_keeps_padding() {
        let mut m = SessionMetadata::default();
        m.set_custom_title(Some("  ".to_string()));
        assert_eq!(m.custom_title, None, "whitespace-only normalizes away");
        m.set_custom_title(Some(String::new()));
        assert_eq!(m.custom_title, None, "empty normalizes away");
        m.set_custom_title(Some("  hi  ".to_string()));
        assert_eq!(
            m.custom_title,
            Some("  hi  ".to_string()),
            "non-blank kept verbatim"
        );
        m.set_custom_title(None);
        assert_eq!(m.custom_title, None);
    }

    #[test]
    fn effective_title_prefers_the_override() {
        let mut m = SessionMetadata::default();
        assert_eq!(m.effective_title("auto"), "auto");
        m.set_custom_title(Some("custom".to_string()));
        assert_eq!(m.effective_title("auto"), "custom");
    }

    #[test]
    fn session_new_starts_with_default_metadata() {
        let sid = SessionId(uuid::Uuid::from_u128(1));
        let s = Session::new(sid, PanedModel::with_root(PaneId(uuid::Uuid::from_u128(2))));
        assert_eq!(s.id, sid);
        assert_eq!(s.meta.custom_title, None);
        assert_eq!(s.layout.pane_count(), 1);
    }

    #[test]
    fn session_defaults_to_no_context() {
        let layout = PanedModel::with_root(PaneId(uuid::Uuid::from_u128(10)));
        let session = Session::new(SessionId(uuid::Uuid::from_u128(11)), layout);
        assert!(session.context.is_none());
    }

    #[test]
    fn session_context_serializes() {
        use crate::context::ContextColorSpec;

        let layout = PanedModel::with_root(PaneId(uuid::Uuid::from_u128(20)));
        let mut session = Session::new(SessionId(uuid::Uuid::from_u128(21)), layout);
        session.context = Some(ContextTag {
            color: ContextColorSpec::Harmonized {
                hue: 25.0,
                chroma: 48.0,
            },
        });
        let json = serde_json::to_string(&session).unwrap();
        let back: Session = serde_json::from_str(&json).unwrap();
        assert_eq!(session.context, back.context);
    }

    #[test]
    fn session_new_starts_unmaximized() {
        let layout = PanedModel::with_root(PaneId(uuid::Uuid::from_u128(30)));
        let s = Session::new(SessionId(uuid::Uuid::from_u128(31)), layout);
        assert_eq!(s.maximized, None);
    }

    #[test]
    fn session_with_all_new_fields_none_serializes_as_before() {
        let pane = PaneId(uuid::Uuid::from_u128(40));
        let s = Session::new(
            SessionId(uuid::Uuid::from_u128(41)),
            PanedModel::with_root(pane),
        );
        let json = serde_json::to_value(&s).unwrap();
        let expected = serde_json::json!({
            "id": "00000000-0000-0000-0000-000000000029",
            "layout": {
                "root": { "type": "terminal", "id": pane.to_string() },
                "focused": pane.to_string()
            },
            "meta": { "custom_title": null }
        });
        assert_eq!(
            json, expected,
            "no `context`, no `maximized`, no leaf `context` key"
        );
    }

    #[test]
    fn old_format_session_file_loads_with_maximized_and_leaf_context_defaulting_to_none() {
        let json = r#"{
            "id": "00000000-0000-0000-0000-000000000051",
            "layout": {
                "root": {
                    "type": "split", "direction": "horizontal", "ratio": 0.5,
                    "first": { "type": "terminal", "id": "00000000-0000-0000-0000-000000000052", "profile": "dev" },
                    "second": { "type": "terminal", "id": "00000000-0000-0000-0000-000000000053" }
                },
                "focused": "00000000-0000-0000-0000-000000000053"
            },
            "meta": { "custom_title": null }
        }"#;
        let s: Session = serde_json::from_str(json).unwrap();
        assert_eq!(s.maximized, None);
        assert_eq!(s.context, None);
        assert!(s.layout.leaf_refs().iter().all(|l| l.context.is_none()));
        assert_eq!(s.layout.pane_count(), 2);
    }

    #[test]
    fn session_maximized_round_trips() {
        let pane = PaneId(uuid::Uuid::from_u128(60));
        let mut s = Session::new(
            SessionId(uuid::Uuid::from_u128(61)),
            PanedModel::with_root(pane),
        );
        s.maximized = Some(pane);
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"maximized\""));
        let back: Session = serde_json::from_str(&json).unwrap();
        assert_eq!(back.maximized, Some(pane));
        assert_eq!(back, s);
    }
}
