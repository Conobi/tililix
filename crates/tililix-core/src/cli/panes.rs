//! The `list panes` document: built by the instance, rendered by the client,
//! which also derives `list tabs` from it.
//!
//! The JSON forms are `--json`'s output and are unstable in v1 (no schema promise).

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

/// One tab of `list tabs --json`: the tab rows of every window, flattened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabRow {
    pub window: u32,
    pub window_active: bool,
    pub tab: u32,
    pub title: String,
    /// The tab shown in its window.
    pub active: bool,
    pub panes: usize,
    /// The number of the pane with the tab's focus.
    pub focused_pane: Option<u32>,
}

/// Every tab of `list`, in window then tab order.
pub fn tab_rows(list: &PaneList) -> Vec<TabRow> {
    list.windows
        .iter()
        .flat_map(|window| {
            window.tabs.iter().map(|tab| TabRow {
                window: window.number,
                window_active: window.active,
                tab: tab.number,
                title: tab.title.clone(),
                active: tab.active,
                panes: tab.panes.len(),
                focused_pane: tab.panes.iter().find(|p| p.focused).map(|p| p.pane),
            })
        })
        .collect()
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

/// The human `list tabs` text: `render` without the pane rows, each tab
/// with its pane count and focused pane.
pub fn render_tabs(list: &PaneList) -> String {
    let mut out = String::new();
    for window in &list.windows {
        out += &format!(
            "window {}{}\n",
            window.number,
            if window.active { " (active)" } else { "" }
        );
        for tab in &window.tabs {
            let count = tab.panes.len();
            let focused = tab
                .panes
                .iter()
                .find(|p| p.focused)
                .map_or_else(String::new, |p| format!(", pane {} focused", p.pane));
            out += &format!(
                "  tab {} \"{}\"{}  {count} pane{}{focused}\n",
                tab.number,
                quoted(&tab.title),
                if tab.active { " (active)" } else { "" },
                if count == 1 { "" } else { "s" },
            );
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
    fn tabs_output_has_no_pane_rows() {
        let mut list = sample("logs");
        list.windows[0].tabs.push(TabEntry {
            number: 2,
            title: "zsh".into(),
            active: false,
            panes: vec![PaneEntry {
                pane: 7,
                focused: true,
                profile: "Default".into(),
                maximized: false,
            }],
        });
        assert_eq!(
            render_tabs(&list),
            "window 1 (active)\n  tab 1 \"logs\" (active)  2 panes, pane 3 focused\n  tab 2 \"zsh\"  1 pane, pane 7 focused\n"
        );
        assert!(render_tabs(&sample("\x1b[2J")).contains("tab 1 \"\\x1b[2J\""));
    }

    #[test]
    fn tab_rows_flatten_every_window() {
        let mut list = sample("logs");
        list.windows.push(WindowEntry {
            number: 2,
            active: false,
            tabs: vec![TabEntry {
                number: 1,
                title: "b".into(),
                active: true,
                panes: Vec::new(),
            }],
        });
        let rows = tab_rows(&list);
        assert_eq!(
            rows[0],
            TabRow {
                window: 1,
                window_active: true,
                tab: 1,
                title: "logs".into(),
                active: true,
                panes: 2,
                focused_pane: Some(3),
            }
        );
        assert_eq!((rows[1].window, rows[1].tab, rows[1].panes), (2, 1, 0));
        assert_eq!(rows[1].focused_pane, None);
        assert_eq!(rows.len(), 2);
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
