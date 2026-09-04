//! Profile picker popover for selecting a terminal profile.
//!
//! Displays a popover anchored to a widget with a sorted list of available
//! profiles. The default profile is marked with a check icon. Selecting a
//! profile invokes a callback with the chosen profile name and closes the
//! popover.
//!
//! A gear button transitions from the picker list to a CRUD settings view
//! (via a `GtkStack`), where the user can create, delete, set-as-default,
//! and edit profile fields (color scheme, shell, working directory).
//! Changes are instant-apply with debounced write-back.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::prelude::*;
use tililix_core::Profile;

/// Builds a profile picker popover anchored to the given widget.
///
/// Shows a sorted list of available profiles with the default marked by a
/// check icon suffix. When the user clicks a profile name, `on_select` is
/// called with the profile name and the popover closes.
///
/// A gear button transitions to a settings view where profiles can be
/// created, deleted, set as default, and edited.
///
/// Returns `None` if there are 0 or 1 profiles (no point showing a picker).
pub fn build_profile_picker(
    profiles: &HashMap<String, Profile>,
    default_profile: &str,
    anchor: &impl IsA<gtk4::Widget>,
    on_select: impl Fn(String) + 'static,
) -> Option<gtk4::Popover> {
    if profiles.len() <= 1 {
        return None;
    }

    let popover = gtk4::Popover::new();
    popover.set_autohide(true);
    popover.set_parent(anchor.as_ref());

    // Unparent on close to avoid leaking a hidden popover per long-press.
    popover.connect_closed(|p| {
        p.unparent();
    });

    // Shared state for the CRUD settings view. The picker page also reads
    // from this when rebuilding after a back-navigation.
    let state = Rc::new(RefCell::new(SettingsState {
        profiles: profiles.clone(),
        default_profile: default_profile.to_string(),
        selected: None,
    }));

    // Use a stack to switch between the picker and settings views.
    let stack = gtk4::Stack::new();
    stack.set_transition_type(gtk4::StackTransitionType::SlideLeftRight);
    stack.set_transition_duration(200);

    // --- Picker page ---
    let (picker_page, picker_list, picker_names) =
        build_picker_page(&state, &popover, &stack, on_select);
    stack.add_named(&picker_page, Some("picker"));

    // --- Settings page (CRUD view) ---
    let settings_page = build_settings_page(&state, &stack, &picker_list, &picker_names);
    stack.add_named(&settings_page, Some("settings"));

    stack.set_visible_child_name("picker");

    popover.set_child(Some(&stack));
    // Give the settings view enough room.
    popover.set_width_request(360);

    Some(popover)
}

// ===========================================================================
// Picker page
// ===========================================================================

/// Builds the picker page: a list of profiles plus a gear button.
///
/// Clicking a profile name calls `on_select` and closes the popover.
/// The gear button switches the stack to the settings page.
///
/// Returns `(page_widget, list_box, sorted_names)` so the settings page
/// can refresh the picker list on back-navigation.
fn build_picker_page(
    state: &Rc<RefCell<SettingsState>>,
    popover: &gtk4::Popover,
    stack: &gtk4::Stack,
    on_select: impl Fn(String) + 'static,
) -> (gtk4::Box, gtk4::ListBox, Rc<RefCell<Vec<String>>>) {
    let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let list_box = gtk4::ListBox::new();
    list_box.set_selection_mode(gtk4::SelectionMode::None);
    list_box.add_css_class("boxed-list");

    // Build initial content from state.
    let sorted_names = Rc::new(RefCell::new(Vec::<String>::new()));
    refresh_picker_list(&list_box, &state.borrow(), &sorted_names);

    let popover_weak = popover.downgrade();
    let names_ref = Rc::clone(&sorted_names);
    list_box.connect_row_activated(move |_, row| {
        let idx = row.index();
        let names = names_ref.borrow();
        if let Some(profile_name) = names.get(idx as usize) {
            on_select(profile_name.clone());
            if let Some(p) = popover_weak.upgrade() {
                p.popdown();
            }
        }
    });

    vbox.append(&list_box);

    // Separator between list and gear button.
    let separator = gtk4::Separator::new(gtk4::Orientation::Horizontal);
    separator.set_margin_top(4);
    vbox.append(&separator);

    // Gear button placeholder — wired by the caller to switch stack pages.
    let gear_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    gear_box.set_halign(gtk4::Align::End);
    gear_box.set_margin_top(4);
    gear_box.set_margin_bottom(4);
    gear_box.set_margin_end(4);

    let gear_button = gtk4::Button::from_icon_name("emblem-system-symbolic");
    gear_button.add_css_class("flat");
    gear_button.set_tooltip_text(Some("Profile Preferences"));
    let stack_weak = stack.downgrade();
    gear_button.connect_clicked(move |_| {
        if let Some(s) = stack_weak.upgrade() {
            s.set_visible_child_name("settings");
        }
    });

    gear_box.append(&gear_button);
    vbox.append(&gear_box);

    (vbox, list_box, sorted_names)
}

/// Refreshes the picker list rows from current state.
///
/// Clears existing rows and rebuilds from the state's profiles and
/// default_profile. Updates the shared sorted-names vector so the
/// row-activated handler maps indices correctly.
fn refresh_picker_list(
    list_box: &gtk4::ListBox,
    state: &SettingsState,
    sorted_names: &Rc<RefCell<Vec<String>>>,
) {
    while let Some(row) = list_box.row_at_index(0) {
        list_box.remove(&row);
    }

    let mut names: Vec<String> = state.profiles.keys().cloned().collect();
    names.sort();

    for name in &names {
        let row = build_profile_row(name, name == &state.default_profile);
        list_box.append(&row);
    }

    *sorted_names.borrow_mut() = names;
}

/// Builds a single picker-page profile row with a name label and optional check icon.
///
/// The row contains a horizontal box with the profile name on the left and
/// a check icon on the right when the profile is the default.
fn build_profile_row(name: &str, is_default: bool) -> gtk4::ListBoxRow {
    let hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    hbox.set_margin_start(8);
    hbox.set_margin_end(8);
    hbox.set_margin_top(4);
    hbox.set_margin_bottom(4);

    let label = gtk4::Label::new(Some(name));
    label.set_halign(gtk4::Align::Start);
    label.set_hexpand(true);
    hbox.append(&label);

    if is_default {
        let check = gtk4::Image::from_icon_name("object-select-symbolic");
        check.set_halign(gtk4::Align::End);
        hbox.append(&check);
    }

    let row = gtk4::ListBoxRow::new();
    row.set_child(Some(&hbox));
    row.set_activatable(true);
    row
}

// ===========================================================================
// Settings page
// ===========================================================================

/// Shared mutable state for the settings view.
///
/// Holds a snapshot of profiles and the default profile name. Mutations here
/// are pushed to the `Application` for persistence via `update_profiles()`.
struct SettingsState {
    /// Current profiles (cloned from config, mutated by the UI).
    profiles: HashMap<String, Profile>,
    /// Current default profile name.
    default_profile: String,
    /// Currently selected profile name for editing.
    selected: Option<String>,
}

/// Builds the settings page with a profile list, CRUD buttons, and editor.
///
/// Layout:
/// - Header: back button + "Profiles" title
/// - Profile list with star-toggle for default
/// - New / Delete buttons
/// - Editor fields for the selected profile
///
/// `picker_list` and `picker_names` are the picker page's list widget and
/// sorted-names cache, passed in so the back button can refresh them.
fn build_settings_page(
    state: &Rc<RefCell<SettingsState>>,
    stack: &gtk4::Stack,
    picker_list: &gtk4::ListBox,
    picker_names: &Rc<RefCell<Vec<String>>>,
) -> gtk4::Box {
    let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    // --- Header: back button + title ---
    let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    header.set_margin_start(8);
    header.set_margin_end(8);
    header.set_margin_top(8);
    header.set_margin_bottom(4);

    let back_button = gtk4::Button::from_icon_name("go-previous-symbolic");
    back_button.add_css_class("flat");
    back_button.set_tooltip_text(Some("Back to profile picker"));
    header.append(&back_button);

    let title = gtk4::Label::new(Some("Profiles"));
    title.add_css_class("heading");
    title.set_hexpand(true);
    title.set_halign(gtk4::Align::Center);
    header.append(&title);

    // Invisible spacer to keep title centered.
    let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    spacer.set_width_request(34);
    header.append(&spacer);

    vbox.append(&header);
    vbox.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

    // --- Profile list ---
    let list_box = gtk4::ListBox::new();
    list_box.set_selection_mode(gtk4::SelectionMode::Single);
    list_box.add_css_class("boxed-list");
    list_box.set_margin_start(8);
    list_box.set_margin_end(8);
    list_box.set_margin_top(8);

    let scrolled = gtk4::ScrolledWindow::new();
    scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    scrolled.set_max_content_height(180);
    scrolled.set_propagate_natural_height(true);
    scrolled.set_child(Some(&list_box));
    vbox.append(&scrolled);

    // --- CRUD buttons ---
    let btn_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    btn_box.set_margin_start(8);
    btn_box.set_margin_end(8);
    btn_box.set_margin_top(8);

    let new_button = gtk4::Button::with_label("+ New");
    new_button.add_css_class("flat");
    btn_box.append(&new_button);

    let btn_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    btn_spacer.set_hexpand(true);
    btn_box.append(&btn_spacer);

    let delete_button = gtk4::Button::with_label("Delete");
    delete_button.add_css_class("flat");
    delete_button.add_css_class("destructive-action");
    delete_button.set_sensitive(false);
    btn_box.append(&delete_button);

    vbox.append(&btn_box);

    // --- Editor separator ---
    let editor_sep = gtk4::Separator::new(gtk4::Orientation::Horizontal);
    editor_sep.set_margin_top(8);
    vbox.append(&editor_sep);

    // --- Editor section ---
    let editor_label = gtk4::Label::new(None);
    editor_label.set_margin_start(8);
    editor_label.set_margin_top(8);
    editor_label.add_css_class("dim-label");
    editor_label.set_halign(gtk4::Align::Start);
    vbox.append(&editor_label);

    let editor_box = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    editor_box.set_margin_start(8);
    editor_box.set_margin_end(8);
    editor_box.set_margin_top(4);
    editor_box.set_margin_bottom(8);

    // Color Scheme dropdown.
    let scheme_row = build_field_row("Color Scheme");
    let scheme_dropdown = gtk4::DropDown::from_strings(&[""]);
    scheme_dropdown.set_hexpand(true);
    scheme_row.append(&scheme_dropdown);
    editor_box.append(&scheme_row);

    // Shell entry.
    let shell_row = build_field_row("Shell");
    let shell_entry = gtk4::Entry::new();
    shell_entry.set_placeholder_text(Some("(global default)"));
    shell_entry.set_hexpand(true);
    shell_row.append(&shell_entry);
    editor_box.append(&shell_row);

    // Working Directory entry.
    let workdir_row = build_field_row("Working Dir");
    let workdir_entry = gtk4::Entry::new();
    workdir_entry.set_placeholder_text(Some("~"));
    workdir_entry.set_hexpand(true);
    workdir_row.append(&workdir_entry);
    editor_box.append(&workdir_row);

    vbox.append(&editor_box);

    // Initially hide editor until a profile is selected.
    editor_label.set_visible(false);
    editor_box.set_visible(false);

    // --- Build the scheme list for the dropdown ---
    let scheme_names = build_scheme_name_list(&state.borrow().profiles);
    let scheme_strs: Vec<&str> = scheme_names.iter().map(|s| s.as_str()).collect();
    let scheme_model = gtk4::StringList::new(&scheme_strs);
    scheme_dropdown.set_model(Some(&scheme_model));

    let scheme_names = Rc::new(scheme_names);

    // Guard: prevents the dropdown's selected-notify handler from firing
    // during programmatic updates (e.g. when selecting a different profile
    // in the list and populating the editor fields).
    let updating_editor = Rc::new(Cell::new(false));

    // Counter for generating new profile names.
    let profile_counter = Rc::new(Cell::new(1u32));

    // Populate the profile list (with star buttons wired up).
    populate_settings_list(&list_box, state, &delete_button);

    // --- Wire up back button ---
    {
        let stack_weak = stack.downgrade();
        let state_ref = Rc::clone(state);
        let picker_list_ref = picker_list.clone();
        let picker_names_ref = Rc::clone(picker_names);
        back_button.connect_clicked(move |_| {
            if let Some(s) = stack_weak.upgrade() {
                // Refresh the picker list to reflect any profile changes.
                let st = state_ref.borrow();
                refresh_picker_list(&picker_list_ref, &st, &picker_names_ref);
                s.set_visible_child_name("picker");
            }
        });
    }

    // --- Wire up list selection -> editor ---
    {
        let state_ref = Rc::clone(state);
        let editor_label_ref = editor_label.clone();
        let editor_box_ref = editor_box.clone();
        let scheme_dropdown_ref = scheme_dropdown.clone();
        let shell_entry_ref = shell_entry.clone();
        let workdir_entry_ref = workdir_entry.clone();
        let scheme_names_ref = Rc::clone(&scheme_names);
        let delete_button_ref = delete_button.clone();
        let updating_ref = Rc::clone(&updating_editor);

        list_box.connect_row_selected(move |_, row| {
            let Some(row) = row else {
                editor_label_ref.set_visible(false);
                editor_box_ref.set_visible(false);
                state_ref.borrow_mut().selected = None;
                return;
            };

            let idx = row.index() as usize;
            let st = state_ref.borrow();
            let mut names: Vec<String> = st.profiles.keys().cloned().collect();
            names.sort();

            let Some(name) = names.get(idx).cloned() else {
                return;
            };
            let Some(profile) = st.profiles.get(&name).cloned() else {
                return;
            };

            // Update editor label.
            editor_label_ref.set_text(&format!("Editing: {name}"));
            editor_label_ref.set_visible(true);
            editor_box_ref.set_visible(true);

            // Guard: programmatic dropdown update, do not fire persist.
            updating_ref.set(true);

            // Set scheme dropdown to current value.
            if let Some(pos) = scheme_names_ref
                .iter()
                .position(|s| s == &profile.color_scheme)
            {
                scheme_dropdown_ref.set_selected(pos as u32);
            } else {
                scheme_dropdown_ref.set_selected(0);
            }

            updating_ref.set(false);

            // Set shell entry.
            shell_entry_ref.set_text(profile.shell.as_deref().unwrap_or(""));

            // Set working directory entry.
            workdir_entry_ref.set_text(profile.working_directory.as_deref().unwrap_or(""));

            // Update delete button sensitivity.
            let can_delete = st.profiles.len() > 1 && name != st.default_profile;
            delete_button_ref.set_sensitive(can_delete);

            drop(st);
            state_ref.borrow_mut().selected = Some(name);
        });
    }

    // --- Wire up scheme dropdown change ---
    {
        let state_ref = Rc::clone(state);
        let scheme_names_ref = Rc::clone(&scheme_names);
        let updating_ref = Rc::clone(&updating_editor);
        scheme_dropdown.connect_selected_notify(move |dd| {
            if updating_ref.get() {
                return;
            }
            let idx = dd.selected() as usize;
            let Some(scheme_name) = scheme_names_ref.get(idx) else {
                return;
            };
            let mut st = state_ref.borrow_mut();
            let Some(ref sel) = st.selected else { return };
            let sel = sel.clone();
            if let Some(profile) = st.profiles.get_mut(&sel) {
                if profile.color_scheme != *scheme_name {
                    profile.color_scheme = scheme_name.clone();
                    drop(st);
                    push_to_application(&state_ref);
                }
            }
        });
    }

    // --- Wire up shell entry (apply on focus-out or Enter) ---
    {
        let state_ref = Rc::clone(state);
        let state_ref2 = Rc::clone(state);
        let entry = shell_entry.clone();
        shell_entry.connect_activate(move |e| {
            apply_shell_entry(e, &state_ref);
        });
        let focus_controller = gtk4::EventControllerFocus::new();
        let entry_ref = entry.clone();
        focus_controller.connect_leave(move |_| {
            apply_shell_entry(&entry_ref, &state_ref2);
        });
        entry.add_controller(focus_controller);
    }

    // --- Wire up workdir entry (apply on focus-out or Enter) ---
    {
        let state_ref = Rc::clone(state);
        let state_ref2 = Rc::clone(state);
        let entry = workdir_entry.clone();
        workdir_entry.connect_activate(move |e| {
            apply_workdir_entry(e, &state_ref);
        });
        let focus_controller = gtk4::EventControllerFocus::new();
        let entry_ref = entry.clone();
        focus_controller.connect_leave(move |_| {
            apply_workdir_entry(&entry_ref, &state_ref2);
        });
        entry.add_controller(focus_controller);
    }

    // --- Wire up New button ---
    {
        let state_ref = Rc::clone(state);
        let list_ref = list_box.clone();
        let counter_ref = Rc::clone(&profile_counter);
        let delete_ref = delete_button.clone();
        new_button.connect_clicked(move |_| {
            let new_name = {
                let st = state_ref.borrow();
                let mut n = counter_ref.get();
                loop {
                    let candidate = format!("profile-{n}");
                    if !st.profiles.contains_key(&candidate) {
                        counter_ref.set(n + 1);
                        break candidate;
                    }
                    n += 1;
                }
            };

            {
                let mut st = state_ref.borrow_mut();
                st.profiles.insert(new_name.clone(), Profile::default());
            }

            push_to_application(&state_ref);
            populate_settings_list(&list_ref, &state_ref, &delete_ref);

            // Find the row index for the new profile, then select it.
            // The borrow must be dropped before select_row() because it
            // synchronously emits row-selected which borrows state mutably.
            let row_idx = {
                let st = state_ref.borrow();
                let mut names: Vec<String> = st.profiles.keys().cloned().collect();
                names.sort();
                names.iter().position(|n| n == &new_name).map(|i| i as i32)
            };
            if let Some(idx) = row_idx {
                if let Some(row) = list_ref.row_at_index(idx) {
                    list_ref.select_row(Some(&row));
                }
            }
        });
    }

    // --- Wire up Delete button ---
    {
        let state_ref = Rc::clone(state);
        let list_ref = list_box;
        let editor_label_ref = editor_label;
        let editor_box_ref = editor_box;
        let delete_ref = delete_button.clone();
        delete_button.connect_clicked(move |_| {
            let to_delete = {
                let st = state_ref.borrow();
                let Some(ref sel) = st.selected else { return };
                // Cannot delete the default profile or the last profile.
                if st.profiles.len() <= 1 || sel == &st.default_profile {
                    return;
                }
                sel.clone()
            };

            // Remove pane references to the deleted profile by reverting to default.
            revert_panes_using_profile(&to_delete);

            {
                let mut st = state_ref.borrow_mut();
                st.profiles.remove(&to_delete);
                st.selected = None;
            }

            push_to_application(&state_ref);
            populate_settings_list(&list_ref, &state_ref, &delete_ref);

            editor_label_ref.set_visible(false);
            editor_box_ref.set_visible(false);
            delete_ref.set_sensitive(false);
        });
    }

    vbox
}

/// Builds a labeled field row for the editor section.
///
/// Returns a horizontal box with the label on the left, ready for a
/// widget to be appended on the right.
fn build_field_row(label_text: &str) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);

    let label = gtk4::Label::new(Some(label_text));
    label.set_width_request(100);
    label.set_halign(gtk4::Align::Start);
    label.add_css_class("dim-label");
    row.append(&label);

    row
}

/// Builds a sorted list of all available color scheme names.
///
/// Combines bundled scheme names with any user-defined schemes from the
/// profiles that reference non-bundled schemes. The result is sorted
/// alphabetically.
fn build_scheme_name_list(profiles: &HashMap<String, Profile>) -> Vec<String> {
    let mut names: Vec<String> = tililix_core::color_scheme::bundled_color_schemes()
        .keys()
        .cloned()
        .collect();

    // Add any scheme names referenced by profiles that aren't bundled.
    for profile in profiles.values() {
        if !names.contains(&profile.color_scheme) {
            names.push(profile.color_scheme.clone());
        }
    }

    names.sort();
    names
}

/// Populates (or rebuilds) the settings-page profile list.
///
/// Clears existing rows and creates a new row for each profile. Each row
/// has the profile name and a star toggle button for setting it as default.
/// Clicking the star updates the state, persists to the application, and
/// rebuilds the list to reflect the new default.
fn populate_settings_list(
    list_box: &gtk4::ListBox,
    state: &Rc<RefCell<SettingsState>>,
    delete_button: &gtk4::Button,
) {
    // Remove all existing rows.
    while let Some(row) = list_box.row_at_index(0) {
        list_box.remove(&row);
    }

    let st = state.borrow();
    let mut names: Vec<String> = st.profiles.keys().cloned().collect();
    names.sort();

    for name in &names {
        let is_default = name == &st.default_profile;
        let row = build_settings_profile_row(name, is_default, state, list_box, delete_button);
        list_box.append(&row);
    }
}

/// Builds a single settings-page profile row with name and default-star toggle.
///
/// The row shows the profile name on the left and a star button on the
/// right. Clicking the star sets this profile as the default, persists the
/// change, and rebuilds the list to show the updated star state.
fn build_settings_profile_row(
    name: &str,
    is_default: bool,
    state: &Rc<RefCell<SettingsState>>,
    list_box: &gtk4::ListBox,
    delete_button: &gtk4::Button,
) -> gtk4::ListBoxRow {
    let hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    hbox.set_margin_start(8);
    hbox.set_margin_end(8);
    hbox.set_margin_top(4);
    hbox.set_margin_bottom(4);

    let label = gtk4::Label::new(Some(name));
    label.set_halign(gtk4::Align::Start);
    label.set_hexpand(true);
    hbox.append(&label);

    let star_icon = if is_default {
        "starred-symbolic"
    } else {
        "non-starred-symbolic"
    };
    let star_button = gtk4::Button::from_icon_name(star_icon);
    star_button.add_css_class("flat");
    star_button.set_tooltip_text(Some(if is_default {
        "Default profile"
    } else {
        "Set as default"
    }));

    // Wire up star button to set this profile as default (only if not
    // already the default).
    if !is_default {
        let state_ref = Rc::clone(state);
        let list_ref = list_box.clone();
        let delete_ref = delete_button.clone();
        let profile_name = name.to_string();
        star_button.connect_clicked(move |_| {
            {
                let mut st = state_ref.borrow_mut();
                st.default_profile = profile_name.clone();
            }
            push_to_application(&state_ref);
            populate_settings_list(&list_ref, &state_ref, &delete_ref);
        });
    }

    hbox.append(&star_button);

    let row = gtk4::ListBoxRow::new();
    row.set_child(Some(&hbox));
    row.set_activatable(true);
    row
}

/// Applies the shell entry value to the selected profile.
///
/// Empty text is stored as `None` (inherit global default). Only pushes
/// to the application if the value actually changed.
fn apply_shell_entry(entry: &gtk4::Entry, state: &Rc<RefCell<SettingsState>>) {
    let text = entry.text().to_string();
    let new_val = if text.is_empty() { None } else { Some(text) };

    let mut st = state.borrow_mut();
    let Some(ref sel) = st.selected else { return };
    let sel = sel.clone();
    if let Some(profile) = st.profiles.get_mut(&sel) {
        if profile.shell != new_val {
            profile.shell = new_val;
            drop(st);
            push_to_application(state);
        }
    }
}

/// Applies the working directory entry value to the selected profile.
///
/// Empty text is stored as `None` (inherit global default). Only pushes
/// to the application if the value actually changed.
fn apply_workdir_entry(entry: &gtk4::Entry, state: &Rc<RefCell<SettingsState>>) {
    let text = entry.text().to_string();
    let new_val = if text.is_empty() { None } else { Some(text) };

    let mut st = state.borrow_mut();
    let Some(ref sel) = st.selected else { return };
    let sel = sel.clone();
    if let Some(profile) = st.profiles.get_mut(&sel) {
        if profile.working_directory != new_val {
            profile.working_directory = new_val;
            drop(st);
            push_to_application(state);
        }
    }
}

/// Pushes the current settings state to the application for persistence.
///
/// Gets the `Application` singleton and calls `update_profiles()` with
/// the current profiles and default profile name from state.
fn push_to_application(state: &Rc<RefCell<SettingsState>>) {
    let st = state.borrow();
    let Some(app) = gio::Application::default()
        .and_then(|a| a.downcast::<crate::application::Application>().ok())
    else {
        return;
    };
    app.update_profiles(st.default_profile.clone(), st.profiles.clone());
}

/// Reverts every pane that references a profile being deleted to the default
/// (`set_pane_profile(.., None)`), collecting each op's summary and applying
/// them as one merged reconcile. `NoOp`s are skipped.
fn revert_panes_using_profile(profile_name: &str) {
    let Some(app) = gio::Application::default()
        .and_then(|a| a.downcast::<crate::application::Application>().ok())
    else {
        return;
    };
    let parts: Vec<tililix_core::ChangeSummary> = {
        let ws = app.workspace();
        let mut ws = ws.borrow_mut();
        let mut parts = Vec::new();
        let targets: Vec<(tililix_core::SessionId, tililix_core::PaneId)> = ws
            .sessions()
            .flat_map(|s| {
                s.layout
                    .leaves()
                    .into_iter()
                    .filter(|pid| {
                        s.layout
                            .find_leaf(*pid)
                            .and_then(|leaf| leaf.profile.as_deref())
                            .is_some_and(|p| p == profile_name)
                    })
                    .map(move |pid| (s.id, pid))
            })
            .collect();
        for (sid, pid) in targets {
            match ws.set_pane_profile(sid, pid, None) {
                Ok(summary) => parts.push(summary),
                Err(tililix_core::OpError::NoOp) => {}
                Err(e) => log::warn!("profile delete: set_pane_profile refused: {e}"),
            }
        }
        parts
    };
    if !parts.is_empty() {
        let merged = crate::reconcile::merge_summaries(&parts);
        crate::reconcile::apply(&app, &merged);
    }
}
