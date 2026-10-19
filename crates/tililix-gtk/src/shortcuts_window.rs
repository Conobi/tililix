//! Keyboard shortcuts dialog built from the live keybind table.

use std::collections::HashMap;

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_core::{action_registry, ActionSection, KeyCombo};

/// Builds and presents a keyboard shortcuts dialog on `parent`.
///
/// An `adw::Dialog`, so it wears the parent window's scheme like every
/// dialog of that window (see `build_window_css`). Key caps are
/// [`Kbd`](crate::kbd::Kbd)s, the shown combo first, grouped by section
/// (Terminal, Pane, Tab) in `display_order`; Alt+1..9 collapse into one
/// representative row.
pub(crate) fn show_shortcuts_dialog(parent: &impl IsA<gtk4::Widget>) {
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

    struct Entry {
        label: &'static str,
        combos: Vec<KeyCombo>,
        display_order: u16,
    }

    let mut terminal_entries: Vec<Entry> = Vec::new();
    let mut pane_entries: Vec<Entry> = Vec::new();
    let mut tab_entries: Vec<Entry> = Vec::new();

    let mut alt_digit_added = false;

    for (action, meta) in &registry {
        if action.starts_with("win.switch-tab-") {
            if alt_digit_added {
                continue;
            }
            let representative = (1..=9)
                .map(|n| format!("win.switch-tab-{n}"))
                .find_map(|a| combos_by_action.get(&a).and_then(|v| v.first().cloned()));
            if let Some(combo) = representative {
                tab_entries.push(Entry {
                    label: "Switch to Tab 1\u{2013}9",
                    combos: vec![combo],
                    display_order: 10,
                });
            }
            alt_digit_added = true;
            continue;
        }

        let Some(combos) = combos_by_action.get(*action) else {
            continue;
        };

        let entries = match meta.section {
            ActionSection::Terminal => &mut terminal_entries,
            ActionSection::Pane => &mut pane_entries,
            ActionSection::Tab => &mut tab_entries,
        };
        entries.push(Entry {
            label: meta.label,
            combos: combos.clone(),
            display_order: meta.display_order,
        });
    }

    terminal_entries.sort_by_key(|e| e.display_order);
    pane_entries.sort_by_key(|e| e.display_order);
    tab_entries.sort_by_key(|e| e.display_order);

    let page = adw::PreferencesPage::new();

    let add_group = |page: &adw::PreferencesPage, title: &str, entries: &[Entry]| {
        if entries.is_empty() {
            return;
        }
        let group = adw::PreferencesGroup::builder().title(title).build();
        for entry in entries {
            let row = adw::ActionRow::builder()
                .title(entry.label)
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
    };

    add_group(&page, "Terminal", &terminal_entries);
    add_group(&page, "Pane", &pane_entries);
    add_group(&page, "Tab", &tab_entries);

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
    dialog.set_title("Keyboard Shortcuts");
    dialog.set_content_width(500);
    dialog.set_content_height(600);
    dialog.add_css_class("shortcuts");
    dialog.set_child(Some(&toolbar));
    dialog.present(Some(parent));
}
