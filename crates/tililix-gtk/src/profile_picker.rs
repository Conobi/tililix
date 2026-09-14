//! Profile creation picker popover.
//!
//! A sorted profile list with a context-colour arming row and a gear button
//! that opens the Preferences dialog. Choosing a profile row hands the name
//! and the armed colour to one callback and closes the popover.

use std::cell::RefCell;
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
    _default_profile: &str,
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

    let state = Rc::new(RefCell::new(PickerState {
        profiles: profiles.clone(),
    }));
    let armed: Rc<RefCell<Option<ContextTag>>> = Rc::new(RefCell::new(None));

    let on_select = {
        let armed = armed.clone();
        move |name: String| {
            let tag = armed.borrow().clone();
            on_choice(name, tag);
        }
    };
    let page = build_picker_page(&state, &popover, indicated_profile, on_select);

    render_arming_row(&page.dot_slot, &Rc::new(dots_profile), &armed);

    popover.set_child(Some(&page.page));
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

/// Shared state for the picker view.
struct PickerState {
    /// Current profiles (cloned from config).
    profiles: HashMap<String, Profile>,
}

/// The picker page widgets that callers keep hold of.
struct PickerPage {
    /// The page widget.
    page: gtk4::Box,
    /// The empty slot in the bottom row where the arming row is rendered.
    dot_slot: gtk4::Box,
}

/// Builds the picker page: the profile list on top, then a separator, then a
/// bottom row holding the arming row's slot and the settings gear.
///
/// `indicated` is the profile marked with a check — the one creation would
/// have used without a choice. Clicking a profile name calls `on_select` and
/// closes the popover; the gear opens the Preferences dialog.
fn build_picker_page(
    state: &Rc<RefCell<PickerState>>,
    popover: &gtk4::Popover,
    indicated: &str,
    on_select: impl Fn(String) + 'static,
) -> PickerPage {
    let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let list_box = gtk4::ListBox::new();
    list_box.set_selection_mode(gtk4::SelectionMode::None);
    list_box.add_css_class("boxed-list");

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

    let separator = gtk4::Separator::new(gtk4::Orientation::Horizontal);
    separator.set_margin_top(4);
    vbox.append(&separator);

    let bottom_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    bottom_row.set_margin_top(4);
    bottom_row.set_margin_bottom(4);
    bottom_row.set_margin_start(4);
    bottom_row.set_margin_end(4);

    let dot_slot = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    dot_slot.set_valign(gtk4::Align::Center);
    bottom_row.append(&dot_slot);

    let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    bottom_row.append(&spacer);

    let gear_button = gtk4::Button::from_icon_name("emblem-system-symbolic");
    gear_button.add_css_class("flat");
    gear_button.set_valign(gtk4::Align::Center);
    gear_button.set_tooltip_text(Some("Preferences"));
    gear_button.update_property(&[gtk4::accessible::Property::Label("Preferences")]);
    let popover_weak2 = popover.downgrade();
    gear_button.connect_clicked(move |btn| {
        if let Some(p) = popover_weak2.upgrade() {
            p.popdown();
        }
        if let Some(app) = btn
            .root()
            .and_then(|r| r.downcast::<gtk4::Window>().ok())
            .and_then(|w| w.application())
        {
            app.activate_action("preferences", None);
        }
    });

    bottom_row.append(&gear_button);
    vbox.append(&bottom_row);

    PickerPage {
        page: vbox,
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
    state: &PickerState,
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
