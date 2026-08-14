//! Profile editor sub-view — edits every field of a single [`Profile`].
//!
//! Intended to be shown as an "editor" page inside the profile popover's
//! `GtkStack` (see `profile_popover`). Text fields commit on focus-out or
//! Enter so the profile isn't rewritten on every keystroke; the color
//! scheme dropdown and tag color button commit immediately, matching how
//! their platform widgets are normally used. Every commit calls
//! `on_field_changed(profile_name, updated_profile)`, letting the caller
//! persist the change and re-render.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use tililix_core::color_scheme::bundled_color_schemes;
use tililix_core::config::HexColor;
use tililix_core::{AutoSwitchRules, Profile};

/// Builds the profile editor sub-view for a single profile.
///
/// Returns a vertical `GtkBox` containing:
/// - a header with a back button and the profile name as title
/// - a separator
/// - a scrollable form (capped at 400px) with entries for name, shell,
///   working directory, and icon; a dropdown for the color scheme; a
///   color button for the tag color; and a collapsed `GtkExpander` with
///   the auto-switch rule patterns (hostname/username/cwd regex).
///
/// `on_back` fires when the back button is clicked — the caller is
/// expected to switch the containing stack back to its main page.
///
/// `on_field_changed` fires on every committed change with
/// `(profile_name, updated_profile)`. Text entries commit on focus-out or
/// Enter; the color scheme dropdown and the tag color button commit as
/// soon as their value changes.
pub fn build_profile_editor(
    profile_name: &str,
    profile: &Profile,
    on_back: impl Fn() + 'static,
    on_field_changed: impl Fn(String, Profile) + 'static,
) -> gtk4::Box {
    let state = Rc::new(RefCell::new(profile.clone()));
    let name_state = Rc::new(RefCell::new(profile_name.to_string()));
    let on_field_changed = Rc::new(on_field_changed);

    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    root.set_margin_top(8);
    root.set_margin_bottom(8);
    root.set_margin_start(8);
    root.set_margin_end(8);

    // --- Header: back button + profile name ---
    let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);

    let back_button = gtk4::Button::from_icon_name("go-previous-symbolic");
    back_button.add_css_class("flat");
    back_button.connect_clicked(move |_| on_back());
    header.append(&back_button);

    let title = gtk4::Label::new(Some(profile_name));
    title.add_css_class("title-4");
    title.set_halign(gtk4::Align::Start);
    title.set_hexpand(true);
    title.set_ellipsize(pango::EllipsizeMode::End);
    header.append(&title);

    root.append(&header);
    root.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

    // --- Scrollable content ---
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    content.set_margin_top(8);
    content.set_margin_bottom(8);

    // Name
    let name_entry = labeled_entry(&content, "Name", profile_name, "");
    {
        let state = state.clone();
        let name_state = name_state.clone();
        let on_field_changed = on_field_changed.clone();
        let title = title.downgrade();
        connect_on_commit(&name_entry, move |entry| {
            let new_name = entry.text().to_string();
            if new_name.is_empty() {
                // Don't allow an empty name — revert the widget instead.
                entry.set_text(&name_state.borrow());
                return;
            }
            *name_state.borrow_mut() = new_name.clone();
            if let Some(title) = title.upgrade() {
                title.set_text(&new_name);
            }
            on_field_changed(new_name, state.borrow().clone());
        });
    }

    // Color Scheme
    let scheme_row = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    let scheme_label = gtk4::Label::new(Some("Color Scheme"));
    scheme_label.set_halign(gtk4::Align::Start);
    scheme_label.add_css_class("dim-label");
    scheme_row.append(&scheme_label);

    let mut scheme_names: Vec<String> = bundled_color_schemes().keys().cloned().collect();
    scheme_names.sort_unstable();
    let current_index = scheme_names
        .iter()
        .position(|name| *name == profile.color_scheme)
        .unwrap_or(0);

    let scheme_str_refs: Vec<&str> = scheme_names.iter().map(String::as_str).collect();
    let scheme_dropdown = gtk4::DropDown::from_strings(&scheme_str_refs);
    scheme_dropdown.set_selected(current_index as u32);
    scheme_row.append(&scheme_dropdown);
    content.append(&scheme_row);

    {
        let state = state.clone();
        let name_state = name_state.clone();
        let on_field_changed = on_field_changed.clone();
        scheme_dropdown.connect_selected_notify(move |dropdown| {
            let Some(name) = scheme_names.get(dropdown.selected() as usize) else {
                return;
            };
            state.borrow_mut().color_scheme = name.clone();
            on_field_changed(name_state.borrow().clone(), state.borrow().clone());
        });
    }

    // Shell
    let shell_entry = labeled_entry(
        &content,
        "Shell",
        profile.shell.as_deref().unwrap_or(""),
        "Global default",
    );
    {
        let state = state.clone();
        let name_state = name_state.clone();
        let on_field_changed = on_field_changed.clone();
        connect_on_commit(&shell_entry, move |entry| {
            state.borrow_mut().shell = non_empty(entry.text().to_string());
            on_field_changed(name_state.borrow().clone(), state.borrow().clone());
        });
    }

    // Working Directory
    let cwd_entry = labeled_entry(
        &content,
        "Working Directory",
        profile.working_directory.as_deref().unwrap_or(""),
        "~",
    );
    {
        let state = state.clone();
        let name_state = name_state.clone();
        let on_field_changed = on_field_changed.clone();
        connect_on_commit(&cwd_entry, move |entry| {
            state.borrow_mut().working_directory = non_empty(entry.text().to_string());
            on_field_changed(name_state.borrow().clone(), state.borrow().clone());
        });
    }

    // Icon
    let icon_entry = labeled_entry(
        &content,
        "Icon",
        profile.icon.as_deref().unwrap_or(""),
        "e.g. server-symbolic",
    );
    {
        let state = state.clone();
        let name_state = name_state.clone();
        let on_field_changed = on_field_changed.clone();
        connect_on_commit(&icon_entry, move |entry| {
            state.borrow_mut().icon = non_empty(entry.text().to_string());
            on_field_changed(name_state.borrow().clone(), state.borrow().clone());
        });
    }

    // Tag Color
    let color_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let color_label = gtk4::Label::new(Some("Tag Color"));
    color_label.set_halign(gtk4::Align::Start);
    color_label.set_hexpand(true);
    color_row.append(&color_label);

    let color_button = gtk4::ColorDialogButton::new(Some(gtk4::ColorDialog::new()));
    if let Some(hex) = profile.badge_color {
        let (r, g, b) = hex.to_f64();
        color_button.set_rgba(&gdk4::RGBA::new(r as f32, g as f32, b as f32, 1.0));
    }
    color_row.append(&color_button);
    content.append(&color_row);

    {
        let state = state.clone();
        let name_state = name_state.clone();
        let on_field_changed = on_field_changed.clone();
        color_button.connect_rgba_notify(move |button| {
            let rgba = button.rgba();
            let hex = HexColor {
                r: (rgba.red() * 255.0).round() as u8,
                g: (rgba.green() * 255.0).round() as u8,
                b: (rgba.blue() * 255.0).round() as u8,
            };
            state.borrow_mut().badge_color = Some(hex);
            on_field_changed(name_state.borrow().clone(), state.borrow().clone());
        });
    }

    // Auto-switch Rules
    let expander = gtk4::Expander::new(Some("Auto-switch Rules"));
    expander.set_expanded(false);

    let auto_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    auto_box.set_margin_top(8);
    let auto = profile.auto_switch.clone().unwrap_or(AutoSwitchRules {
        hostname: None,
        username: None,
        cwd: None,
    });

    let hostname_entry = labeled_entry(
        &auto_box,
        "Hostname",
        auto.hostname.as_deref().unwrap_or(""),
        "regex, e.g. prod-.*",
    );
    let username_entry = labeled_entry(
        &auto_box,
        "Username",
        auto.username.as_deref().unwrap_or(""),
        "regex, e.g. root",
    );
    let cwd_pattern_entry = labeled_entry(
        &auto_box,
        "CWD",
        auto.cwd.as_deref().unwrap_or(""),
        "regex, e.g. /var/.*",
    );

    expander.set_child(Some(&auto_box));
    content.append(&expander);

    {
        let state = state.clone();
        let name_state = name_state.clone();
        let on_field_changed = on_field_changed.clone();
        connect_on_commit(&hostname_entry, move |entry| {
            let value = non_empty(entry.text().to_string());
            let mut profile = state.borrow_mut();
            update_auto_switch_field(&mut profile, |rules| rules.hostname = value);
            drop(profile);
            on_field_changed(name_state.borrow().clone(), state.borrow().clone());
        });
    }
    {
        let state = state.clone();
        let name_state = name_state.clone();
        let on_field_changed = on_field_changed.clone();
        connect_on_commit(&username_entry, move |entry| {
            let value = non_empty(entry.text().to_string());
            let mut profile = state.borrow_mut();
            update_auto_switch_field(&mut profile, |rules| rules.username = value);
            drop(profile);
            on_field_changed(name_state.borrow().clone(), state.borrow().clone());
        });
    }
    {
        let state = state.clone();
        let name_state = name_state.clone();
        let on_field_changed = on_field_changed.clone();
        connect_on_commit(&cwd_pattern_entry, move |entry| {
            let value = non_empty(entry.text().to_string());
            let mut profile = state.borrow_mut();
            update_auto_switch_field(&mut profile, |rules| rules.cwd = value);
            drop(profile);
            on_field_changed(name_state.borrow().clone(), state.borrow().clone());
        });
    }

    let scroll = gtk4::ScrolledWindow::new();
    scroll.set_child(Some(&content));
    scroll.set_max_content_height(400);
    scroll.set_propagate_natural_height(true);
    scroll.set_min_content_width(330);
    root.append(&scroll);

    root
}

/// Applies `apply` to the profile's auto-switch rules, creating an empty
/// rule set first if none exists, then collapses the result back to
/// `None` if every pattern ended up empty.
fn update_auto_switch_field(profile: &mut Profile, apply: impl FnOnce(&mut AutoSwitchRules)) {
    let mut rules = profile.auto_switch.take().unwrap_or(AutoSwitchRules {
        hostname: None,
        username: None,
        cwd: None,
    });
    apply(&mut rules);
    profile.auto_switch = normalize_auto_switch(rules);
}

/// Returns `None` if every field of `rules` is empty, `Some(rules)` otherwise.
fn normalize_auto_switch(rules: AutoSwitchRules) -> Option<AutoSwitchRules> {
    if rules.hostname.is_none() && rules.username.is_none() && rules.cwd.is_none() {
        None
    } else {
        Some(rules)
    }
}

/// Creates a labeled text entry and appends it (label above entry) to
/// `parent`, returning the entry.
///
/// `value` sets the initial text. `placeholder` sets placeholder text
/// shown while the entry is empty; pass `""` to skip it.
fn labeled_entry(parent: &gtk4::Box, label: &str, value: &str, placeholder: &str) -> gtk4::Entry {
    let row = gtk4::Box::new(gtk4::Orientation::Vertical, 4);

    let label_widget = gtk4::Label::new(Some(label));
    label_widget.set_halign(gtk4::Align::Start);
    label_widget.add_css_class("dim-label");
    row.append(&label_widget);

    let entry = gtk4::Entry::new();
    entry.set_text(value);
    if !placeholder.is_empty() {
        entry.set_placeholder_text(Some(placeholder));
    }
    row.append(&entry);

    parent.append(&row);
    entry
}

/// Connects `callback` to fire when the entry's value is committed —
/// either the user presses Enter (activate) or the entry loses focus.
///
/// This intentionally does not fire on every keystroke, so callers can
/// treat each invocation as a deliberate edit rather than a live preview.
fn connect_on_commit(entry: &gtk4::Entry, callback: impl Fn(&gtk4::Entry) + 'static) {
    let callback = Rc::new(callback);

    let cb = callback.clone();
    entry.connect_activate(move |entry| cb(entry));

    let cb = callback.clone();
    let weak_entry = entry.downgrade();
    let focus_controller = gtk4::EventControllerFocus::new();
    focus_controller.connect_leave(move |_controller| {
        if let Some(entry) = weak_entry.upgrade() {
            cb(&entry);
        }
    });
    entry.add_controller(focus_controller);
}

/// Returns `None` if `s` is empty, `Some(s)` otherwise.
///
/// Used to collapse an entry's blank text into the `Option<String>` shape
/// that optional `Profile` fields expect.
fn non_empty(s: String) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}
