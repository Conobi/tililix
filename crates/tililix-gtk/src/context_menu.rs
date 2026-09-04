//! Context dot menu widget and pane context popover.
//!
//! Provides [`build_dot_menu`] which renders a horizontal row of 12 colored
//! dots for context color assignment. Each dot is harmonized against the
//! active scheme's [`SchemeColorProfile`]. A trailing color-picker button
//! opens a [`gtk4::ColorDialog`] for custom colors.

use gtk4::prelude::*;
use tililix_core::context::{ContextColorSpec, SchemeColorProfile, CONTEXT_SEEDS};

/// Builds a horizontal row of 12 colored dot buttons for context assignment.
///
/// Each dot is rendered in the seed hue harmonized against `profile`. The
/// dot matching `active` (if any) shows a selection ring. Clicking a dot
/// calls `on_click(seed_index)`. A color picker button at the end opens
/// a [`gtk4::ColorDialog`] and calls `on_fixed(r, g, b)`.
pub fn build_dot_menu(
    profile: &SchemeColorProfile,
    active: Option<&ContextColorSpec>,
    on_click: impl Fn(usize) + Clone + 'static,
    on_fixed: impl Fn(u8, u8, u8) + Clone + 'static,
) -> gtk4::Box {
    let container = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    container.set_halign(gtk4::Align::Center);
    container.set_margin_top(4);
    container.set_margin_bottom(4);
    container.set_margin_start(6);
    container.set_margin_end(6);

    let row1 = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    let row2 = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);

    for (i, seed) in CONTEXT_SEEDS.iter().enumerate() {
        let spec = ContextColorSpec::Harmonized {
            hue: seed.hue,
            chroma: seed.chroma,
        };
        let (r, g, b) = profile.resolve_context_color(&spec);

        let is_active = active.is_some_and(|a| match a {
            ContextColorSpec::Harmonized { hue, .. } => (*hue - seed.hue).abs() < 1.0,
            ContextColorSpec::Fixed(_) => false,
        });

        let da = gtk4::DrawingArea::new();
        da.set_content_width(12);
        da.set_content_height(12);

        da.set_draw_func(move |_da, cr, width, height| {
            let cx = width as f64 / 2.0;
            let cy = height as f64 / 2.0;
            let dot_radius = 4.0;

            cr.arc(cx, cy, dot_radius, 0.0, 2.0 * std::f64::consts::PI);
            cr.set_source_rgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
            let _ = cr.fill();

            if is_active {
                let lum = 0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64;
                let ring = if lum > 128.0 { 0.0 } else { 1.0 };
                cr.arc(cx, cy, 5.5, 0.0, 2.0 * std::f64::consts::PI);
                cr.set_source_rgb(ring, ring, ring);
                cr.set_line_width(1.0);
                let _ = cr.stroke();
            }
        });

        let btn = gtk4::Button::new();
        btn.set_child(Some(&da));
        btn.add_css_class("flat");
        btn.add_css_class("circular");
        btn.add_css_class("context-dot");
        btn.set_tooltip_text(Some(seed.name));
        btn.update_property(&[gtk4::accessible::Property::Label(seed.name)]);

        let cb = on_click.clone();
        btn.connect_clicked(move |_| {
            cb(i);
        });

        // Long-press on a dot opens the color picker.
        let fixed_cb = on_fixed.clone();
        let gesture = gtk4::GestureLongPress::new();
        let btn_weak = btn.downgrade();
        gesture.connect_pressed(move |gesture, _x, _y| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            let Some(btn) = btn_weak.upgrade() else {
                return;
            };
            show_color_chooser(&btn, &fixed_cb);
        });
        btn.add_controller(gesture);

        if i < 7 {
            row1.append(&btn);
        } else {
            row2.append(&btn);
        }
    }

    let icon = gtk4::Image::from_icon_name("tililix-palette-symbolic");
    icon.set_pixel_size(16);
    let picker_btn = gtk4::Button::new();
    picker_btn.set_child(Some(&icon));
    picker_btn.add_css_class("flat");
    picker_btn.add_css_class("circular");
    picker_btn.add_css_class("context-picker");
    picker_btn.set_tooltip_text(Some("Pick custom color"));
    picker_btn.update_property(&[gtk4::accessible::Property::Label("Pick custom color")]);
    let fixed_cb = on_fixed;
    picker_btn.connect_clicked(move |btn| {
        show_color_chooser(btn, &fixed_cb);
    });
    row2.append(&picker_btn);

    container.append(&row1);
    container.append(&row2);

    container
}

/// Builds a terminal-area right-click popover menu: dot menu header +
/// native menu items (Copy, Paste, Split, Close).
///
/// Uses `PopoverMenu` with a `gio::Menu` model so menu items render with
/// native GTK styling (left-aligned labels, hover highlighting, shortcuts).
/// The dot menu is embedded as a custom widget above the menu items.
pub fn build_terminal_popover(
    parent: &impl IsA<gtk4::Widget>,
    profile: &SchemeColorProfile,
    active: Option<&ContextColorSpec>,
    on_dot_click: impl Fn(usize) + Clone + 'static,
    on_fixed: impl Fn(u8, u8, u8) + Clone + 'static,
) -> gtk4::PopoverMenu {
    let menu = gio::Menu::new();

    let custom_item = gio::MenuItem::new(None, None);
    custom_item.set_attribute_value("custom", Some(&"dot-menu".to_variant()));
    menu.append_item(&custom_item);

    let clipboard = gio::Menu::new();
    clipboard.append(Some("Copy"), Some("terminal.copy"));
    clipboard.append(Some("Paste"), Some("terminal.paste"));
    menu.append_section(None, &clipboard);

    let splits = gio::Menu::new();
    splits.append(Some("Split Right"), Some("session.add-right"));
    splits.append(Some("Split Down"), Some("session.add-down"));
    menu.append_section(None, &splits);

    let close = gio::Menu::new();
    close.append(Some("Close Pane"), Some("terminal.close"));
    menu.append_section(None, &close);

    let popover = gtk4::PopoverMenu::from_model(Some(&menu));
    popover.set_has_arrow(false);
    popover.set_parent(parent);
    popover.connect_closed(|p| {
        p.unparent();
    });

    let dot_menu = build_dot_menu(profile, active, on_dot_click, on_fixed);
    popover.add_child(&dot_menu, "dot-menu");

    popover
}

/// Builds a header/tab right-click popover menu: dot menu header +
/// Split/Close only (no Copy/Paste — those are terminal actions).
pub fn build_chrome_popover(
    parent: &impl IsA<gtk4::Widget>,
    profile: &SchemeColorProfile,
    active: Option<&ContextColorSpec>,
    on_dot_click: impl Fn(usize) + Clone + 'static,
    on_fixed: impl Fn(u8, u8, u8) + Clone + 'static,
) -> gtk4::PopoverMenu {
    let menu = gio::Menu::new();

    let custom_item = gio::MenuItem::new(None, None);
    custom_item.set_attribute_value("custom", Some(&"dot-menu".to_variant()));
    menu.append_item(&custom_item);

    let splits = gio::Menu::new();
    splits.append(Some("Split Right"), Some("session.add-right"));
    splits.append(Some("Split Down"), Some("session.add-down"));
    menu.append_section(None, &splits);

    let close = gio::Menu::new();
    close.append(Some("Close Pane"), Some("terminal.close"));
    menu.append_section(None, &close);

    let popover = gtk4::PopoverMenu::from_model(Some(&menu));
    popover.set_has_arrow(false);
    popover.set_parent(parent);
    popover.connect_closed(|p| {
        p.unparent();
    });

    let dot_menu = build_dot_menu(profile, active, on_dot_click, on_fixed);
    popover.add_child(&dot_menu, "dot-menu");

    popover
}

/// Opens a GTK [`ColorDialog`](gtk4::ColorDialog) and calls `on_fixed`
/// with the chosen color's RGB components.
fn show_color_chooser(anchor: &gtk4::Button, on_fixed: &(impl Fn(u8, u8, u8) + Clone + 'static)) {
    let dialog = gtk4::ColorDialog::new();
    let cb = on_fixed.clone();
    let window = anchor
        .root()
        .and_then(|r| r.downcast::<gtk4::Window>().ok());
    dialog.choose_rgba(
        window.as_ref(),
        None,
        None::<&gio::Cancellable>,
        move |result| {
            if let Ok(rgba) = result {
                let r = (rgba.red() * 255.0).round() as u8;
                let g = (rgba.green() * 255.0).round() as u8;
                let b = (rgba.blue() * 255.0).round() as u8;
                cb(r, g, b);
            }
        },
    );
}
