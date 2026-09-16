//! Profile creation picker popover.
//!
//! Context-colour dots at the top, then a sorted profile list with color
//! scheme swatches. Choosing a profile row hands the name and the armed
//! colour to one callback and closes the popover.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::prelude::*;
use tililix_core::{ColorScheme, Profile};

/// Builds the creation picker: context-colour dots on top, then a sorted
/// profile list with color scheme swatches.
///
/// `indicated_profile` is the profile creation would resolve to on its own —
/// the global default for a new tab, the parent pane's profile for a split.
///
/// Clicking a dot arms a colour (toggling the same dot disarms it);
/// clicking a profile row calls `on_choice(name, armed_context)` and closes.
pub fn build_creation_picker(
    profiles: &HashMap<String, Profile>,
    _default_profile: &str,
    indicated_profile: &str,
    anchor: &impl IsA<gtk4::Widget>,
    color_schemes: &HashMap<String, ColorScheme>,
    dots_profile: tililix_core::context::SchemeColorProfile,
    on_choice: impl Fn(String, Option<tililix_core::context::ContextTag>) + 'static,
) -> gtk4::Popover {
    use tililix_core::context::ContextTag;

    let popover = gtk4::Popover::new();
    popover.set_autohide(true);
    popover.set_parent(anchor.as_ref());
    popover.connect_closed(|p| {
        p.unparent();
    });

    let armed: Rc<RefCell<Option<ContextTag>>> = Rc::new(RefCell::new(None));

    let on_select = {
        let armed = armed.clone();
        move |name: String| {
            let tag = armed.borrow().clone();
            on_choice(name, tag);
        }
    };

    let page = build_picker_page(
        profiles,
        color_schemes,
        &popover,
        indicated_profile,
        on_select,
    );

    render_arming_row(&page.dot_slot, &Rc::new(dots_profile), &armed);

    popover.set_child(Some(&page.page));
    popover
}

/// Renders the arming row into `slot`: the harmonized context dots reflecting
/// `armed`.
///
/// A dot click writes `armed` and re-renders; the same dot again clears it.
/// Nothing here creates anything — the profile row is the only commit.
fn render_arming_row(
    slot: &gtk4::Box,
    profile: &Rc<tililix_core::context::SchemeColorProfile>,
    armed: &Rc<RefCell<Option<tililix_core::context::ContextTag>>>,
) {
    use tililix_core::context::{ContextColorSpec, ContextTag, CONTEXT_SEEDS};

    while let Some(child) = slot.first_child() {
        slot.remove(&child);
    }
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
    let active_now: crate::context_menu::ActiveSpec = {
        let armed = armed.clone();
        Rc::new(move || armed.borrow().as_ref().map(|t| t.color.clone()))
    };
    let dots = crate::context_menu::build_dot_menu(profile, active_now, on_click, on_fixed);
    slot.append(&dots);
}

/// The picker page widgets that callers keep hold of.
struct PickerPage {
    page: gtk4::Box,
    dot_slot: gtk4::Box,
}

/// Builds the picker page: arming dot slot at the top, separator, then the
/// profile list with scheme swatches.
fn build_picker_page(
    profiles: &HashMap<String, Profile>,
    color_schemes: &HashMap<String, ColorScheme>,
    popover: &gtk4::Popover,
    indicated: &str,
    on_select: impl Fn(String) + 'static,
) -> PickerPage {
    let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let dot_slot = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    dot_slot.set_halign(gtk4::Align::Center);
    dot_slot.set_valign(gtk4::Align::Center);
    dot_slot.set_margin_top(4);
    dot_slot.set_margin_bottom(4);
    dot_slot.set_margin_start(4);
    dot_slot.set_margin_end(4);
    vbox.append(&dot_slot);

    let separator = gtk4::Separator::new(gtk4::Orientation::Horizontal);
    vbox.append(&separator);

    let list_box = gtk4::ListBox::new();
    list_box.set_selection_mode(gtk4::SelectionMode::None);
    list_box.add_css_class("boxed-list");

    let sorted_names = Rc::new(RefCell::new(Vec::<String>::new()));
    refresh_picker_list(&list_box, profiles, color_schemes, &sorted_names, indicated);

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

    let scrolled = gtk4::ScrolledWindow::new();
    scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    scrolled.set_max_content_height(300);
    scrolled.set_propagate_natural_height(true);
    scrolled.set_margin_top(8);
    scrolled.set_child(Some(&list_box));
    vbox.append(&scrolled);

    PickerPage {
        page: vbox,
        dot_slot,
    }
}

/// Refreshes the picker list rows from current state.
fn refresh_picker_list(
    list_box: &gtk4::ListBox,
    profiles: &HashMap<String, Profile>,
    color_schemes: &HashMap<String, ColorScheme>,
    sorted_names: &Rc<RefCell<Vec<String>>>,
    indicated: &str,
) {
    while let Some(row) = list_box.row_at_index(0) {
        list_box.remove(&row);
    }

    let mut names: Vec<String> = profiles.keys().cloned().collect();
    names.sort();

    for name in &names {
        let scheme_name = profiles
            .get(name)
            .map(|p| p.color_scheme.as_str())
            .unwrap_or(tililix_core::DEFAULT_SCHEME);
        let (scheme, _) = tililix_core::resolve_color_scheme(scheme_name, color_schemes);
        let row = build_profile_row(name, name == indicated, scheme);
        list_box.append(&row);
    }

    *sorted_names.borrow_mut() = names;
}

/// Builds a single profile row: name on the left, optional check mark, and
/// a color scheme swatch on the right.
fn build_profile_row(
    name: &str,
    is_indicated: bool,
    scheme: &tililix_core::ColorScheme,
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

    if is_indicated {
        let check = gtk4::Image::from_icon_name("object-select-symbolic");
        check.set_halign(gtk4::Align::End);
        check.set_tooltip_text(Some("Used when you do not choose"));
        check.update_property(&[gtk4::accessible::Property::Label("Default profile")]);
        hbox.append(&check);
    }

    let swatch = build_scheme_swatch(scheme);
    hbox.append(&swatch);

    let row = gtk4::ListBoxRow::new();
    row.set_child(Some(&hbox));
    row.set_activatable(true);
    row.update_property(&[gtk4::accessible::Property::Label(name)]);
    row
}

/// Draws a color scheme swatch: 8 palette dots on a rounded rectangle
/// filled with the scheme's background color.
fn build_scheme_swatch(scheme: &tililix_core::ColorScheme) -> gtk4::DrawingArea {
    let bg = scheme.background.to_f64();
    let palette: Vec<(f64, f64, f64)> = scheme.palette[0..8].iter().map(|c| c.to_f64()).collect();

    let swatch = gtk4::DrawingArea::new();
    swatch.set_content_width(60);
    swatch.set_content_height(14);
    swatch.set_valign(gtk4::Align::Center);
    swatch.set_draw_func(move |_da, cr, w, h| {
        let w = w as f64;
        let h = h as f64;
        let radius = 3.0;
        cr.new_sub_path();
        cr.arc(
            w - radius,
            radius,
            radius,
            -std::f64::consts::FRAC_PI_2,
            0.0,
        );
        cr.arc(
            w - radius,
            h - radius,
            radius,
            0.0,
            std::f64::consts::FRAC_PI_2,
        );
        cr.arc(
            radius,
            h - radius,
            radius,
            std::f64::consts::FRAC_PI_2,
            std::f64::consts::PI,
        );
        cr.arc(
            radius,
            radius,
            radius,
            std::f64::consts::PI,
            3.0 * std::f64::consts::FRAC_PI_2,
        );
        cr.close_path();
        cr.set_source_rgb(bg.0, bg.1, bg.2);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(0.5, 0.5, 0.5, 0.3);
        cr.set_line_width(0.5);
        let _ = cr.stroke();
        let dot_r = 2.0;
        let dot_y = h / 2.0;
        let spacing = (w - 4.0) / 8.0;
        for (i, &(r, g, b)) in palette.iter().enumerate() {
            let x = (i as f64 * spacing) + spacing / 2.0 + 2.0;
            cr.arc(x, dot_y, dot_r, 0.0, 2.0 * std::f64::consts::PI);
            cr.set_source_rgb(r, g, b);
            let _ = cr.fill();
        }
    });
    swatch
}
