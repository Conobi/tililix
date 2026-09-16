//! Keyboard shortcuts window built from the live keybind table.

use std::collections::HashMap;

use tililix_core::{action_registry, ActionSection, Key};

/// Builds and returns a `ShortcutsWindow` reflecting the current keybind state.
///
/// Groups shortcuts by section (Terminal, Session, Window) with logical
/// ordering via `display_order`. Multi-combo actions are shown on a single
/// row. Alt+1..9 session switching is collapsed into one representative row.
pub(crate) fn build_shortcuts_window() -> gtk4::ShortcutsWindow {
    let registry = action_registry();
    let keybinds = crate::keybinds::keybinds();

    // Collect combos per action, skipping sentinel keys.
    let mut combos_by_action: HashMap<String, Vec<String>> = HashMap::new();
    for (combo, bound) in keybinds.iter() {
        if combo.key == Key::Char('\0') {
            continue;
        }
        let accel = crate::keybinds::to_gtk_accelerator(combo);
        if accel.is_empty() {
            continue;
        }
        combos_by_action
            .entry(bound.action.clone())
            .or_default()
            .push(accel);
    }
    // Release the mutex before building widgets.
    drop(keybinds);

    // Build sorted entries per section.
    struct Entry {
        label: &'static str,
        accelerator: String,
        display_order: u16,
    }

    let mut terminal_entries: Vec<Entry> = Vec::new();
    let mut session_entries: Vec<Entry> = Vec::new();
    let mut window_entries: Vec<Entry> = Vec::new();

    // Track whether we've already added the collapsed Alt+digit row.
    let mut alt_digit_added = false;

    for (action, meta) in &registry {
        // Collapse win.switch-session-N into a single representative row.
        if action.starts_with("win.switch-session-") {
            if alt_digit_added {
                continue;
            }
            // Find the first bound session-switch action as representative.
            let representative = (1..=9)
                .map(|n| format!("win.switch-session-{n}"))
                .find_map(|a| combos_by_action.get(&a).and_then(|v| v.first().cloned()));
            if let Some(accelerator) = representative {
                window_entries.push(Entry {
                    label: "Switch to Session 1\u{2013}9",
                    accelerator,
                    display_order: 10,
                });
            }
            alt_digit_added = true;
            continue;
        }

        let Some(accels) = combos_by_action.get(*action) else {
            continue;
        };
        let accelerator = accels.join(" ");

        let entries = match meta.section {
            ActionSection::Terminal => &mut terminal_entries,
            ActionSection::Session => &mut session_entries,
            ActionSection::Window => &mut window_entries,
        };
        entries.push(Entry {
            label: meta.label,
            accelerator,
            display_order: meta.display_order,
        });
    }

    terminal_entries.sort_by_key(|e| e.display_order);
    session_entries.sort_by_key(|e| e.display_order);
    window_entries.sort_by_key(|e| e.display_order);

    // Build widget tree.
    let section = gtk4::ShortcutsSection::builder()
        .section_name("shortcuts")
        .title("Keyboard Shortcuts")
        .build();

    let add_group = |section: &gtk4::ShortcutsSection, title: &str, entries: &[Entry]| {
        if entries.is_empty() {
            return;
        }
        let group = gtk4::ShortcutsGroup::builder().title(title).build();
        for entry in entries {
            let shortcut = gtk4::ShortcutsShortcut::builder()
                .shortcut_type(gtk4::ShortcutType::Accelerator)
                .title(entry.label)
                .accelerator(&entry.accelerator)
                .build();
            group.add_shortcut(&shortcut);
        }
        section.add_group(&group);
    };

    add_group(&section, "Terminal", &terminal_entries);
    add_group(&section, "Session", &session_entries);
    add_group(&section, "Window", &window_entries);

    let window = gtk4::ShortcutsWindow::builder().build();
    window.add_section(&section);
    window
}
