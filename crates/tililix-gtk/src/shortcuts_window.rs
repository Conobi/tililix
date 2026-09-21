//! Keyboard shortcuts dialog built from the live keybind table.

use std::collections::HashMap;

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_core::{action_registry, ActionSection, Key};

/// Builds and presents a keyboard shortcuts dialog on `parent`.
///
/// Uses `adw::Dialog` for consistent styling with the preferences dialog,
/// and `gtk4::ShortcutLabel` for key-cap rendering. Groups shortcuts by
/// section (Terminal, Session, Window) with logical ordering via
/// `display_order`. Alt+1..9 collapsed into one representative row.
pub(crate) fn show_shortcuts_dialog(parent: &impl IsA<gtk4::Widget>) {
    // Apply profile color scheme CSS, matching the preferences dialog.
    let app = parent
        .as_ref()
        .root()
        .and_then(|r| r.downcast::<gtk4::Window>().ok())
        .and_then(|w| w.application())
        .and_downcast::<crate::application::Application>();
    if let Some(ref app) = app {
        let config = app.config();
        let scheme = crate::preferences::resolve_default_scheme(&config);
        let display = gtk4::prelude::WidgetExt::display(parent.as_ref());
        let (accent_bg, accent_fg) = crate::preferences::dialog_accent_colors(&scheme);
        let css = gtk4::CssProvider::new();
        css.load_from_string(&crate::preferences::build_dialog_css_for_class(
            &scheme,
            "shortcuts",
            &accent_bg,
            &accent_fg,
        ));
        gtk4::style_context_add_provider_for_display(
            &display,
            &css,
            gtk4::STYLE_PROVIDER_PRIORITY_USER + 2,
        );
    }

    let registry = action_registry();
    let keybinds = crate::keybinds::keybinds();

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
    drop(keybinds);

    struct Entry {
        label: &'static str,
        accelerators: Vec<String>,
        display_order: u16,
    }

    let mut terminal_entries: Vec<Entry> = Vec::new();
    let mut session_entries: Vec<Entry> = Vec::new();
    let mut window_entries: Vec<Entry> = Vec::new();

    let mut alt_digit_added = false;

    for (action, meta) in &registry {
        if action.starts_with("win.switch-session-") {
            if alt_digit_added {
                continue;
            }
            let representative = (1..=9)
                .map(|n| format!("win.switch-session-{n}"))
                .find_map(|a| combos_by_action.get(&a).and_then(|v| v.first().cloned()));
            if let Some(accel) = representative {
                window_entries.push(Entry {
                    label: "Switch to Session 1\u{2013}9",
                    accelerators: vec![accel],
                    display_order: 10,
                });
            }
            alt_digit_added = true;
            continue;
        }

        let Some(accels) = combos_by_action.get(*action) else {
            continue;
        };

        let entries = match meta.section {
            ActionSection::Terminal => &mut terminal_entries,
            ActionSection::Session => &mut session_entries,
            ActionSection::Window => &mut window_entries,
        };
        entries.push(Entry {
            label: meta.label,
            accelerators: accels.clone(),
            display_order: meta.display_order,
        });
    }

    terminal_entries.sort_by_key(|e| e.display_order);
    session_entries.sort_by_key(|e| e.display_order);
    window_entries.sort_by_key(|e| e.display_order);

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
            let suffix_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            suffix_box.set_valign(gtk4::Align::Center);
            for accel in &entry.accelerators {
                let shortcut_label = gtk4::ShortcutLabel::new(accel);
                suffix_box.append(&shortcut_label);
            }
            row.add_suffix(&suffix_box);
            group.add(&row);
        }
        page.add(&group);
    };

    add_group(&page, "Terminal", &terminal_entries);
    add_group(&page, "Session", &session_entries);
    add_group(&page, "Window", &window_entries);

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
