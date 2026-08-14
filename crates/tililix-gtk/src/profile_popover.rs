//! Profile popover: scheme swatch grid, profile dropdown, and CRUD menu.
//!
//! The popover is parented to a pane's overlay wrapper. Its `"main"` stack
//! page shows a profile selector row (dropdown + `[⋯]` CRUD menu) above a
//! `GtkFlowBox` of `SchemeCard` widgets (curated + expandable "all themes").
//! An `"editor"` page, built on demand from [`crate::profile_editor`], is
//! pushed onto the stack when the user edits, creates, or clones a profile.
//!
//! ## Why this module talks to the app only through callbacks
//!
//! `crates/tililix-gtk` compiles as **two separate crates**: a library
//! (`tililix_gtk`, rooted at `lib.rs`, containing this module) and a binary
//! (`tililix`, rooted at `main.rs`, containing `application.rs`,
//! `session.rs`, and `terminal_widget.rs`). The binary depends on the
//! library — never the reverse — so nothing in this file can name
//! `Application`, `SessionWidget`, or `TerminalWidget`. Every operation that
//! needs the live `Config`, `Workspace`, or a terminal's rendering is
//! expressed as a callback on [`ProfileHost`], which `session.rs` builds by
//! closing over the state this module cannot see.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gio::prelude::*;
use gtk4::prelude::*;
use tililix_core::color_scheme::{bundled_color_schemes, featured_scheme_names};
use tililix_core::{Config, PaneId, Profile};

use crate::scheme_card;

/// A side effect the popover cannot perform itself, to run against the live
/// `Workspace` alongside a profile-map commit.
///
/// Both variants are name-based (the popover only ever knows profile names,
/// never which panes reference them), so the host resolves them against the
/// live workspace it has access to and this module does not.
#[derive(Debug, Clone)]
pub enum ProfileUpdateEffect {
    /// No workspace side effect — just commit the new profile map.
    None,
    /// Propagate a profile rename to every pane that references `old`.
    Rename {
        /// The profile's name before the edit.
        old: String,
        /// The profile's name after the edit.
        new: String,
    },
    /// Clear the profile override on every pane that references `name` (the
    /// profile is being deleted, so those panes fall back to the default).
    ClearReferences {
        /// The deleted profile's name.
        name: String,
    },
}

/// Commits a profile CRUD change: the new default profile name, the full
/// new profile map, and an optional workspace-side effect.
///
/// Factored out of [`ProfileHost::update_profiles`] because the bare
/// `Rc<dyn Fn(...)>` trips clippy's `type_complexity` lint.
pub type UpdateProfilesFn = Rc<dyn Fn(String, HashMap<String, Profile>, ProfileUpdateEffect)>;

/// Application-level operations the popover needs but cannot reach directly.
///
/// See the module-level doc comment for why: this module compiles as part
/// of the `tililix_gtk` library crate, while the application state these
/// callbacks touch lives only in the `tililix` binary crate. `session.rs`
/// constructs one of these per pane, closing over its own `Application` and
/// `SessionWidget` handles.
#[derive(Clone)]
pub struct ProfileHost {
    /// Returns a fresh snapshot of the current config. Called at popover
    /// build time and every time the popover is shown, since profiles are
    /// global config and may have changed via another pane's popover.
    pub get_config: Rc<dyn Fn() -> Config>,
    /// Returns this popover's pane's explicit profile override, if any
    /// (`None` means the pane uses the config's default profile).
    pub pane_profile_name: Rc<dyn Fn() -> Option<String>>,
    /// Applies `name` as this popover's pane's active profile: updates the
    /// workspace model, resolves the profile and its color scheme, applies
    /// the scheme to the terminal, and refreshes the pane's gradient
    /// contribution. Mirrors the focused-pane switch path, but always
    /// targets this popover's pane regardless of current focus.
    pub on_profile_selected: Rc<dyn Fn(&str)>,
    /// Commits a profile CRUD change. See [`UpdateProfilesFn`].
    pub update_profiles: UpdateProfilesFn,
}

/// Mutable state shared across the popover's dropdown and CRUD action
/// closures. Held behind a single `Rc` so every closure captures one clone
/// instead of one per field.
struct PopoverState {
    /// Local cache of the profile map, kept in lockstep with what has been
    /// pushed through [`ProfileHost::update_profiles`].
    profiles: RefCell<HashMap<String, Profile>>,
    /// Local cache of the default profile name.
    default_profile: RefCell<String>,
    /// The profile name the dropdown currently shows as selected, if any.
    selected_name: RefCell<Option<String>>,
    /// Sorted profile names in the order they appear in the dropdown's
    /// model, so a `GtkDropDown` position can be mapped back to a name.
    names_list: RefCell<Vec<String>>,
    /// Set while this module is rebuilding the dropdown's model/selection
    /// itself, so the `selected` notify handler ignores its own changes and
    /// only reacts to the user picking a different profile.
    suppress_dropdown_signal: Cell<bool>,
}

/// Builds the profile popover for a specific pane.
///
/// The popover contains a `GtkStack` with a `"main"` page (profile
/// dropdown + CRUD menu, then the scheme swatch grid) and an `"editor"`
/// page built on demand.
///
/// `current_scheme_slug` is the name of the scheme currently active on the
/// pane (used to highlight the selected card). `on_scheme_selected` fires
/// when the user clicks a scheme card, with the scheme name as argument.
/// `pane_id` identifies the pane this popover operates on — profile
/// switches and edits target this pane specifically, not whichever pane
/// currently has focus. `host` supplies the application-level operations
/// this module cannot reach directly (see the module doc comment).
pub fn build_profile_popover(
    current_scheme_slug: &str,
    on_scheme_selected: Rc<dyn Fn(&str)>,
    pane_id: PaneId,
    host: ProfileHost,
) -> (gtk4::Popover, gtk4::Stack) {
    log::debug!("building profile popover for pane {pane_id}");

    let popover = gtk4::Popover::new();
    popover.set_autohide(true);

    let stack = gtk4::Stack::new();
    stack.set_transition_type(gtk4::StackTransitionType::SlideLeftRight);

    let main_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    main_box.set_margin_top(8);
    main_box.set_margin_bottom(8);
    main_box.set_margin_start(8);
    main_box.set_margin_end(8);

    // --- Profile selector row: dropdown + CRUD menu button ---
    let config = (host.get_config)();
    let initial_selection = resolve_initial_selection((host.pane_profile_name)(), &config);

    let state = Rc::new(PopoverState {
        profiles: RefCell::new(config.profiles.clone()),
        default_profile: RefCell::new(config.default_profile.clone()),
        selected_name: RefCell::new(initial_selection.clone()),
        names_list: RefCell::new(Vec::new()),
        suppress_dropdown_signal: Cell::new(false),
    });

    let profile_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);

    let dropdown = gtk4::DropDown::new(None::<gtk4::StringList>, None::<gtk4::Expression>);
    dropdown.set_hexpand(true);
    dropdown.set_tooltip_text(Some("Profile"));

    refresh_dropdown(
        &dropdown,
        &state.names_list,
        &state.suppress_dropdown_signal,
        &config.profiles,
        &config.default_profile,
        initial_selection.as_deref(),
    );

    {
        let state = state.clone();
        let on_profile_selected = host.on_profile_selected.clone();
        dropdown.connect_selected_notify(move |dd| {
            if state.suppress_dropdown_signal.get() {
                return;
            }
            let idx = dd.selected();
            if idx == gtk4::INVALID_LIST_POSITION {
                return;
            }
            let Some(name) = state.names_list.borrow().get(idx as usize).cloned() else {
                return;
            };
            *state.selected_name.borrow_mut() = Some(name.clone());
            on_profile_selected(&name);
        });
    }

    // Refresh from live config each time the popover is shown: profiles are
    // global, so another pane's popover may have added, renamed, or removed
    // one since this popover was built.
    {
        let state = state.clone();
        let dropdown = dropdown.clone();
        let host = host.clone();
        popover.connect_visible_notify(move |pop| {
            if !pop.is_visible() {
                return;
            }
            let config = (host.get_config)();
            let selection = resolve_initial_selection((host.pane_profile_name)(), &config);

            *state.profiles.borrow_mut() = config.profiles.clone();
            *state.default_profile.borrow_mut() = config.default_profile.clone();
            *state.selected_name.borrow_mut() = selection.clone();

            refresh_dropdown(
                &dropdown,
                &state.names_list,
                &state.suppress_dropdown_signal,
                &config.profiles,
                &config.default_profile,
                selection.as_deref(),
            );
        });
    }

    let menu_button = gtk4::MenuButton::new();
    menu_button.set_icon_name("view-more-symbolic");
    menu_button.add_css_class("flat");
    menu_button.set_tooltip_text(Some("Profile actions"));
    menu_button.set_menu_model(Some(&build_profile_menu()));

    let action_group = gio::SimpleActionGroup::new();
    register_profile_actions(&action_group, &state, &dropdown, &stack, &host);
    popover.insert_action_group("popover", Some(&action_group));

    profile_row.append(&dropdown);
    profile_row.append(&menu_button);
    main_box.append(&profile_row);

    let separator = gtk4::Separator::new(gtk4::Orientation::Horizontal);
    main_box.append(&separator);

    // Curated scheme grid
    let cb1 = on_scheme_selected.clone();
    let curated_flow = build_scheme_flow_box(featured_scheme_names(), current_scheme_slug, cb1);
    main_box.append(&curated_flow);

    // "All themes" toggle
    let all_schemes = all_scheme_names_sorted();
    let non_featured: Vec<&str> = all_schemes
        .iter()
        .filter(|name| !featured_scheme_names().contains(name))
        .copied()
        .collect();

    let cb2 = on_scheme_selected.clone();
    let extra_flow = build_scheme_flow_box(&non_featured, current_scheme_slug, cb2);

    let extra_scroll = gtk4::ScrolledWindow::new();
    extra_scroll.set_child(Some(&extra_flow));
    extra_scroll.set_max_content_height(300);
    extra_scroll.set_propagate_natural_height(true);
    extra_scroll.set_min_content_width(310);

    let revealer = gtk4::Revealer::new();
    revealer.set_child(Some(&extra_scroll));
    revealer.set_transition_type(gtk4::RevealerTransitionType::SlideDown);
    revealer.set_transition_duration(200);
    revealer.set_reveal_child(false);

    let total = all_schemes.len();
    let toggle_btn = gtk4::Button::with_label(&format!("All themes ({total}) \u{25b8}"));
    toggle_btn.add_css_class("flat");
    toggle_btn.set_halign(gtk4::Align::Center);

    let rev_weak = revealer.downgrade();
    let btn_weak = toggle_btn.downgrade();
    toggle_btn.connect_clicked(move |_| {
        let Some(rev) = rev_weak.upgrade() else {
            return;
        };
        let Some(btn) = btn_weak.upgrade() else {
            return;
        };
        let expanded = !rev.reveals_child();
        rev.set_reveal_child(expanded);
        if expanded {
            btn.set_label("Fewer themes \u{25b4}");
        } else {
            btn.set_label(&format!("All themes ({total}) \u{25b8}"));
        }
    });

    main_box.append(&toggle_btn);
    main_box.append(&revealer);

    // Wrap in scroll for small screens
    let outer_scroll = gtk4::ScrolledWindow::new();
    outer_scroll.set_child(Some(&main_box));
    outer_scroll.set_max_content_height(500);
    outer_scroll.set_propagate_natural_height(true);
    outer_scroll.set_min_content_width(330);

    stack.add_named(&outer_scroll, Some("main"));
    popover.set_child(Some(&stack));

    (popover, stack)
}

/// Picks which profile the dropdown should show as selected: the pane's
/// explicit override if any, else the config's default profile if it still
/// exists, else the alphabetically first defined profile, else `None`.
fn resolve_initial_selection(pane_profile: Option<String>, config: &Config) -> Option<String> {
    pane_profile.or_else(|| {
        if config.profiles.contains_key(&config.default_profile) {
            Some(config.default_profile.clone())
        } else {
            config.profiles.keys().min().cloned()
        }
    })
}

/// Rebuilds the dropdown's model and selection from `profiles`.
///
/// Shows `"(default)"` and disables the dropdown when `profiles` is empty.
/// Otherwise lists every profile name alphabetically, prefixing the default
/// profile's entry with a checkmark, and selects `select_name` if present
/// (falling back to the default profile, then the first entry).
///
/// Wraps the rebuild in `suppress` so the dropdown's `selected` notify
/// handler — fired by `set_model`/`set_selected` — does not mistake this
/// programmatic change for a user pick.
fn refresh_dropdown(
    dropdown: &gtk4::DropDown,
    names_list: &RefCell<Vec<String>>,
    suppress: &Cell<bool>,
    profiles: &HashMap<String, Profile>,
    default_profile: &str,
    select_name: Option<&str>,
) {
    suppress.set(true);

    let mut names: Vec<String> = profiles.keys().cloned().collect();
    names.sort_unstable();

    if names.is_empty() {
        let list = gtk4::StringList::new(&["(default)"]);
        dropdown.set_model(Some(&list));
        dropdown.set_sensitive(false);
        dropdown.set_selected(0);
        *names_list.borrow_mut() = Vec::new();
        suppress.set(false);
        return;
    }

    dropdown.set_sensitive(true);
    let display: Vec<String> = names
        .iter()
        .map(|n| {
            if n == default_profile {
                format!("\u{2713} {n}")
            } else {
                n.clone()
            }
        })
        .collect();
    let refs: Vec<&str> = display.iter().map(String::as_str).collect();
    let list = gtk4::StringList::new(&refs);
    dropdown.set_model(Some(&list));

    let index = select_name
        .and_then(|n| names.iter().position(|x| x == n))
        .or_else(|| names.iter().position(|x| x == default_profile))
        .unwrap_or(0);
    dropdown.set_selected(index as u32);

    *names_list.borrow_mut() = names;
    suppress.set(false);
}

/// Builds the `[⋯]` menu button's model.
///
/// "Delete" sits in its own trailing section so GTK renders a separator
/// above it, setting it apart from the non-destructive actions.
fn build_profile_menu() -> gio::Menu {
    let menu = gio::Menu::new();

    let primary = gio::Menu::new();
    primary.append(Some("Edit Profile..."), Some("popover.edit-profile"));
    primary.append(Some("New Profile"), Some("popover.new-profile"));
    primary.append(Some("Clone Profile"), Some("popover.clone-profile"));
    primary.append(Some("Set as Default"), Some("popover.set-default"));
    menu.append_section(None, &primary);

    let destructive = gio::Menu::new();
    destructive.append(Some("Delete"), Some("popover.delete"));
    menu.append_section(None, &destructive);

    menu
}

/// Registers the `"popover"` action group's five profile-CRUD actions.
///
/// Each handler mutates the popover's local [`PopoverState`] cache, pushes
/// the result through [`ProfileHost::update_profiles`] (propagating a
/// rename or a reference clear via [`ProfileUpdateEffect`] where relevant),
/// and refreshes the dropdown. New/Clone additionally open the freshly
/// created profile in the editor.
fn register_profile_actions(
    action_group: &gio::SimpleActionGroup,
    state: &Rc<PopoverState>,
    dropdown: &gtk4::DropDown,
    stack: &gtk4::Stack,
    host: &ProfileHost,
) {
    let action_edit = gio::SimpleAction::new("edit-profile", None);
    {
        let state = state.clone();
        let dropdown = dropdown.clone();
        let stack = stack.clone();
        let host = host.clone();
        action_edit.connect_activate(move |_, _| {
            let Some(name) = state.selected_name.borrow().clone() else {
                return;
            };
            let Some(profile) = state.profiles.borrow().get(&name).cloned() else {
                return;
            };
            open_editor(&stack, &dropdown, &state, &host, name, profile);
        });
    }
    action_group.add_action(&action_edit);

    let action_new = gio::SimpleAction::new("new-profile", None);
    {
        let state = state.clone();
        let dropdown = dropdown.clone();
        let stack = stack.clone();
        let host = host.clone();
        action_new.connect_activate(move |_, _| {
            let name = next_profile_name(&state.profiles.borrow());
            let profile = Profile::default();
            commit_new_profile(&state, &dropdown, &host, name.clone(), profile.clone());
            open_editor(&stack, &dropdown, &state, &host, name, profile);
        });
    }
    action_group.add_action(&action_new);

    let action_clone = gio::SimpleAction::new("clone-profile", None);
    {
        let state = state.clone();
        let dropdown = dropdown.clone();
        let stack = stack.clone();
        let host = host.clone();
        action_clone.connect_activate(move |_, _| {
            let Some(current) = state.selected_name.borrow().clone() else {
                return;
            };
            let Some(source) = state.profiles.borrow().get(&current).cloned() else {
                return;
            };
            let new_name = next_clone_name(&state.profiles.borrow(), &current);
            commit_new_profile(&state, &dropdown, &host, new_name.clone(), source.clone());
            open_editor(&stack, &dropdown, &state, &host, new_name, source);
        });
    }
    action_group.add_action(&action_clone);

    let action_set_default = gio::SimpleAction::new("set-default", None);
    {
        let state = state.clone();
        let dropdown = dropdown.clone();
        let host = host.clone();
        action_set_default.connect_activate(move |_, _| {
            let Some(current) = state.selected_name.borrow().clone() else {
                return;
            };
            *state.default_profile.borrow_mut() = current.clone();

            let profiles = state.profiles.borrow().clone();
            (host.update_profiles)(current.clone(), profiles.clone(), ProfileUpdateEffect::None);

            refresh_dropdown(
                &dropdown,
                &state.names_list,
                &state.suppress_dropdown_signal,
                &profiles,
                &current,
                Some(&current),
            );
        });
    }
    action_group.add_action(&action_set_default);

    let action_delete = gio::SimpleAction::new("delete", None);
    {
        let state = state.clone();
        let dropdown = dropdown.clone();
        let host = host.clone();
        action_delete.connect_activate(move |_, _| {
            let Some(current) = state.selected_name.borrow().clone() else {
                return;
            };
            if state.profiles.borrow().len() <= 1 {
                log::info!("profile-popover: refusing to delete the last remaining profile");
                return;
            }

            let new_default = {
                state.profiles.borrow_mut().remove(&current);
                let mut default_profile = state.default_profile.borrow_mut();
                if *default_profile == current {
                    let mut remaining: Vec<String> =
                        state.profiles.borrow().keys().cloned().collect();
                    remaining.sort_unstable();
                    if let Some(first) = remaining.into_iter().next() {
                        *default_profile = first;
                    }
                }
                default_profile.clone()
            };

            let profiles = state.profiles.borrow().clone();
            (host.update_profiles)(
                new_default.clone(),
                profiles.clone(),
                ProfileUpdateEffect::ClearReferences { name: current },
            );

            refresh_dropdown(
                &dropdown,
                &state.names_list,
                &state.suppress_dropdown_signal,
                &profiles,
                &new_default,
                None,
            );
            let idx = dropdown.selected();
            *state.selected_name.borrow_mut() =
                state.names_list.borrow().get(idx as usize).cloned();
        });
    }
    action_group.add_action(&action_delete);
}

/// Inserts a freshly created or cloned profile into the local cache, pushes
/// it through [`ProfileHost::update_profiles`], and selects it in the
/// dropdown.
fn commit_new_profile(
    state: &Rc<PopoverState>,
    dropdown: &gtk4::DropDown,
    host: &ProfileHost,
    name: String,
    profile: Profile,
) {
    state.profiles.borrow_mut().insert(name.clone(), profile);
    let profiles = state.profiles.borrow().clone();
    let default_profile = state.default_profile.borrow().clone();
    (host.update_profiles)(
        default_profile.clone(),
        profiles.clone(),
        ProfileUpdateEffect::None,
    );

    refresh_dropdown(
        dropdown,
        &state.names_list,
        &state.suppress_dropdown_signal,
        &profiles,
        &default_profile,
        Some(&name),
    );
    *state.selected_name.borrow_mut() = Some(name);
}

/// Commits an edited profile's data, detecting and propagating a rename.
///
/// Updates the local cache, pushes the new state through
/// [`ProfileHost::update_profiles`] (with a [`ProfileUpdateEffect::Rename`]
/// if the name changed), and refreshes the dropdown to reflect the edit.
fn commit_profile_change(
    state: &Rc<PopoverState>,
    dropdown: &gtk4::DropDown,
    update_profiles: &UpdateProfilesFn,
    old_name: &str,
    new_name: String,
    updated: Profile,
) {
    let effect = {
        let mut profiles = state.profiles.borrow_mut();
        let mut default_profile = state.default_profile.borrow_mut();

        if new_name != old_name {
            if profiles.contains_key(&new_name) {
                log::warn!(
                    "profile rename rejected: '{new_name}' already exists"
                );
                profiles.insert(old_name.to_string(), updated);
                return;
            }
            profiles.remove(old_name);
            profiles.insert(new_name.clone(), updated);
            if *default_profile == old_name {
                *default_profile = new_name.clone();
            }
            ProfileUpdateEffect::Rename {
                old: old_name.to_string(),
                new: new_name.clone(),
            }
        } else {
            profiles.insert(new_name.clone(), updated);
            ProfileUpdateEffect::None
        }
    };

    let profiles = state.profiles.borrow().clone();
    let default_profile = state.default_profile.borrow().clone();
    update_profiles(default_profile.clone(), profiles.clone(), effect);

    refresh_dropdown(
        dropdown,
        &state.names_list,
        &state.suppress_dropdown_signal,
        &profiles,
        &default_profile,
        Some(&new_name),
    );
    *state.selected_name.borrow_mut() = Some(new_name);
}

/// Builds a fresh profile editor for `name`/`profile` and switches the
/// stack to it, replacing any editor page left over from a previous edit.
///
/// `profile_editor::build_profile_editor` fires `on_field_changed` once per
/// committed field — not just once on a final save — so `current_name`
/// tracks the profile's name across the editor's lifetime: a rename is
/// detected (and propagated as a single [`ProfileUpdateEffect::Rename`])
/// exactly once, the moment the name changes, rather than being
/// re-reported on every subsequent field edit.
fn open_editor(
    stack: &gtk4::Stack,
    dropdown: &gtk4::DropDown,
    state: &Rc<PopoverState>,
    host: &ProfileHost,
    name: String,
    profile: Profile,
) {
    if let Some(existing) = stack.child_by_name("editor") {
        stack.remove(&existing);
    }

    let stack_for_back = stack.clone();
    let on_back = move || {
        stack_for_back.set_visible_child_name("main");
    };

    let current_name = Rc::new(RefCell::new(name.clone()));
    let state_for_change = state.clone();
    let dropdown_for_change = dropdown.clone();
    let update_profiles = host.update_profiles.clone();
    let on_field_changed = move |new_name: String, updated: Profile| {
        let old_name = current_name.borrow().clone();
        commit_profile_change(
            &state_for_change,
            &dropdown_for_change,
            &update_profiles,
            &old_name,
            new_name.clone(),
            updated,
        );
        *current_name.borrow_mut() = new_name;
    };

    let editor =
        crate::profile_editor::build_profile_editor(&name, &profile, on_back, on_field_changed);
    stack.add_named(&editor, Some("editor"));
    stack.set_visible_child_name("editor");
}

/// Returns the smallest-numbered unused `profile-N` name.
fn next_profile_name(profiles: &HashMap<String, Profile>) -> String {
    let mut n = 1u32;
    loop {
        let candidate = format!("profile-{n}");
        if !profiles.contains_key(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Returns `"{base}-copy"`, or `"{base}-copy-N"` for the smallest unused N
/// if that name is already taken.
fn next_clone_name(profiles: &HashMap<String, Profile>, base: &str) -> String {
    let simple = format!("{base}-copy");
    if !profiles.contains_key(&simple) {
        return simple;
    }
    let mut n = 2u32;
    loop {
        let candidate = format!("{base}-copy-{n}");
        if !profiles.contains_key(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Builds a `GtkFlowBox` with scheme cards for the given scheme names.
fn build_scheme_flow_box(
    names: &[&str],
    current_scheme: &str,
    on_selected: Rc<dyn Fn(&str)>,
) -> gtk4::FlowBox {
    let flow = gtk4::FlowBox::new();
    flow.set_min_children_per_line(3);
    flow.set_max_children_per_line(3);
    flow.set_selection_mode(gtk4::SelectionMode::None);
    flow.set_homogeneous(true);
    flow.set_row_spacing(6);
    flow.set_column_spacing(6);

    let bundled = bundled_color_schemes();
    for name in names {
        if let Some(scheme) = bundled.get(*name) {
            let selected = *name == current_scheme;
            let card = scheme_card::build_scheme_card(scheme, selected);
            flow.insert(&card, -1);
        }
    }

    // When a card is activated (clicked), read the scheme name from the
    // card's tooltip and invoke the callback.
    flow.connect_child_activated(move |_flow, child| {
        if let Some(card) = child.child() {
            if let Some(name) = card.tooltip_text() {
                on_selected(name.as_str());
            }
        }
    });

    flow
}

/// Returns all bundled scheme names, sorted alphabetically.
fn all_scheme_names_sorted() -> Vec<&'static str> {
    let mut names: Vec<&str> = bundled_color_schemes().keys().map(|s| s.as_str()).collect();
    names.sort_unstable();
    names
}
