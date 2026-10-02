//! Context dot menu widget and pane context popover.
//!
//! Provides [`build_dot_menu`] which renders a horizontal row of 12 colored
//! dots for context color assignment. Each dot is harmonized against the
//! active scheme's [`SchemeColorProfile`]. A trailing color-picker button
//! opens a [`gtk4::ColorDialog`] for custom colors.

use std::rc::Rc;

use gtk4::prelude::*;
use tililix_core::context::{ContextColorSpec, SchemeColorProfile, CONTEXT_SEEDS};

/// Reads the context colour currently assigned to whatever the dot menu edits.
///
/// The dot menu outlives the click that changes the selection, so it cannot
/// capture the active colour by value: a popover that stayed open would keep
/// ringing the colour that was set when it opened. Every dot asks this instead,
/// both when it draws and when it is clicked, so the ring and the toggle both
/// follow the model.
pub type ActiveSpec = Rc<dyn Fn() -> Option<ContextColorSpec>>;

/// Builds a horizontal row of 12 colored dot buttons for context assignment.
///
/// Each dot is rendered in the seed hue harmonized against `profile`. The dot
/// matching `active()` shows a selection ring, re-read on every draw. Clicking
/// a dot calls `on_click(seed_index)` and then repaints the whole row, so
/// selecting a colour — or clicking the selected one to clear it — is visible
/// immediately instead of only after the popover is closed and reopened. A
/// color picker button at the end opens a [`gtk4::ColorDialog`] and calls
/// `on_fixed(r, g, b)`.
pub fn build_dot_menu(
    profile: &SchemeColorProfile,
    active: ActiveSpec,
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

    // Every dot repaints every other one on click: the ring moves off the old
    // selection at the same moment it lands on the new one.
    let dots: Rc<std::cell::RefCell<Vec<gtk4::DrawingArea>>> = Rc::new(std::cell::RefCell::new(
        Vec::with_capacity(CONTEXT_SEEDS.len()),
    ));

    // A custom colour clears whichever seed dot was ringed, so the row has to
    // repaint on that path too — not just on a dot click.
    let on_fixed = {
        let dots = dots.clone();
        let inner = on_fixed;
        move |r: u8, g: u8, b: u8| {
            inner(r, g, b);
            for dot in dots.borrow().iter() {
                dot.queue_draw();
            }
        }
    };

    for (i, seed) in CONTEXT_SEEDS.iter().enumerate() {
        let spec = ContextColorSpec::Harmonized {
            hue: seed.hue,
            chroma: seed.chroma,
        };
        let (r, g, b) = profile.resolve_context_color(&spec);

        let da = gtk4::DrawingArea::new();
        da.set_content_width(12);
        da.set_content_height(12);

        let active_for_draw = active.clone();
        let seed_hue = seed.hue;
        da.set_draw_func(move |_da, cr, width, height| {
            let cx = width as f64 / 2.0;
            let cy = height as f64 / 2.0;
            let dot_radius = 4.0;

            cr.arc(cx, cy, dot_radius, 0.0, 2.0 * std::f64::consts::PI);
            cr.set_source_rgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
            let _ = cr.fill();

            let is_active = active_for_draw().is_some_and(|a| match a {
                ContextColorSpec::Harmonized { hue, .. } => (hue - seed_hue).abs() < 1.0,
                ContextColorSpec::Fixed(_) => false,
            });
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
        let dots_for_click = dots.clone();
        btn.connect_clicked(move |_| {
            cb(i);
            for dot in dots_for_click.borrow().iter() {
                dot.queue_draw();
            }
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

        dots.borrow_mut().push(da);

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

/// Parents `popover` to `parent` and schedules its unparenting for after it
/// closes.
///
/// A popover set up with [`set_parent`](gtk4::prelude::WidgetExt::set_parent)
/// owns a reference that only [`unparent`](gtk4::prelude::WidgetExt::unparent)
/// releases, so a context popover that is rebuilt on every right-click has to
/// be torn down when it closes or it leaks.
///
/// The teardown must not happen *inside* the `closed` handler, though: a menu
/// item pops the popover down **before** its action fires, and a `PopoverMenu`
/// resolves `terminal.*` / `tab.*` names by walking the widget hierarchy up
/// from its parent. Unparenting synchronously severs that chain mid-click, so
/// the action lookup finds nothing and the item silently does nothing — while
/// still rendering sensitive and focusable. Deferring the unparent to an idle
/// lets the click finish against an intact hierarchy first.
fn attach_transient(popover: &gtk4::PopoverMenu, parent: &impl IsA<gtk4::Widget>) {
    popover.set_parent(parent);
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        glib::idle_add_local_once(move || {
            if popover.parent().is_some() {
                popover.unparent();
            }
        });
    });
}

/// Builds a terminal-area right-click popover menu: dot menu header +
/// native menu items (Copy, Paste, Split, Profile submenu, Close).
///
/// Uses `PopoverMenu` with a `gio::Menu` model so menu items render with
/// native GTK styling (left-aligned labels, hover highlighting, shortcuts).
/// The dot menu is embedded as a custom widget above the menu items.
/// `profile_names` (sorted by the caller) become a radio submenu on the
/// stateful `terminal.profile` action; an empty list omits the submenu.
pub fn build_terminal_popover(
    parent: &impl IsA<gtk4::Widget>,
    profile: &SchemeColorProfile,
    active: ActiveSpec,
    profile_names: &[String],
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
    splits.append(Some("Split Right"), Some("pane.split-right"));
    splits.append(Some("Split Down"), Some("pane.split-down"));
    menu.append_section(None, &splits);

    if !profile_names.is_empty() {
        let profile_menu = gio::Menu::new();
        for name in profile_names {
            let item = gio::MenuItem::new(Some(name), None);
            item.set_action_and_target_value(Some("terminal.profile"), Some(&name.to_variant()));
            profile_menu.append_item(&item);
        }
        menu.append_submenu(Some("Profile"), &profile_menu);
    }

    let close = gio::Menu::new();
    close.append(Some("Close Pane"), Some("terminal.close"));
    menu.append_section(None, &close);

    let popover = gtk4::PopoverMenu::from_model(Some(&menu));
    popover.set_has_arrow(false);
    attach_transient(&popover, parent);

    let dot_menu = build_dot_menu(profile, active, on_dot_click, on_fixed);
    popover.add_child(&dot_menu, "dot-menu");

    popover
}

/// Builds a header/tab right-click popover menu: dot menu header +
/// Split/Profile/Close only (no Copy/Paste — those are terminal actions).
/// `profile_names` is handled as in [`build_terminal_popover`].
pub fn build_chrome_popover(
    parent: &impl IsA<gtk4::Widget>,
    profile: &SchemeColorProfile,
    active: ActiveSpec,
    profile_names: &[String],
    profile_action: &str,
    on_dot_click: impl Fn(usize) + Clone + 'static,
    on_fixed: impl Fn(u8, u8, u8) + Clone + 'static,
) -> gtk4::PopoverMenu {
    let menu = gio::Menu::new();

    let custom_item = gio::MenuItem::new(None, None);
    custom_item.set_attribute_value("custom", Some(&"dot-menu".to_variant()));
    menu.append_item(&custom_item);

    let splits = gio::Menu::new();
    splits.append(Some("Split Right"), Some("pane.split-right"));
    splits.append(Some("Split Down"), Some("pane.split-down"));
    menu.append_section(None, &splits);

    if !profile_names.is_empty() {
        let profile_menu = gio::Menu::new();
        for name in profile_names {
            let item = gio::MenuItem::new(Some(name), None);
            item.set_action_and_target_value(Some(profile_action), Some(&name.to_variant()));
            profile_menu.append_item(&item);
        }
        menu.append_submenu(Some("Profile"), &profile_menu);
    }

    let close = gio::Menu::new();
    close.append(Some("Close Pane"), Some("terminal.close"));
    menu.append_section(None, &close);

    let popover = gtk4::PopoverMenu::from_model(Some(&menu));
    popover.set_has_arrow(false);
    attach_transient(&popover, parent);

    let dot_menu = build_dot_menu(profile, active, on_dot_click, on_fixed);
    popover.add_child(&dot_menu, "dot-menu");

    popover
}

/// Opens a GTK [`ColorDialog`](gtk4::ColorDialog) and calls `on_fixed`
/// with the chosen color's RGB components.
fn show_color_chooser(anchor: &gtk4::Button, on_fixed: &(impl Fn(u8, u8, u8) + Clone + 'static)) {
    let window = anchor
        .root()
        .and_then(|r| r.downcast::<gtk4::Window>().ok());

    // Pop down the ancestor popover before opening the dialog — a popover's
    // autohide grab prevents the ColorDialog from receiving input otherwise.
    if let Some(popover) = anchor
        .ancestor(gtk4::Popover::static_type())
        .and_then(|w| w.downcast::<gtk4::Popover>().ok())
    {
        popover.popdown();
    }

    let dialog = gtk4::ColorDialog::new();
    let cb = on_fixed.clone();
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

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use super::*;

    /// A neutral profile: the dots' exact hues are irrelevant here.
    /// An [`ActiveSpec`] that reports no assigned context colour.
    fn no_active() -> ActiveSpec {
        Rc::new(|| None)
    }

    fn test_profile() -> SchemeColorProfile {
        SchemeColorProfile {
            palette_hct: vec![(0.0, 40.0, 50.0); 16],
            median_chroma: 40.0,
            bg_tone: 10.0,
        }
    }

    /// Records which action names fired, and with what string target.
    type Log = Rc<RefCell<Vec<(String, Option<String>)>>>;

    /// Builds a parent widget carrying the same `pane` / `terminal` action
    /// groups the tab widget installs, and returns the activation log.
    fn parent_with_actions() -> (gtk4::Box, Log) {
        let log: Log = Rc::new(RefCell::new(Vec::new()));
        let anchor = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

        let add = |group: &gio::SimpleActionGroup, prefix: &str, name: &str| {
            let action = gio::SimpleAction::new(name, None);
            let log = log.clone();
            let full = format!("{prefix}.{name}");
            action.connect_activate(move |_, _| log.borrow_mut().push((full.clone(), None)));
            group.add_action(&action);
        };

        let pane_group = gio::SimpleActionGroup::new();
        add(&pane_group, "pane", "split-right");
        add(&pane_group, "pane", "split-down");

        let terminal_group = gio::SimpleActionGroup::new();
        add(&terminal_group, "terminal", "copy");
        add(&terminal_group, "terminal", "paste");
        add(&terminal_group, "terminal", "close");

        let profile = gio::SimpleAction::new_stateful(
            "profile",
            Some(&String::static_variant_type()),
            &String::new().to_variant(),
        );
        let profile_log = log.clone();
        profile.connect_activate(move |_, param| {
            profile_log
                .borrow_mut()
                .push(("terminal.profile".into(), param.and_then(|v| v.get())));
        });
        terminal_group.add_action(&profile);

        anchor.insert_action_group("pane", Some(&pane_group));
        anchor.insert_action_group("terminal", Some(&terminal_group));
        (anchor, log)
    }

    /// Collects every `GtkModelButton` in `root`'s subtree labelled `label`.
    fn model_buttons(root: &gtk4::Widget, label: &str, out: &mut Vec<gtk4::Widget>) {
        if root.type_().name() == "GtkModelButton" && root.property::<String>("text") == label {
            out.push(root.clone());
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            model_buttons(&c, label, out);
            child = c.next_sibling();
        }
    }

    /// Clicks the single menu item labelled `label` inside `popover`.
    fn click_item(popover: &gtk4::PopoverMenu, label: &str) {
        let mut hits = Vec::new();
        model_buttons(popover.upcast_ref::<gtk4::Widget>(), label, &mut hits);
        assert_eq!(hits.len(), 1, "expected exactly one {label:?} menu item");
        let item = &hits[0];
        assert!(item.is_sensitive(), "{label:?} must be sensitive");
        item.activate();
    }

    /// Runs the main loop long enough for queued idles to settle.
    fn settle() {
        let ctx = glib::MainContext::default();
        for _ in 0..200 {
            ctx.iteration(false);
        }
    }

    /// Every terminal-popover menu item must reach its action.
    ///
    /// Regression: the popover unparented itself synchronously from its
    /// `closed` handler, and a menu item pops the popover down *before* its
    /// action fires — so the action lookup walked a hierarchy that no longer
    /// reached the widget holding the groups, and every item was a silent
    /// no-op while still rendering sensitive.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh terminal_popover_items_reach_their_actions"]
    fn terminal_popover_items_reach_their_actions() {
        crate::test_display::init_test_display();
        let window = gtk4::Window::new();
        let (anchor, log) = parent_with_actions();
        window.set_child(Some(&anchor));

        let names = vec!["Dark".to_string(), "Light".to_string()];
        for label in ["Copy", "Paste", "Split Right", "Split Down", "Close Pane"] {
            let popover = build_terminal_popover(
                &anchor,
                &test_profile(),
                no_active(),
                &names,
                |_| {},
                |_, _, _| {},
            );
            window.present();
            popover.popup();
            settle();
            click_item(&popover, label);
            settle();
        }

        assert_eq!(
            log.borrow()
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>(),
            vec![
                "terminal.copy",
                "terminal.paste",
                "pane.split-right",
                "pane.split-down",
                "terminal.close",
            ]
        );
    }

    /// The profile radio submenu must activate `terminal.profile` with the
    /// item's own name as the string target.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh profile_radio_item_passes_its_name"]
    fn profile_radio_item_passes_its_name() {
        crate::test_display::init_test_display();
        let window = gtk4::Window::new();
        let (anchor, log) = parent_with_actions();
        window.set_child(Some(&anchor));

        let names = vec!["Dark".to_string(), "Light".to_string()];
        let popover = build_terminal_popover(
            &anchor,
            &test_profile(),
            no_active(),
            &names,
            |_| {},
            |_, _, _| {},
        );
        window.present();
        popover.popup();
        settle();
        click_item(&popover, "Light");
        settle();

        assert_eq!(
            log.borrow().as_slice(),
            [("terminal.profile".to_string(), Some("Light".to_string()))]
        );
    }

    /// The chrome popover (pane header, window title, tab) carries the same
    /// split/close items and they must fire too.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh chrome_popover_items_reach_their_actions"]
    fn chrome_popover_items_reach_their_actions() {
        crate::test_display::init_test_display();
        let window = gtk4::Window::new();
        let (anchor, log) = parent_with_actions();
        window.set_child(Some(&anchor));

        for label in ["Split Right", "Split Down", "Close Pane"] {
            let popover = build_chrome_popover(
                &anchor,
                &test_profile(),
                no_active(),
                &[],
                "terminal.profile",
                |_| {},
                |_, _, _| {},
            );
            window.present();
            popover.popup();
            settle();
            click_item(&popover, label);
            settle();
        }

        assert_eq!(
            log.borrow()
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>(),
            vec!["pane.split-right", "pane.split-down", "terminal.close"]
        );
    }

    /// The popover must still release its parent reference once it closes —
    /// deferring the unparent must not turn into never unparenting.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_closed_popover_is_unparented"]
    fn a_closed_popover_is_unparented() {
        crate::test_display::init_test_display();
        let window = gtk4::Window::new();
        let (anchor, _log) = parent_with_actions();
        window.set_child(Some(&anchor));

        let popover = build_terminal_popover(
            &anchor,
            &test_profile(),
            no_active(),
            &[],
            |_| {},
            |_, _, _| {},
        );
        window.present();
        popover.popup();
        settle();
        assert!(popover.parent().is_some(), "popped up while parented");

        popover.popdown();
        settle();
        assert!(
            popover.parent().is_none(),
            "a closed popover must be unparented so it does not leak"
        );
    }

    /// The embedded dot widgets are plain buttons rather than menu items, and
    /// must keep working alongside the action-backed items.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh dot_widgets_still_fire_inside_the_popover"]
    fn dot_widgets_still_fire_inside_the_popover() {
        crate::test_display::init_test_display();
        let window = gtk4::Window::new();
        let (anchor, _log) = parent_with_actions();
        window.set_child(Some(&anchor));

        let picked = Rc::new(Cell::new(None));
        let sink = picked.clone();
        let popover = build_terminal_popover(
            &anchor,
            &test_profile(),
            no_active(),
            &[],
            move |i| sink.set(Some(i)),
            |_, _, _| {},
        );
        window.present();
        popover.popup();
        settle();

        fn first_dot(root: &gtk4::Widget) -> Option<gtk4::Button> {
            if root.has_css_class("context-dot") {
                return root.clone().downcast::<gtk4::Button>().ok();
            }
            let mut child = root.first_child();
            while let Some(c) = child {
                if let Some(found) = first_dot(&c) {
                    return Some(found);
                }
                child = c.next_sibling();
            }
            None
        }

        let dot = first_dot(popover.upcast_ref::<gtk4::Widget>()).expect("a dot button exists");
        dot.emit_clicked();
        settle();

        assert_eq!(picked.get(), Some(0), "the first dot reports seed index 0");
    }
}
