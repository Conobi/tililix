//! A tab: one pane-tree layout plus its typed, extensible metadata.

use crate::context::ContextTag;
use crate::ids::TabId;
use crate::paned_model::PanedModel;
use crate::types::PaneId;
use serde::{Deserialize, Serialize};

/// Longest tab title, in Unicode scalar values (not bytes).
pub const MAX_TITLE_CHARS: usize = 128;

/// Why a typed tab title was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TitleError {
    #[error("the title contains control characters")]
    Control,
    #[error("the title is longer than {MAX_TITLE_CHARS} characters")]
    TooLong,
}

/// Applies the tab title rules shared by the CLI, D-Bus and the rename
/// popover: trimmed, blank means "clear the title" (`None`), control
/// characters refused (they would be drawn or leak escape sequences into
/// `list`), at most [`MAX_TITLE_CHARS`] characters after trimming.
///
/// # Errors
///
/// [`TitleError`] when the trimmed title breaks a rule.
pub fn check_title(raw: &str) -> Result<Option<String>, TitleError> {
    let title = raw.trim();
    if title.chars().any(char::is_control) {
        return Err(TitleError::Control);
    }
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(TitleError::TooLong);
    }
    Ok((!title.is_empty()).then(|| title.to_owned()))
}

/// Per-tab attributes, following the override pattern
/// `effective = override ?? default`. `custom_title` is the first field; a
/// future `theme_override` slots in identically.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TabMetadata {
    /// The user's title override. `None` means the view supplies the live
    /// OSC-derived auto-title.
    pub custom_title: Option<String>,
}

impl TabMetadata {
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

/// A tab pairs a GTK-free pane layout with its metadata, grouping context
/// and maximize target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    /// This tab's stable identifier.
    pub id: TabId,
    /// The pane tree (structure + focus).
    pub layout: PanedModel,
    /// Typed per-tab attributes.
    pub meta: TabMetadata,
    /// Tab-level (grouping) context. Setting it absorbs every pane
    /// context. `None` = no tab-wide indicator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextTag>,
    /// The pane shown alone while the tab is maximized. Always a live leaf
    /// of `layout` and always the focused leaf. Declared last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximized: Option<PaneId>,
}

impl Tab {
    /// Creates a tab with the given id and layout, default metadata, no
    /// context and no maximized pane.
    pub fn new(id: TabId, layout: PanedModel) -> Self {
        Self {
            id,
            layout,
            meta: TabMetadata::default(),
            context: None,
            maximized: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::TabId;
    use crate::paned_model::PanedModel;
    use crate::types::PaneId;

    #[test]
    fn titles_are_trimmed_and_blank_means_clear() {
        assert_eq!(check_title("  logs \t"), Ok(Some("logs".into())));
        assert_eq!(check_title(""), Ok(None));
        assert_eq!(
            check_title(" \n\t "),
            Ok(None),
            "trimmed before the control check"
        );
        assert_eq!(
            check_title("a b"),
            Ok(Some("a b".into())),
            "inner spaces kept"
        );
    }

    #[test]
    fn titles_refuse_control_characters() {
        for bad in [
            "lo\x1b]0;x\x07gs",
            "a\nb",
            "a\tb",
            "x\u{9b}y",
            "x\u{7f}",
            "x\0",
        ] {
            assert_eq!(check_title(bad), Err(TitleError::Control), "{bad:?}");
        }
    }

    #[test]
    fn titles_are_limited_in_characters_not_bytes() {
        let at_limit = "é".repeat(MAX_TITLE_CHARS);
        assert_eq!(check_title(&at_limit), Ok(Some(at_limit.clone())));
        assert_eq!(
            check_title(&"a".repeat(MAX_TITLE_CHARS + 1)),
            Err(TitleError::TooLong)
        );
        let padded = format!("  {}  ", "a".repeat(MAX_TITLE_CHARS));
        assert!(check_title(&padded).is_ok(), "padding does not count");
    }

    #[test]
    fn metadata_defaults_to_no_custom_title() {
        assert_eq!(TabMetadata::default().custom_title, None);
    }

    #[test]
    fn set_custom_title_normalizes_blank_to_none_but_keeps_padding() {
        let mut m = TabMetadata::default();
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
        let mut m = TabMetadata::default();
        assert_eq!(m.effective_title("auto"), "auto");
        m.set_custom_title(Some("custom".to_string()));
        assert_eq!(m.effective_title("auto"), "custom");
    }

    #[test]
    fn tab_new_starts_with_default_metadata() {
        let tid = TabId(uuid::Uuid::from_u128(1));
        let s = Tab::new(tid, PanedModel::with_root(PaneId(uuid::Uuid::from_u128(2))));
        assert_eq!(s.id, tid);
        assert_eq!(s.meta.custom_title, None);
        assert_eq!(s.layout.pane_count(), 1);
    }

    #[test]
    fn tab_defaults_to_no_context() {
        let layout = PanedModel::with_root(PaneId(uuid::Uuid::from_u128(10)));
        let tab = Tab::new(TabId(uuid::Uuid::from_u128(11)), layout);
        assert!(tab.context.is_none());
    }

    #[test]
    fn tab_context_serializes() {
        use crate::context::ContextColorSpec;

        let layout = PanedModel::with_root(PaneId(uuid::Uuid::from_u128(20)));
        let mut tab = Tab::new(TabId(uuid::Uuid::from_u128(21)), layout);
        tab.context = Some(ContextTag {
            color: ContextColorSpec::Harmonized {
                hue: 25.0,
                chroma: 48.0,
            },
        });
        let json = serde_json::to_string(&tab).unwrap();
        let back: Tab = serde_json::from_str(&json).unwrap();
        assert_eq!(tab.context, back.context);
    }

    #[test]
    fn tab_new_starts_unmaximized() {
        let layout = PanedModel::with_root(PaneId(uuid::Uuid::from_u128(30)));
        let s = Tab::new(TabId(uuid::Uuid::from_u128(31)), layout);
        assert_eq!(s.maximized, None);
    }

    #[test]
    fn tab_with_all_new_fields_none_serializes_as_before() {
        let pane = PaneId(uuid::Uuid::from_u128(40));
        let s = Tab::new(
            TabId(uuid::Uuid::from_u128(41)),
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
    fn old_format_tab_file_loads_with_maximized_and_leaf_context_defaulting_to_none() {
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
        let s: Tab = serde_json::from_str(json).unwrap();
        assert_eq!(s.maximized, None);
        assert_eq!(s.context, None);
        assert!(s.layout.leaf_refs().iter().all(|l| l.context.is_none()));
        assert_eq!(s.layout.pane_count(), 2);
    }

    #[test]
    fn tab_maximized_round_trips() {
        let pane = PaneId(uuid::Uuid::from_u128(60));
        let mut s = Tab::new(
            TabId(uuid::Uuid::from_u128(61)),
            PanedModel::with_root(pane),
        );
        s.maximized = Some(pane);
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"maximized\""));
        let back: Tab = serde_json::from_str(&json).unwrap();
        assert_eq!(back.maximized, Some(pane));
        assert_eq!(back, s);
    }
}
