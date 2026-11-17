//! Keyboard shortcuts dialog built from the live keybind table: a search
//! field over the sections, laid out in two columns when the dialog is wide.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_core::{
    action_registry, ActionMeta, ActionSection, Key, KeyCombo, KeyModifiers, KeybindTable, NamedKey,
};
use tililix_i18n::{pgettext, pgettext_noop, Msg};

/// One row of the dialog: the label (`.tr()` at the display) and its combos,
/// the shown one first, one line each.
pub(crate) struct ShortcutEntry {
    pub(crate) label: Msg,
    pub(crate) combos: Vec<KeyCombo>,
    /// For a row standing for a family of actions ("Switch to Tab 1–9"):
    /// the text drawn in place of the key.
    pub(crate) key_text: Option<&'static str>,
    /// What a key search matches: every member's combo for a family row,
    /// else `combos`.
    pub(crate) searched: Vec<KeyCombo>,
    display_order: u16,
}

/// Actions shown as one row, their key replaced by `key_text`, while every
/// member is bound once, on its default key, with the same modifiers;
/// otherwise each member keeps its own row.
struct Family {
    /// Each member with its default key, in `key_text`'s order.
    members: Vec<(String, Key)>,
    label: Msg,
    key_text: &'static str,
    section: ActionSection,
    display_order: u16,
}

/// The families of [`Family`]: tabs 1–9, pane focus and pane resize.
fn families() -> Vec<Family> {
    let arrows = |prefix: &str| {
        [
            ("left", NamedKey::Left),
            ("right", NamedKey::Right),
            ("up", NamedKey::Up),
            ("down", NamedKey::Down),
        ]
        .into_iter()
        .map(|(side, key)| (format!("{prefix}{side}"), Key::Named(key)))
        .collect()
    };
    vec![
        Family {
            members: (1..=9u8)
                .map(|n| {
                    (
                        format!("win.switch-tab-{n}"),
                        Key::Char(char::from(b'0' + n)),
                    )
                })
                .collect(),
            // Translators: [row-title] Keyboard Shortcuts › Tab. One row for the nine "switch to tab N" shortcuts; the en dash marks the range. Max 40 chars.
            label: pgettext_noop("shortcut", "Switch to Tab 1\u{2013}9"),
            key_text: "1\u{2013}9",
            section: ActionSection::Tab,
            display_order: 10,
        },
        Family {
            members: arrows("pane.focus-"),
            // Translators: [row-title] Keyboard Shortcuts › Pane. One row for the four shortcuts that move the focus to the neighbouring pane, by arrow key. Max 40 chars.
            label: pgettext_noop("shortcut", "Focus Pane"),
            key_text: "\u{2190}\u{2192}\u{2191}\u{2193}",
            section: ActionSection::Pane,
            display_order: 10,
        },
        Family {
            members: arrows("pane.resize-"),
            // Translators: [row-title] Keyboard Shortcuts › Pane. One row for the four shortcuts that move the pane's divider, by arrow key. Max 40 chars.
            label: pgettext_noop("shortcut", "Resize Pane"),
            key_text: "\u{2190}\u{2192}\u{2191}\u{2193}",
            section: ActionSection::Pane,
            display_order: 20,
        },
    ]
}

/// The dialog's sections in order (Terminal, Search, Pane, Tab), empty ones
/// dropped, rows in `display_order`. Reads the live keybind table; touches
/// no GTK and no catalogue (titles and labels are msgids).
pub(crate) fn shortcut_sections() -> Vec<(Msg, Vec<ShortcutEntry>)> {
    let combos = combos_by_action(&crate::keybinds::keybinds());
    sections_from(&action_registry(), &combos)
}

/// Each action's combos in `keybinds`, the shown one first; combos GTK
/// cannot name are left out.
fn combos_by_action(keybinds: &KeybindTable) -> HashMap<String, Vec<KeyCombo>> {
    let mut combos_by_action: HashMap<String, Vec<KeyCombo>> = HashMap::new();
    for (combo, bound) in keybinds.iter() {
        if crate::keybinds::to_gtk_accelerator(combo).is_empty() {
            continue;
        }
        combos_by_action
            .entry(bound.action.clone())
            .or_default()
            .push(*combo);
    }
    for (action, combos) in &mut combos_by_action {
        let shown = keybinds.display_combo(action);
        combos.sort_by_key(|c| (Some(*c) != shown, c.to_config_str()));
    }
    combos_by_action
}

/// [`shortcut_sections`] over `combos_by_action` (each action's combos, the
/// shown one first), collapsing the [`families`] that qualify.
fn sections_from(
    registry: &HashMap<&'static str, ActionMeta>,
    combos_by_action: &HashMap<String, Vec<KeyCombo>>,
) -> Vec<(Msg, Vec<ShortcutEntry>)> {
    let order = [
        ActionSection::Terminal,
        ActionSection::Search,
        ActionSection::Pane,
        ActionSection::Tab,
    ];
    let mut sections: Vec<Vec<ShortcutEntry>> = order.iter().map(|_| Vec::new()).collect();
    let slot = |s: ActionSection| {
        order
            .iter()
            .position(|o| *o == s)
            .expect("every section is ordered")
    };
    let mut collapsed: HashSet<&str> = HashSet::new();
    let families = families();
    for family in &families {
        let combos: Option<Vec<KeyCombo>> = family
            .members
            .iter()
            .map(
                |(action, key)| match combos_by_action.get(action).map(Vec::as_slice) {
                    Some([combo]) if combo.key == *key => Some(*combo),
                    _ => None,
                },
            )
            .collect();
        let Some(combos) = combos else {
            continue;
        };
        let Some(first) = combos.first().copied() else {
            continue;
        };
        if combos.iter().any(|c| c.mods != first.mods) {
            continue;
        }
        collapsed.extend(family.members.iter().map(|(action, _)| action.as_str()));
        sections[slot(family.section)].push(ShortcutEntry {
            label: family.label,
            combos: vec![first],
            key_text: Some(family.key_text),
            searched: combos,
            display_order: family.display_order,
        });
    }
    for (action, meta) in registry {
        if collapsed.contains(action) {
            continue;
        }
        let Some(combos) = combos_by_action.get(*action) else {
            continue;
        };
        sections[slot(meta.section)].push(ShortcutEntry {
            label: meta.label,
            combos: combos.clone(),
            key_text: None,
            searched: combos.clone(),
            display_order: meta.display_order,
        });
    }
    order
        .iter()
        .zip(sections)
        .filter(|(_, entries)| !entries.is_empty())
        .map(|(section, mut entries)| {
            entries.sort_by_key(|e| e.display_order);
            (section.label(), entries)
        })
        .collect()
}

/// Whether a row shows for `query`: every word of it is in `label`, or every
/// word starts one key name of a single combo in `keys` (each combo's names,
/// e.g. `["ctrl", "shift", "t"]`), so "ctrl t" finds Ctrl+Shift+T. Words
/// split on spaces, `+` and `·`; case-insensitive; an empty query shows all.
pub(crate) fn row_matches(query: &str, label: &str, keys: &[Vec<String>]) -> bool {
    let query = query.to_lowercase();
    let words: Vec<&str> = query
        .split(|c: char| c.is_whitespace() || c == '+' || c == '\u{b7}')
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return true;
    }
    let label = label.to_lowercase();
    if words.iter().all(|w| label.contains(w)) {
        return true;
    }
    keys.iter().any(|names| {
        words
            .iter()
            .all(|w| names.iter().any(|n| n.to_lowercase().starts_with(w)))
    })
}

/// The names a key search matches for `combo`: what the keys show (GTK's
/// translated names, Shift's too) and the config names (`ctrl`, `shift`, `t`).
fn key_names(combo: &KeyCombo) -> Vec<String> {
    let mut names: Vec<String> = combo
        .display_parts()
        .into_iter()
        .map(|part| {
            crate::kbd::part_label(part)
                .unwrap_or_else(|| crate::kbd::modifier_label(KeyModifiers::SHIFT))
        })
        .collect();
    names.extend(combo.to_config_str().split('+').map(str::to_string));
    names
}

/// The index splitting `sizes` (rows per section, in order) into two
/// columns of the closest row counts, each keeping at least one section
/// when there are two or more.
fn column_split(sizes: &[usize]) -> usize {
    let total: usize = sizes.iter().sum();
    (1..sizes.len().max(2))
        .min_by_key(|&k| {
            let left: usize = sizes.iter().take(k).sum();
            left.abs_diff(total - left)
        })
        .unwrap_or(1)
        .min(sizes.len())
}

/// Width below which the two columns stack into one. The floating dialog
/// is at most its window less 60 px, and two columns fit from about 535 px,
/// so a terminal window of 80-odd columns still gets them.
const TWO_COLUMNS_MIN_SP: f64 = 560.0;

/// One shown row and what [`row_matches`] reads for it.
struct ShownRow {
    row: adw::ActionRow,
    label: String,
    keys: Vec<Vec<String>>,
}

/// Builds and presents a keyboard shortcuts dialog on `parent`.
pub(crate) fn show_shortcuts_dialog(parent: &impl IsA<gtk4::Widget>) {
    build_shortcuts_dialog().present(Some(parent));
}

/// The keyboard shortcuts dialog: an `adw::Dialog`, so it wears the parent
/// window's scheme like every dialog of that window (see
/// `build_window_css`). Typing anywhere in it searches.
fn build_shortcuts_dialog() -> adw::Dialog {
    let sections = shortcut_sections();
    let split = column_split(&sections.iter().map(|(_, e)| e.len()).collect::<Vec<_>>());
    let columns = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(24)
        .homogeneous(true)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    let column = || {
        gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(24)
            .build()
    };
    let (left, right) = (column(), column());
    columns.append(&left);
    if split < sections.len() {
        columns.append(&right);
    }

    // Each group with its column (0 left, 1 right) and its rows.
    let mut groups: Vec<(adw::PreferencesGroup, usize, Vec<ShownRow>)> = Vec::new();
    for (index, (title, entries)) in sections.into_iter().enumerate() {
        let group = adw::PreferencesGroup::builder()
            .title(glib::markup_escape_text(&title.tr()).as_str())
            .build();
        let mut rows = Vec::new();
        for entry in &entries {
            let label = entry.label.tr();
            let row = adw::ActionRow::builder()
                .title(label.as_str())
                .use_markup(false)
                .activatable(false)
                .build();
            // Alternatives stacked: two caps on one line read as a sequence.
            let keys_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
            keys_box.set_valign(gtk4::Align::Center);
            for combo in &entry.combos {
                let kbd = crate::kbd::Kbd::new(combo);
                kbd.set_halign(gtk4::Align::End);
                if let Some(text) = entry.key_text {
                    kbd.set_key_text(text);
                }
                keys_box.append(&kbd);
            }
            row.add_suffix(&keys_box);
            group.add(&row);
            rows.push(ShownRow {
                row,
                label: label.to_string(),
                keys: entry.searched.iter().map(key_names).collect(),
            });
        }
        let side = usize::from(index >= split);
        [&left, &right][side].append(&group);
        groups.push((group, side, rows));
    }

    let scrolled = gtk4::ScrolledWindow::new();
    scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    scrolled.set_child(Some(&columns));
    scrolled.set_vexpand(true);
    let empty = adw::StatusPage::builder()
        .icon_name("edit-find-symbolic")
        // Translators: [status] Keyboard Shortcuts › search with no match. Title of the page shown when no shortcut matches the search. Max 40 chars.
        .title(glib::markup_escape_text(&pgettext("shortcut", "No Results Found")).as_str())
        .build();
    let stack = gtk4::Stack::new();
    stack.add_named(&scrolled, Some("list"));
    stack.add_named(&empty, Some("empty"));

    let search = gtk4::SearchEntry::builder()
        // Translators: [placeholder] Keyboard Shortcuts › search field. Finds a shortcut by its name or its keys. Max 30 chars.
        .placeholder_text(pgettext("shortcut", "Search shortcuts"))
        .hexpand(true)
        .build();
    let search_bar = adw::Clamp::builder()
        .maximum_size(400)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .child(&search)
        .build();

    let header = adw::HeaderBar::new();
    header.set_centering_policy(adw::CenteringPolicy::Strict);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&search_bar);
    toolbar.set_content(Some(&stack));

    let dialog = adw::Dialog::new();
    // Translators: [window-title] Keyboard Shortcuts dialog. Lists every keyboard shortcut. Max 40 chars.
    dialog.set_title(&pgettext("shortcut", "Keyboard Shortcuts"));
    dialog.set_content_width(900);
    dialog.set_content_height(640);
    dialog.add_css_class("shortcuts");
    dialog.set_child(Some(&toolbar));
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        TWO_COLUMNS_MIN_SP,
        adw::LengthUnit::Sp,
    ));
    narrow.add_setter(
        &columns,
        "orientation",
        Some(&gtk4::Orientation::Vertical.to_value()),
    );
    narrow.add_setter(&columns, "homogeneous", Some(&false.to_value()));
    dialog.add_breakpoint(narrow);

    search.set_key_capture_widget(Some(&dialog));
    let groups = Rc::new(groups);
    let columns = [left, right];
    search.connect_search_changed(move |search| {
        let query = search.text();
        let mut column_shown = [false; 2];
        for (group, side, rows) in groups.iter() {
            let mut any = false;
            for shown in rows {
                let matches = row_matches(&query, &shown.label, &shown.keys);
                shown.row.set_visible(matches);
                any |= matches;
            }
            group.set_visible(any);
            column_shown[*side] |= any;
        }
        // A column with nothing left gives its width back.
        for (column, shown) in columns.iter().zip(column_shown) {
            column.set_visible(shown);
        }
        let any = column_shown.contains(&true);
        stack.set_visible_child_name(if any { "list" } else { "empty" });
    });
    dialog
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sections of the default table with `overrides` applied.
    fn sections_with(overrides: &[(&str, &str)]) -> Vec<(Msg, Vec<ShortcutEntry>)> {
        let mut table = KeybindTable::defaults();
        table.apply_config_overrides(
            &overrides
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        );
        sections_from(&action_registry(), &combos_by_action(&table))
    }

    /// The rows of section `title` as (label, shown combos, key text).
    fn rows(
        sections: &[(Msg, Vec<ShortcutEntry>)],
        title: &str,
    ) -> Vec<(&'static str, Vec<String>, Option<&'static str>)> {
        sections
            .iter()
            .find(|(t, _)| t.english() == title)
            .unwrap_or_else(|| panic!("no section {title}"))
            .1
            .iter()
            .map(|e| {
                let combos = e.combos.iter().map(KeyCombo::to_config_str).collect();
                (e.label.english(), combos, e.key_text)
            })
            .collect()
    }

    #[test]
    fn shortcuts_window_lists_search_section() {
        let sections = shortcut_sections();
        let titles: Vec<&str> = sections.iter().map(|(t, _)| t.english()).collect();
        assert_eq!(titles, ["Terminal", "Search", "Pane", "Tab"]);
        let search = &sections[1].1;
        let labels: Vec<&str> = search.iter().map(|e| e.label.english()).collect();
        assert_eq!(labels, ["Find", "Find Next", "Find Previous"]);
        let shown: Vec<String> = search.iter().map(|e| e.combos[0].to_config_str()).collect();
        assert_eq!(shown, ["ctrl+shift+f", "ctrl+shift+g", "ctrl+shift+h"]);
    }

    #[test]
    fn default_families_collapse_into_one_row_each() {
        let sections = sections_with(&[]);
        let pane = rows(&sections, "Pane");
        let arrows = Some("\u{2190}\u{2192}\u{2191}\u{2193}");
        assert!(pane.contains(&("Focus Pane", vec!["alt+left".into()], arrows)));
        assert!(pane.contains(&("Resize Pane", vec!["shift+alt+left".into()], arrows)));
        assert!(!pane
            .iter()
            .any(|(label, ..)| label.starts_with("Focus ") && *label != "Focus Pane"));
        let tab = rows(&sections, "Tab");
        assert!(tab.contains(&(
            "Switch to Tab 1\u{2013}9",
            vec!["alt+1".into()],
            Some("1\u{2013}9")
        )));
        assert!(!tab.iter().any(|(label, ..)| *label == "Switch to Tab 3"));
        let family = sections
            .iter()
            .flat_map(|(_, entries)| entries)
            .find(|e| e.label.english() == "Focus Pane")
            .expect("the focus row");
        assert_eq!(family.searched.len(), 4, "a key search sees every member");
    }

    #[test]
    fn the_recent_tab_shortcut_is_listed_under_tab() {
        let tab = rows(&sections_with(&[]), "Tab");
        assert!(tab.contains(&("Switch to Recently Used Tab", vec!["ctrl+tab".into()], None)));
        let next = tab
            .iter()
            .find(|(label, ..)| *label == "Next Tab")
            .expect("Next Tab row");
        assert_eq!(next.1.first().map(String::as_str), Some("ctrl+page_down"));
    }

    #[test]
    fn a_rebound_member_splits_its_family() {
        // A different key, then different modifiers, then a second combo.
        for overrides in [
            vec![("alt+left", ""), ("alt+h", "pane.focus-left")],
            vec![("alt+left", ""), ("ctrl+left", "pane.focus-left")],
            vec![("alt+h", "pane.focus-left")],
        ] {
            let pane = rows(&sections_with(&overrides), "Pane");
            let labels: Vec<_> = pane.iter().map(|(label, ..)| *label).collect();
            assert!(!labels.contains(&"Focus Pane"), "{overrides:?}");
            for side in ["Focus Left", "Focus Right", "Focus Up", "Focus Down"] {
                assert!(labels.contains(&side), "{side} for {overrides:?}");
            }
            assert!(labels.contains(&"Resize Pane"), "the other family stays");
        }
        let pane = rows(&sections_with(&[("alt+h", "pane.focus-left")]), "Pane");
        let left = pane.iter().find(|(label, ..)| *label == "Focus Left");
        assert_eq!(
            left.map(|(_, combos, _)| combos.len()),
            Some(2),
            "both combos, stacked"
        );
    }

    #[test]
    fn search_matches_label_words_or_keys_of_one_combo() {
        let keys = vec![
            vec!["Ctrl".into(), "Shift".into(), "T".into()],
            vec!["Alt".into(), "N".into()],
        ];
        for query in [
            "",
            "  ",
            "tab",
            "NEW",
            "new tab",
            "tab new",
            "ctrl t",
            "ctrl+shift+t",
            "ct sh",
            "alt n",
            "ctrl \u{b7} t",
        ] {
            assert!(row_matches(query, "New Tab", &keys), "{query:?}");
        }
        // Keys of two combos mixed, a word in neither, a key not starting a name.
        for query in ["ctrl n", "close", "trl", "new ctrl"] {
            assert!(!row_matches(query, "New Tab", &keys), "{query:?}");
        }
    }

    #[test]
    fn columns_split_by_rows() {
        assert_eq!(column_split(&[6, 3, 10, 13]), 3);
        assert_eq!(column_split(&[10, 1, 1]), 1);
        assert_eq!(column_split(&[3, 3]), 1);
        assert_eq!(column_split(&[5]), 1, "one section: one column");
        assert_eq!(column_split(&[]), 0);
    }

    use crate::presenter::test_support::pump_until;

    /// Safety net for condition waits; only reached when a test fails.
    const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

    /// The two-column container (the box with a 24 px start margin), once built.
    fn columns_box(dialog: &adw::Dialog) -> Option<gtk4::Box> {
        descendants(dialog.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Box>().ok())
            .find(|b| b.margin_start() == 24)
    }

    /// Waits until the columns box lays out as `orientation`.
    fn wait_for_layout(dialog: &adw::Dialog, orientation: gtk4::Orientation) {
        assert!(
            pump_until(WAIT, || {
                columns_box(dialog).is_some_and(|b| b.orientation() == orientation)
            }),
            "the columns never laid out as {orientation:?}"
        );
    }

    /// Waits until the visible rows are exactly `expected`.
    fn wait_for_rows(dialog: &adw::Dialog, expected: &[&str]) {
        assert!(
            pump_until(WAIT, || shown_rows(dialog) == expected),
            "rows never became {expected:?}, last {:?}",
            shown_rows(dialog)
        );
    }

    /// `root` and everything under it, depth-first.
    fn descendants(root: &gtk4::Widget) -> Vec<gtk4::Widget> {
        let mut all = vec![root.clone()];
        let mut child = root.first_child();
        while let Some(c) = child {
            all.extend(descendants(&c));
            child = c.next_sibling();
        }
        all
    }

    /// The titles of the visible rows under `dialog`.
    fn shown_rows(dialog: &adw::Dialog) -> Vec<String> {
        descendants(dialog.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<adw::ActionRow>().ok())
            .filter(|row| row.is_drawable())
            .map(|row| row.title().to_string())
            .collect()
    }

    /// Two columns when wide, one when narrow; typing filters rows by name
    /// or keys and hides emptied sections; no match shows the empty page;
    /// a family row draws its range in place of the key.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shortcuts_dialog_searches_and_lays_out"]
    fn shortcuts_dialog_searches_and_lays_out() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        crate::keybinds::reload_keybinds(&HashMap::new());
        // An adw window, as the app's: the dialog then floats inside it,
        // at most its size, instead of opening a window of its own.
        let window = adw::Window::new();
        window.set_default_size(700, 800);
        window.present();
        let dialog = build_shortcuts_dialog();
        dialog.present(Some(&window));
        wait_for_layout(&dialog, gtk4::Orientation::Horizontal);
        let all = descendants(dialog.upcast_ref());
        let columns = all
            .iter()
            .filter_map(|w| w.clone().downcast::<gtk4::Box>().ok())
            .find(|b| b.margin_start() == 24)
            .expect("the columns box");
        assert_eq!(columns.orientation(), gtk4::Orientation::Horizontal, "wide");
        let search = all
            .iter()
            .find_map(|w| w.clone().downcast::<gtk4::SearchEntry>().ok())
            .expect("the search field");
        let stack = all
            .iter()
            .find_map(|w| w.clone().downcast::<gtk4::Stack>().ok())
            .expect("the stack");

        let tabs = descendants(dialog.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<adw::ActionRow>().ok())
            .find(|row| row.title().starts_with("Switch to Tab 1"))
            .expect("the tabs row");
        let range = descendants(tabs.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<crate::kbd::Kbd>().ok())
            .find_map(|kbd| kbd.last_child().and_downcast::<gtk4::Label>())
            .map(|key| key.text().to_string());
        assert_eq!(range.as_deref(), Some("1\u{2013}9"));

        search.set_text("find");
        wait_for_rows(&dialog, &["Find", "Find Next", "Find Previous"]);
        assert_eq!(
            shown_rows(&dialog),
            ["Find", "Find Next", "Find Previous"],
            "by name"
        );
        search.set_text("ctrl shift f");
        wait_for_rows(&dialog, &["Find"]);
        assert_eq!(shown_rows(&dialog), ["Find"], "by keys");
        search.set_text("zzzz");
        assert!(
            pump_until(WAIT, || stack.visible_child_name().as_deref()
                == Some("empty")),
            "the empty page never showed"
        );
        assert_eq!(stack.visible_child_name().as_deref(), Some("empty"));
        search.set_text("");
        assert!(
            pump_until(WAIT, || stack.visible_child_name().as_deref()
                == Some("list")
                && shown_rows(&dialog).len() > 20),
            "the list never came back"
        );
        assert_eq!(stack.visible_child_name().as_deref(), Some("list"));
        assert!(shown_rows(&dialog).len() > 20, "every row back");

        dialog.force_close();
        window.close();

        // A resize after mapping is not applied on Xvfb: a narrow window.
        let narrow = adw::Window::new();
        narrow.set_default_size(500, 700);
        narrow.present();
        let dialog = build_shortcuts_dialog();
        dialog.present(Some(&narrow));
        wait_for_layout(&dialog, gtk4::Orientation::Vertical);
        let columns = columns_box(&dialog).expect("the columns box");
        assert_eq!(columns.orientation(), gtk4::Orientation::Vertical, "narrow");
        dialog.force_close();
        narrow.close();
        assert!(
            pump_until(WAIT, || !narrow.is_visible()),
            "the window never closed"
        );
    }
}
