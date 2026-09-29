//! The `list panes` document: built by the instance, rendered by the client,
//! which also derives `list tabs` from it.
//!
//! The JSON forms are `--json`'s output and are unstable in v1 (no schema promise).

use serde::{Deserialize, Serialize};

use super::offline::escape_controls;
use super::style::{Paint, DIM, GOOD, STRONG, TITLE, WARNING};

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

/// ` (label)` in the state-marker style when `on`, else nothing.
fn marker(paint: Paint, on: bool, label: &str) -> String {
    if on {
        format!(" {}", paint.paint(GOOD, format!("({label})")))
    } else {
        String::new()
    }
}

/// `window N (active)`, the head of a window's block.
fn window_line(paint: Paint, window: &WindowEntry) -> String {
    format!(
        "{}{}\n",
        paint.paint(STRONG, format!("window {}", window.number)),
        marker(paint, window.active, "active")
    )
}

/// `tab N "title" (active)`, without the newline.
fn tab_head(paint: Paint, tab: &TabEntry) -> String {
    format!(
        "{} \"{}\"{}",
        paint.paint(STRONG, format!("tab {}", tab.number)),
        paint.paint(TITLE, quoted(&tab.title)),
        marker(paint, tab.active, "active")
    )
}

/// The human `list panes` text. Every string has its control characters
/// escaped, so listing cannot write escape sequences to the caller's terminal.
pub fn render(list: &PaneList, paint: Paint) -> String {
    let mut out = String::new();
    for window in &list.windows {
        out += &window_line(paint, window);
        for tab in &window.tabs {
            out += &format!("  {}\n", tab_head(paint, tab));
            for pane in &tab.panes {
                // Padded on the plain width, so styles do not shift the column.
                let head = format!("pane {}", pane.pane);
                let focused = if pane.focused { " (focused)" } else { "" };
                let pad = " ".repeat(18usize.saturating_sub(head.len() + focused.len()));
                let maximized = if pane.maximized {
                    format!("  {}", paint.paint(WARNING, "maximized"))
                } else {
                    String::new()
                };
                out += &format!(
                    "    {head}{}{pad}{}{maximized}\n",
                    marker(paint, pane.focused, "focused"),
                    paint.paint(DIM, format!("profile {}", escape_controls(&pane.profile))),
                );
            }
        }
    }
    out
}

/// The human `list tabs` text: `render` without the pane rows, each tab
/// with its pane count and focused pane.
pub fn render_tabs(list: &PaneList, paint: Paint) -> String {
    let mut out = String::new();
    for window in &list.windows {
        out += &window_line(paint, window);
        for tab in &window.tabs {
            let count = tab.panes.len();
            let focused = tab
                .panes
                .iter()
                .find(|p| p.focused)
                .map_or_else(String::new, |p| format!(", pane {} focused", p.pane));
            let summary = format!("{count} pane{}{focused}", if count == 1 { "" } else { "s" });
            out += &format!(
                "  {}  {}\n",
                tab_head(paint, tab),
                paint.paint(DIM, summary)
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
            render(&sample("logs"), Paint::PLAIN),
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
            render_tabs(&list, Paint::PLAIN),
            "window 1 (active)\n  tab 1 \"logs\" (active)  2 panes, pane 3 focused\n  tab 2 \"zsh\"  1 pane, pane 7 focused\n"
        );
        assert!(render_tabs(&sample("\x1b[2J"), Paint::PLAIN).contains("tab 1 \"\\x1b[2J\""));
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
    fn colour_keeps_the_columns_and_marks_the_states() {
        let plain = render(&sample("logs"), Paint::PLAIN);
        let styled = render(&sample("logs"), Paint::new(true));
        let strip = |s: &str| {
            let mut out = String::new();
            let mut chars = s.chars();
            while let Some(c) = chars.next() {
                if c == '\x1b' {
                    chars.by_ref().find(|c| *c == 'm');
                } else {
                    out.push(c);
                }
            }
            out
        };
        assert_eq!(strip(&styled), plain);
        assert!(
            styled.contains("\x1b[1m\x1b[32m(focused)\x1b[0m"),
            "{styled}"
        );
        assert!(styled.contains("\x1b[2mprofile Ops\x1b[0m"), "{styled}");
        assert_eq!(
            strip(&render_tabs(&sample("logs"), Paint::new(true))),
            render_tabs(&sample("logs"), Paint::PLAIN)
        );
    }

    #[test]
    fn titles_cannot_inject_escape_sequences() {
        assert!(render(&sample("\x1b[2J"), Paint::PLAIN).contains("tab 1 \"\\x1b[2J\""));
    }

    #[test]
    fn quotes_and_backslashes_in_titles_are_escaped() {
        assert!(render(&sample(r#"a"b\x1b"#), Paint::PLAIN).contains(r#"tab 1 "a\"b\\x1b""#));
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
