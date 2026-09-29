//! The `list panes` document: built by the instance, rendered by the client.
//!
//! The JSON form is `--json`'s output and is unstable in v1 (no schema promise).

use serde::{Deserialize, Serialize};

use super::offline::escape_controls;

/// Every window in model order; `active` marks the most recently active one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneList {
    pub windows: Vec<WindowEntry>,
}

/// A window by position (windows have no public ids in v1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowEntry {
    pub number: u32,
    pub active: bool,
    pub tabs: Vec<TabEntry>,
}

/// A tab by position in its window, with the title it shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabEntry {
    pub number: u32,
    pub title: String,
    pub active: bool,
    pub panes: Vec<PaneEntry>,
}

/// A pane by its public number, in tree order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneEntry {
    pub pane: u32,
    pub focused: bool,
    pub profile: String,
    pub maximized: bool,
}

/// A title for inside `"…"`: backslashes and quotes are backslash-escaped
/// first, so a title cannot fake the end of its quotes or an escape.
fn quoted(title: &str) -> String {
    escape_controls(&title.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The human `list panes` text. Every string has its control characters
/// escaped, so listing cannot write escape sequences to the caller's terminal.
pub fn render(list: &PaneList) -> String {
    let mark = |on: bool, text: &'static str| if on { text } else { "" };
    let mut out = String::new();
    for window in &list.windows {
        out += &format!(
            "window {}{}\n",
            window.number,
            mark(window.active, " (active)")
        );
        for tab in &window.tabs {
            out += &format!(
                "  tab {} \"{}\"{}\n",
                tab.number,
                quoted(&tab.title),
                mark(tab.active, " (active)")
            );
            for pane in &tab.panes {
                let head = format!("pane {}{}", pane.pane, mark(pane.focused, " (focused)"));
                out += &format!(
                    "    {head:<18}profile {}{}\n",
                    escape_controls(&pane.profile),
                    mark(pane.maximized, "  maximized")
                );
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(title: &str) -> PaneList {
        PaneList {
            windows: vec![WindowEntry {
                number: 1,
                active: true,
                tabs: vec![TabEntry {
                    number: 1,
                    title: title.into(),
                    active: true,
                    panes: vec![
                        PaneEntry {
                            pane: 3,
                            focused: true,
                            profile: "Default".into(),
                            maximized: false,
                        },
                        PaneEntry {
                            pane: 5,
                            focused: false,
                            profile: "Ops".into(),
                            maximized: true,
                        },
                    ],
                }],
            }],
        }
    }

    #[test]
    fn human_output_matches_the_documented_layout() {
        assert_eq!(
            render(&sample("logs")),
            "window 1 (active)\n  tab 1 \"logs\" (active)\n    pane 3 (focused)  profile Default\n    pane 5            profile Ops  maximized\n"
        );
    }

    #[test]
    fn titles_cannot_inject_escape_sequences() {
        assert!(render(&sample("\x1b[2J")).contains("tab 1 \"\\x1b[2J\""));
    }

    #[test]
    fn quotes_and_backslashes_in_titles_are_escaped() {
        assert!(render(&sample(r#"a"b\x1b"#)).contains(r#"tab 1 "a\"b\\x1b""#));
    }

    #[test]
    fn the_json_document_round_trips() {
        let json = serde_json::to_string(&sample("logs")).expect("serialize");
        assert_eq!(
            serde_json::from_str::<PaneList>(&json).expect("parse"),
            sample("logs")
        );
    }
}
