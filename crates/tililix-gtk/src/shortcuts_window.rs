//! Keyboard shortcuts dialog built from the live keybind table.

use std::collections::HashMap;

use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_core::{action_registry, ActionSection, KeyCombo};
use tililix_i18n::{pgettext, pgettext_noop, Msg};

/// One row of the dialog: the label (`.tr()` at the display) and its combos,
/// the shown one first.
pub(crate) struct ShortcutEntry {
    pub(crate) label: Msg,
    pub(crate) combos: Vec<KeyCombo>,
    display_order: u16,
}

/// The dialog's sections in order (Terminal, Search, Pane, Tab), empty ones
/// dropped, rows in `display_order`; Alt+1..9 collapse into one row. Reads the
/// live keybind table; touches no GTK and no catalogue (titles and labels are
/// msgids).
pub(crate) fn shortcut_sections() -> Vec<(Msg, Vec<ShortcutEntry>)> {
    let registry = action_registry();
    let keybinds = crate::keybinds::keybinds();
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
    drop(keybinds);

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
    let mut alt_digit_added = false;
    for (action, meta) in &registry {
        if action.starts_with("win.switch-tab-") {
            if alt_digit_added {
                continue;
            }
            alt_digit_added = true;
            let representative = (1..=9)
                .map(|n| format!("win.switch-tab-{n}"))
                .find_map(|a| combos_by_action.get(&a).and_then(|v| v.first().copied()));
            if let Some(combo) = representative {
                sections[slot(ActionSection::Tab)].push(ShortcutEntry {
                    // Translators: [row-title] Keyboard Shortcuts › Tab. One row for the nine "switch to tab N" shortcuts; the en dash marks the range. Max 40 chars.
                    label: pgettext_noop("shortcut", "Switch to Tab 1\u{2013}9"),
                    combos: vec![combo],
                    display_order: 10,
                });
            }
            continue;
        }
        let Some(combos) = combos_by_action.get(*action) else {
            continue;
        };
        sections[slot(meta.section)].push(ShortcutEntry {
            label: meta.label,
            combos: combos.clone(),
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

/// Builds and presents a keyboard shortcuts dialog on `parent`.
///
/// An `adw::Dialog`, so it wears the parent window's scheme like every
/// dialog of that window (see `build_window_css`). Key caps are
/// [`Kbd`](crate::kbd::Kbd)s, grouped as [`shortcut_sections`] says.
pub(crate) fn show_shortcuts_dialog(parent: &impl IsA<gtk4::Widget>) {
    let page = adw::PreferencesPage::new();
    for (title, entries) in shortcut_sections() {
        let group = adw::PreferencesGroup::builder()
            .title(glib::markup_escape_text(&title.tr()).as_str())
            .build();
        for entry in &entries {
            let row = adw::ActionRow::builder()
                .title(entry.label.tr().as_str())
                .use_markup(false)
                .activatable(false)
                .build();
            let suffix_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
            suffix_box.set_valign(gtk4::Align::Center);
            for combo in &entry.combos {
                suffix_box.append(&crate::kbd::Kbd::new(combo));
            }
            row.add_suffix(&suffix_box);
            group.add(&row);
        }
        page.add(&group);
    }

    let scrolled = gtk4::ScrolledWindow::new();
    scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    scrolled.set_child(Some(&page));
    scrolled.set_vexpand(true);

    let header = adw::HeaderBar::new();
    header.set_centering_policy(adw::CenteringPolicy::Strict);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&scrolled));

    let dialog = adw::Dialog::new();
    // Translators: [window-title] Keyboard Shortcuts dialog. Lists every keyboard shortcut. Max 40 chars.
    dialog.set_title(&pgettext("shortcut", "Keyboard Shortcuts"));
    dialog.set_content_width(500);
    dialog.set_content_height(600);
    dialog.add_css_class("shortcuts");
    dialog.set_child(Some(&toolbar));
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
