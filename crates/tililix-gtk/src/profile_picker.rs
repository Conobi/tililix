//! Profile popovers: a creation picker and the profile settings view.
//!
//! A creation picker, opened by holding a creation button. The profile list
//! is the primary control and sits on top, with a check on the profile a
//! plain click would have used; the context dot row sits under a separator
//! and only *arms* a colour. Choosing a profile row hands the name and the
//! armed colour to one callback and closes the popover.
//!
//! A gear button transitions from the picker list to a CRUD settings view
//! (via a `GtkStack`), where the user can create, delete, rename,
//! set-as-default, and edit profile fields (color scheme, shell, working
//! directory). The same settings view is reachable on its own through
//! `win.profiles`. Changes are instant-apply with debounced write-back;
//! a rename also runs through `Workspace::rename_profile` so every pane on
//! the old name follows.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::prelude::*;
use tililix_core::Profile;

/// Builds the creation picker: a sorted profile list (the profile a plain
/// click would have used is marked with a check) above a separated arming
/// row of context dots, a "no colour" affordance and the settings gear.
///
/// `indicated_profile` is the profile creation would resolve to on its own —
/// the global default for a new tab, the parent pane's profile for a split.
///
/// Clicking a dot only *arms* a colour (toggling the same dot, or clicking
/// the "no colour" affordance, disarms it) and re-renders the row with the
/// selection ring; nothing is created. Clicking a profile row calls
/// `on_choice(name, armed_context)` and closes. The dots are harmonized
/// against `dots_profile` (the focused pane's scheme, or the global colours
/// when no pane is live).
pub fn build_creation_picker(
    profiles: &HashMap<String, Profile>,
    default_profile: &str,
    indicated_profile: &str,
    anchor: &impl IsA<gtk4::Widget>,
    dots_profile: tililix_core::context::SchemeColorProfile,
    on_choice: impl Fn(String, Option<tililix_core::context::ContextTag>) + 'static,
) -> gtk4::Popover {
    use tililix_core::context::ContextTag;

    let popover = gtk4::Popover::new();
    popover.set_autohide(true);
    popover.set_parent(anchor.as_ref());
    // Unparent on close to avoid leaking a hidden popover per hold.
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
    let armed: Rc<RefCell<Option<ContextTag>>> = Rc::new(RefCell::new(None));

    let stack = gtk4::Stack::new();
    stack.set_transition_type(gtk4::StackTransitionType::SlideLeftRight);
    stack.set_transition_duration(200);

    let on_select = {
        let armed = armed.clone();
        move |name: String| {
            let tag = armed.borrow().clone();
            on_choice(name, tag);
        }
    };
    let page = build_picker_page(&state, &popover, &stack, indicated_profile, on_select);

    // The arming row, re-rendered on every click so the ring follows the
    // armed colour.
    render_arming_row(&page.dot_slot, &Rc::new(dots_profile), &armed);

    stack.add_named(&page.page, Some("picker"));
    let settings_page =
        build_settings_page(&state, &stack, &page.list, &page.names, indicated_profile);
    stack.add_named(&settings_page, Some("settings"));
    stack.set_visible_child_name("picker");

    popover.set_child(Some(&stack));
    // Give the settings view enough room.
    popover.set_width_request(360);
    popover
}

/// Renders the arming row into `slot`: the harmonized context dots followed
/// by the "no colour" affordance, both reflecting `armed`.
///
/// A dot click writes `armed` and re-renders; the same dot again, or the
/// "no colour" affordance, clears it. Nothing here creates anything — the
/// profile row is the only commit.
///
/// The buttons are descendants of `slot`, so every closure captures it
/// weakly: a strong capture would be a reference cycle outliving the popover.
fn render_arming_row(
    slot: &gtk4::Box,
    profile: &Rc<tililix_core::context::SchemeColorProfile>,
    armed: &Rc<RefCell<Option<tililix_core::context::ContextTag>>>,
) {
    use tililix_core::context::{ContextColorSpec, ContextTag, CONTEXT_SEEDS};

    while let Some(child) = slot.first_child() {
        slot.remove(&child);
    }
    // The borrow ends here, before any widget is built or any handler runs.
    let active = armed.borrow().as_ref().map(|t| t.color.clone());

    let weak_slot = slot.downgrade();
    let rerender = {
        let slot = weak_slot.clone();
        let profile = profile.clone();
        let armed = armed.clone();
        move || {
            if let Some(slot) = slot.upgrade() {
                render_arming_row(&slot, &profile, &armed);
            }
        }
    };

    let on_click = {
        let armed = armed.clone();
        let active = active.clone();
        let rerender = rerender.clone();
        move |seed_index: usize| {
            let seed = &CONTEXT_SEEDS[seed_index];
            let same = active.as_ref().is_some_and(|a| {
                matches!(a, ContextColorSpec::Harmonized { hue, .. } if (*hue - seed.hue).abs() < 1.0)
            });
            *armed.borrow_mut() = if same {
                None
            } else {
                Some(ContextTag {
                    color: ContextColorSpec::Harmonized {
                        hue: seed.hue,
                        chroma: seed.chroma,
                    },
                })
            };
            rerender();
        }
    };
    let on_fixed = {
        let armed = armed.clone();
        let rerender = rerender.clone();
        move |r: u8, g: u8, b: u8| {
            *armed.borrow_mut() = Some(ContextTag {
                color: ContextColorSpec::Fixed(tililix_core::HexColor { r, g, b }),
            });
            rerender();
        }
    };
    // This row is torn down and rebuilt on every click, so the reader below
    // only ever has to report the armed colour of the row it belongs to.
    let active_now: crate::context_menu::ActiveSpec = {
        let armed = armed.clone();
        Rc::new(move || armed.borrow().as_ref().map(|t| t.color.clone()))
    };
    let dots = crate::context_menu::build_dot_menu(profile, active_now, on_click, on_fixed);
    slot.append(&dots);

    let clear = {
        let armed = armed.clone();
        let rerender = rerender;
        move || {
            *armed.borrow_mut() = None;
            rerender();
        }
    };
    slot.append(&build_no_colour_button(active.is_none(), clear));
}

/// Builds the "no colour" affordance: a crossed-out dot that clears the
/// armed colour, ringed while nothing is armed so the disarmed state is as
/// visible as an armed one.
fn build_no_colour_button(is_active: bool, on_clear: impl Fn() + 'static) -> gtk4::Button {
    let area = gtk4::DrawingArea::new();
    area.set_content_width(12);
    area.set_content_height(12);
    area.set_draw_func(move |da, cr, width, height| {
        let cx = width as f64 / 2.0;
        let cy = height as f64 / 2.0;
        let color = da.color();
        cr.set_source_rgba(
            color.red() as f64,
            color.green() as f64,
            color.blue() as f64,
            0.7,
        );
        cr.set_line_width(1.0);
        cr.arc(cx, cy, 4.0, 0.0, 2.0 * std::f64::consts::PI);
        let _ = cr.stroke();
        // The slash, drawn corner to corner across the circle.
        let d = 4.0 * std::f64::consts::FRAC_1_SQRT_2;
        cr.move_to(cx - d, cy + d);
        cr.line_to(cx + d, cy - d);
        let _ = cr.stroke();
        if is_active {
            cr.arc(cx, cy, 5.5, 0.0, 2.0 * std::f64::consts::PI);
            let _ = cr.stroke();
        }
    });

    let button = gtk4::Button::new();
    button.set_child(Some(&area));
    button.set_valign(gtk4::Align::Center);
    button.add_css_class("flat");
    button.add_css_class("circular");
    button.add_css_class("context-none");
    button.set_tooltip_text(Some("No color"));
    button.update_property(&[gtk4::accessible::Property::Label("No color")]);
    button.connect_clicked(move |_| on_clear());
    button
}

/// Builds the profile settings (CRUD) popover on its own, opened from
/// `win.profiles`. Reuses the picker's stack so the gear/back navigation
/// stays coherent; a row click in the picker page only closes the popover.
pub fn build_profile_settings(
    profiles: &HashMap<String, Profile>,
    default_profile: &str,
    anchor: &impl IsA<gtk4::Widget>,
) -> gtk4::Popover {
    let popover = gtk4::Popover::new();
    popover.set_autohide(true);
    popover.set_parent(anchor.as_ref());
    popover.connect_closed(|p| {
        p.unparent();
    });
    let state = Rc::new(RefCell::new(SettingsState {
        profiles: profiles.clone(),
        default_profile: default_profile.to_string(),
        selected: None,
    }));
    let stack = gtk4::Stack::new();
    let page = build_picker_page(&state, &popover, &stack, default_profile, |_name| {});
    stack.add_named(&page.page, Some("picker"));
    let settings_page =
        build_settings_page(&state, &stack, &page.list, &page.names, default_profile);
    stack.add_named(&settings_page, Some("settings"));
    stack.set_visible_child_name("settings");
    popover.set_child(Some(&stack));
    popover.set_width_request(360);
    popover
}

// ===========================================================================
// Picker page
// ===========================================================================

/// The picker page and the handles its callers keep hold of.
struct PickerPage {
    /// The page widget added to the stack.
    page: gtk4::Box,
    /// The profile list, refreshed on back-navigation from the settings page.
    list: gtk4::ListBox,
    /// The list's sorted names, so a row index maps back to a profile.
    names: Rc<RefCell<Vec<String>>>,
    /// The empty slot in the bottom row where the arming row is rendered.
    dot_slot: gtk4::Box,
}

/// Builds the picker page: the profile list on top, then a separator, then a
/// bottom row holding the arming row's slot and the settings gear.
///
/// `indicated` is the profile marked with a check — the one creation would
/// have used without a choice. Clicking a profile name calls `on_select` and
/// closes the popover; the gear switches the stack to the settings page.
fn build_picker_page(
    state: &Rc<RefCell<SettingsState>>,
    popover: &gtk4::Popover,
    stack: &gtk4::Stack,
    indicated: &str,
    on_select: impl Fn(String) + 'static,
) -> PickerPage {
    let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let list_box = gtk4::ListBox::new();
    list_box.set_selection_mode(gtk4::SelectionMode::None);
    list_box.add_css_class("boxed-list");

    // Build initial content from state.
    let sorted_names = Rc::new(RefCell::new(Vec::<String>::new()));
    refresh_picker_list(&list_box, &state.borrow(), &sorted_names, indicated);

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

    // The separator is what makes the colour row secondary: the profiles are
    // the choice, everything under the line only decorates it.
    let separator = gtk4::Separator::new(gtk4::Orientation::Horizontal);
    separator.set_margin_top(4);
    vbox.append(&separator);

    let bottom_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    bottom_row.set_margin_top(4);
    bottom_row.set_margin_bottom(4);
    bottom_row.set_margin_start(4);
    bottom_row.set_margin_end(4);

    // Filled by `render_arming_row`; left empty by the settings-only popover.
    let dot_slot = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    dot_slot.set_valign(gtk4::Align::Center);
    bottom_row.append(&dot_slot);

    let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    bottom_row.append(&spacer);

    let gear_button = gtk4::Button::from_icon_name("emblem-system-symbolic");
    gear_button.add_css_class("flat");
    gear_button.set_valign(gtk4::Align::Center);
    gear_button.set_tooltip_text(Some("Profile Preferences"));
    gear_button.update_property(&[gtk4::accessible::Property::Label("Profile Preferences")]);
    let stack_weak = stack.downgrade();
    gear_button.connect_clicked(move |_| {
        if let Some(s) = stack_weak.upgrade() {
            s.set_visible_child_name("settings");
        }
    });

    bottom_row.append(&gear_button);
    vbox.append(&bottom_row);

    PickerPage {
        page: vbox,
        list: list_box,
        names: sorted_names,
        dot_slot,
    }
}

/// Refreshes the picker list rows from current state.
///
/// Clears existing rows and rebuilds from the state's profiles, checking the
/// row named by `indicated`. Updates the shared sorted-names vector so the
/// row-activated handler maps indices correctly.
fn refresh_picker_list(
    list_box: &gtk4::ListBox,
    state: &SettingsState,
    sorted_names: &Rc<RefCell<Vec<String>>>,
    indicated: &str,
) {
    while let Some(row) = list_box.row_at_index(0) {
        list_box.remove(&row);
    }

    let mut names: Vec<String> = state.profiles.keys().cloned().collect();
    names.sort();

    for name in &names {
        let row = build_profile_row(name, name == indicated);
        list_box.append(&row);
    }

    *sorted_names.borrow_mut() = names;
}

/// Builds a single picker-page profile row: the name on the left and, when
/// `is_indicated`, the check marking the profile creation would use anyway.
///
/// The row carries the profile name as its accessible name so the AT-SPI
/// harness can address it without reading the label child.
fn build_profile_row(name: &str, is_indicated: bool) -> gtk4::ListBoxRow {
    let hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    hbox.set_margin_start(8);
    hbox.set_margin_end(8);
    hbox.set_margin_top(4);
    hbox.set_margin_bottom(4);

    let label = gtk4::Label::new(Some(name));
    label.set_halign(gtk4::Align::Start);
    label.set_hexpand(true);
    hbox.append(&label);

    if is_indicated {
        let check = gtk4::Image::from_icon_name("object-select-symbolic");
        check.set_halign(gtk4::Align::End);
        check.set_tooltip_text(Some("Used when you do not choose"));
        check.update_property(&[gtk4::accessible::Property::Label("Default profile")]);
        hbox.append(&check);
    }

    let row = gtk4::ListBoxRow::new();
    row.set_child(Some(&hbox));
    row.set_activatable(true);
    row.update_property(&[gtk4::accessible::Property::Label(name)]);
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
/// sorted-names cache, passed in so the back button can refresh them;
/// `indicated` is the profile the refreshed list checks.
fn build_settings_page(
    state: &Rc<RefCell<SettingsState>>,
    stack: &gtk4::Stack,
    picker_list: &gtk4::ListBox,
    picker_names: &Rc<RefCell<Vec<String>>>,
    indicated: &str,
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

    // Name entry (rename through the model).
    let name_row = build_field_row("Name");
    let name_entry = gtk4::Entry::new();
    name_entry.set_hexpand(true);
    name_row.append(&name_entry);
    editor_box.append(&name_row);

    // Inline rename feedback: stays hidden until a name is refused, so a
    // reverted entry is never silent.
    let name_error = gtk4::Label::new(None);
    name_error.set_halign(gtk4::Align::Start);
    name_error.set_margin_start(108);
    name_error.set_wrap(true);
    name_error.add_css_class("error");
    name_error.add_css_class("caption");
    name_error.set_visible(false);
    editor_box.append(&name_error);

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

    // The editor stays allocated (insensitive, with a placeholder) until a
    // profile is selected, so the popover never has to grow: GtkPopover pops
    // itself down when a re-present hands it a surface smaller than its new
    // minimum, which is what happens on X11 without a compositor.
    show_editor_placeholder(&editor_label, &editor_box);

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
        let indicated = indicated.to_string();
        back_button.connect_clicked(move |_| {
            if let Some(s) = stack_weak.upgrade() {
                // Refresh the picker list to reflect any profile changes.
                let st = state_ref.borrow();
                refresh_picker_list(&picker_list_ref, &st, &picker_names_ref, &indicated);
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
        let name_entry_ref = name_entry.clone();
        let name_error_ref = name_error.clone();
        let shell_entry_ref = shell_entry.clone();
        let workdir_entry_ref = workdir_entry.clone();
        let scheme_names_ref = Rc::clone(&scheme_names);
        let delete_button_ref = delete_button.clone();
        let updating_ref = Rc::clone(&updating_editor);

        list_box.connect_row_selected(move |_, row| {
            let Some(row) = row else {
                show_editor_placeholder(&editor_label_ref, &editor_box_ref);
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
            editor_box_ref.set_sensitive(true);
            clear_name_error(&name_entry_ref, &name_error_ref);
            name_entry_ref.set_text(&name);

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

    // --- Wire up name entry (rename on focus-out or Enter) ---
    // Clones are taken here, before the Delete block moves `list_box`.
    {
        let state_ref = Rc::clone(state);
        let state_ref2 = Rc::clone(state);
        let list_ref = list_box.clone();
        let list_ref2 = list_box.clone();
        let delete_ref = delete_button.clone();
        let delete_ref2 = delete_button.clone();
        let entry = name_entry.clone();
        let error_ref = name_error.clone();
        let error_ref2 = name_error.clone();
        name_entry.connect_activate(move |e| {
            apply_name_entry(e, &state_ref, &list_ref, &delete_ref, &error_ref);
        });
        let focus_controller = gtk4::EventControllerFocus::new();
        let entry_ref = entry.clone();
        focus_controller.connect_leave(move |_| {
            apply_name_entry(
                &entry_ref,
                &state_ref2,
                &list_ref2,
                &delete_ref2,
                &error_ref2,
            );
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

            show_editor_placeholder(&editor_label_ref, &editor_box_ref);
            delete_ref.set_sensitive(false);
        });
    }

    vbox
}

/// Renames the selected profile: trims the new name, refuses blank or
/// colliding names with inline feedback (`feedback` label plus the entry's
/// `error` style), moves the config entry (and the default marker if it
/// pointed at the old name), renames every leaf through
/// `Workspace::rename_profile`, pushes the renamed config to the
/// application, applies the rename summary, and rebuilds the list with the
/// renamed row selected.
///
/// Ordering matters: the model rename runs first so the PROFILES hot-reload
/// triggered by the config push resolves every leaf under its new name, and
/// the summary is applied only after that push so the `reprofile` step also
/// resolves the new name against the fresh config. Either step run against
/// the other's stale state would log a resolution warning and paint the
/// default scheme.
fn apply_name_entry(
    entry: &gtk4::Entry,
    state: &Rc<RefCell<SettingsState>>,
    list_box: &gtk4::ListBox,
    delete_button: &gtk4::Button,
    feedback: &gtk4::Label,
) {
    let new = entry.text().trim().to_string();
    // The borrow ends before any GTK call: the entry and the label are only
    // touched once the decision has been made.
    let (refusal, old) = {
        let st = state.borrow();
        let Some(sel) = st.selected.clone() else {
            return;
        };
        let refusal = if new.is_empty() {
            // The model's own rule: `Workspace::rename_profile` answers
            // `OpError::InvalidProfileName` for a blank name.
            Some("A profile name cannot be blank.".to_string())
        } else if new != sel && st.profiles.contains_key(&new) {
            Some(format!("A profile named \"{new}\" already exists."))
        } else {
            None
        };
        (refusal, sel)
    };
    if let Some(reason) = refusal {
        show_name_error(entry, feedback, &reason);
        entry.set_text(&old);
        return;
    }
    clear_name_error(entry, feedback);
    // Unchanged after trimming: the model would answer `NoOp`, and there is
    // nothing to tell the user.
    if new == old {
        return;
    }
    {
        let mut st = state.borrow_mut();
        if let Some(profile) = st.profiles.remove(&old) {
            st.profiles.insert(new.clone(), profile);
        }
        if st.default_profile == old {
            st.default_profile = new.clone();
        }
        st.selected = Some(new.clone());
    }
    let app = gio::Application::default()
        .and_then(|a| a.downcast::<crate::application::Application>().ok());
    // Model first: the borrow is dropped at the semicolon, before the config
    // push and `apply` re-enter GTK.
    let summary = app
        .as_ref()
        .map(|app| app.workspace().borrow_mut().rename_profile(&old, &new));
    push_to_application(state);
    if let Some(app) = app.as_ref() {
        match summary {
            Some(Ok(summary)) => crate::reconcile::apply(app, &summary),
            Some(Err(tililix_core::OpError::NoOp)) | None => {}
            Some(Err(tililix_core::OpError::InvalidProfileName)) => {
                show_name_error(entry, feedback, "A profile name cannot be blank.")
            }
            Some(Err(e)) => log::warn!("profile rename: model refused: {e}"),
        }
    }
    populate_settings_list(list_box, state, delete_button);
    let row_idx = {
        let st = state.borrow();
        let mut names: Vec<String> = st.profiles.keys().cloned().collect();
        names.sort();
        names.iter().position(|n| n == &new).map(|i| i as i32)
    };
    if let Some(row) = row_idx.and_then(|i| list_box.row_at_index(i)) {
        list_box.select_row(Some(&row));
    }
}

/// Marks the name entry as refused: the entry takes the `error` style and
/// the tooltip, and the feedback label spells the reason out.
fn show_name_error(entry: &gtk4::Entry, feedback: &gtk4::Label, reason: &str) {
    entry.add_css_class("error");
    entry.set_tooltip_text(Some(reason));
    feedback.set_text(reason);
    feedback.set_visible(true);
}

/// Clears the name entry's refused state, leaving no stale error behind when
/// the next name is accepted or another profile is selected.
fn clear_name_error(entry: &gtk4::Entry, feedback: &gtk4::Label) {
    entry.remove_css_class("error");
    entry.set_tooltip_text(None);
    feedback.set_text("");
    feedback.set_visible(false);
}

/// Puts the editor in its no-selection state: placeholder caption, fields
/// insensitive, layout unchanged.
fn show_editor_placeholder(editor_label: &gtk4::Label, editor_box: &gtk4::Box) {
    editor_label.set_text("Select a profile to edit");
    editor_box.set_sensitive(false);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the main loop long enough for queued idles to settle.
    fn pump(rounds: usize) {
        let ctx = glib::MainContext::default();
        for _ in 0..rounds {
            ctx.iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Two profiles, so the list has a checked row and an unchecked one.
    fn two_profiles() -> HashMap<String, Profile> {
        HashMap::from([
            ("default".to_string(), Profile::default()),
            ("work".to_string(), Profile::default()),
        ])
    }

    /// Every button in `root`'s subtree carrying `class`, in tree order.
    fn buttons_with_class(root: &gtk4::Widget, class: &str) -> Vec<gtk4::Button> {
        let mut found = Vec::new();
        if root.has_css_class(class) {
            if let Ok(button) = root.clone().downcast::<gtk4::Button>() {
                found.push(button);
            }
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            found.extend(buttons_with_class(&c, class));
            child = c.next_sibling();
        }
        found
    }

    /// The first `GtkListBox` in `root`'s subtree — the picker's profile list.
    fn first_list_box(root: &gtk4::Widget) -> Option<gtk4::ListBox> {
        if let Ok(list) = root.clone().downcast::<gtk4::ListBox>() {
            return Some(list);
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            if let Some(found) = first_list_box(&c) {
                return Some(found);
            }
            child = c.next_sibling();
        }
        None
    }

    /// Whether `row`'s subtree holds an image — the default-profile check.
    fn has_check(row: &gtk4::ListBoxRow) -> bool {
        fn walk(w: &gtk4::Widget) -> bool {
            if w.is::<gtk4::Image>() {
                return true;
            }
            let mut child = w.first_child();
            while let Some(c) = child {
                if walk(&c) {
                    return true;
                }
                child = c.next_sibling();
            }
            false
        }
        walk(row.upcast_ref::<gtk4::Widget>())
    }

    /// Arming a colour must create nothing; only the profile row commits, and
    /// it commits exactly once, carrying whatever colour was armed.
    ///
    /// This is the whole point of the profile-first layout: the dots are a
    /// pre-selection, not a trigger.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh arming_a_dot_creates_nothing_and_the_profile_row_creates_once"]
    fn arming_a_dot_creates_nothing_and_the_profile_row_creates_once() {
        crate::test_display::init_test_display();

        let window = gtk4::Window::new();
        let anchor = gtk4::Button::with_label("anchor");
        window.set_child(Some(&anchor));

        /// One `on_choice` call: the profile chosen and the colour armed.
        type Choice = (String, Option<tililix_core::context::ContextTag>);
        let choices: Rc<RefCell<Vec<Choice>>> = Rc::new(RefCell::new(Vec::new()));
        let sink = choices.clone();
        let popover = build_creation_picker(
            &two_profiles(),
            "default",
            "default",
            &anchor,
            tililix_core::context::SchemeColorProfile::from_color_config(
                &tililix_core::ColorConfig::default(),
            ),
            move |name, tag| sink.borrow_mut().push((name, tag)),
        );
        window.present();
        popover.popup();
        pump(200);

        let root = popover.clone().upcast::<gtk4::Widget>();
        let dots = buttons_with_class(&root, "context-dot");
        assert!(!dots.is_empty(), "the arming row renders context dots");
        dots[0].emit_clicked();
        pump(100);
        assert!(
            choices.borrow().is_empty(),
            "arming a colour must not create anything"
        );

        let list = first_list_box(&root).expect("the picker lists profiles");
        let row = list.row_at_index(1).expect("the second profile row");
        row.activate();
        pump(200);

        let choices = choices.borrow();
        assert_eq!(choices.len(), 1, "a profile row creates exactly once");
        let (name, tag) = &choices[0];
        assert_eq!(name, "work", "the row's own profile is the one created");
        assert!(
            tag.is_some(),
            "the armed colour rides along with the choice"
        );
    }

    /// The check marks the profile creation would have used anyway — the
    /// caller's `indicated_profile`, not always the global default.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_check_marks_the_indicated_profile"]
    fn the_check_marks_the_indicated_profile() {
        crate::test_display::init_test_display();

        let window = gtk4::Window::new();
        let anchor = gtk4::Button::with_label("anchor");
        window.set_child(Some(&anchor));

        // "default" is the global default; "work" is what a split inherits.
        let popover = build_creation_picker(
            &two_profiles(),
            "default",
            "work",
            &anchor,
            tililix_core::context::SchemeColorProfile::from_color_config(
                &tililix_core::ColorConfig::default(),
            ),
            |_, _| {},
        );
        window.present();
        popover.popup();
        pump(200);

        let list =
            first_list_box(&popover.clone().upcast::<gtk4::Widget>()).expect("the profile list");
        let default_row = list.row_at_index(0).expect("the 'default' row");
        let work_row = list.row_at_index(1).expect("the 'work' row");
        assert!(
            !has_check(&default_row),
            "the global default is not what this creation would use"
        );
        assert!(has_check(&work_row), "the inherited profile is checked");
    }
}
