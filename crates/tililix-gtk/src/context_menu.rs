//! Context dot menu widget and pane context popover.
//!
//! Provides [`build_dot_menu`], the context colour row shared by every
//! context menu: seed dots harmonized against the active scheme's
//! [`SchemeColorProfile`], a swatch for an active custom colour, and a
//! color-picker button that opens a [`gtk4::ColorDialog`].

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use tililix_core::context::{toggle_context, ContextColorSpec, SchemeColorProfile, CONTEXT_SEEDS};
use tililix_core::HexColor;
use tililix_i18n::{gettext, gettext_noop, pgettext};

use crate::menu_row::{attach_rows, menu_row};

/// Tooltip and accessible name of the active custom colour's swatch (a msgid:
/// translate at use).
// Translators: [tooltip] Context colour menu › Custom colour dot. Shown when the pane or tab uses a colour picked by hand rather than a named one. Also the accessible name. Max 20 chars.
pub const CUSTOM_SWATCH_LABEL: &str = gettext_noop("Custom color");

/// Reads the context colour currently assigned to whatever the dot menu edits.
///
/// The dot menu outlives the click that changes the selection, so it cannot
/// capture the active colour by value: a popover that stayed open would keep
/// ringing the colour that was set when it opened. Every dot asks this instead,
/// both when it draws and when it is clicked, so the ring and the toggle both
/// follow the model.
pub type ActiveSpec = Rc<dyn Fn() -> Option<ContextColorSpec>>;

/// Builds the context colour row: 13 seed dots, a swatch for the active
/// custom colour, and a custom-colour picker button.
///
/// Each seed dot is rendered harmonized against `profile`. A dot or the
/// custom swatch, when clicked, calls `on_change` with
/// [`toggle_context`]`(active(), clicked)`: re-clicking the colour already
/// shown clears it. The ring marks whatever [`ContextColorSpec::same_choice`]
/// matches, so ring and toggle cannot disagree. The custom swatch exists only
/// while a `Fixed` colour is active (always ringed); the picker button opens a
/// [`gtk4::ColorDialog`] whose result is set, never toggled.
///
/// Every click repaints the row, so a popover that stays open shows the new
/// selection immediately.
pub fn build_dot_menu(
    profile: &SchemeColorProfile,
    active: ActiveSpec,
    on_change: impl Fn(Option<ContextColorSpec>) + Clone + 'static,
) -> gtk4::Box {
    let container = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    container.set_halign(gtk4::Align::Center);
    container.set_margin_top(4);
    container.set_margin_bottom(4);
    container.set_margin_start(6);
    container.set_margin_end(6);

    let row1 = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    let row2 = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);

    let custom_btn = custom_swatch(profile, active.clone());

    // Every click repaints every swatch: the ring moves off the old selection
    // at the same moment it lands on the new one, and the custom swatch comes
    // and goes with the custom colour.
    let dots: Rc<RefCell<Vec<gtk4::DrawingArea>>> =
        Rc::new(RefCell::new(Vec::with_capacity(CONTEXT_SEEDS.len())));
    let repaint: Rc<dyn Fn()> = {
        let dots = dots.clone();
        let active = active.clone();
        let custom_btn = custom_btn.downgrade();
        Rc::new(move || {
            for dot in dots.borrow().iter() {
                dot.queue_draw();
            }
            if let Some(btn) = custom_btn.upgrade() {
                btn.set_visible(matches!(active(), Some(ContextColorSpec::Fixed(_))));
                if let Some(child) = btn.child() {
                    child.queue_draw();
                }
            }
        })
    };
    repaint();

    let pick = {
        let active = active.clone();
        let on_change = on_change.clone();
        let repaint = repaint.clone();
        move |clicked: ContextColorSpec| {
            on_change(toggle_context(active().as_ref(), clicked));
            repaint();
        }
    };
    let set_fixed = {
        let repaint = repaint.clone();
        move |r: u8, g: u8, b: u8| {
            on_change(Some(ContextColorSpec::Fixed(HexColor { r, g, b })));
            repaint();
        }
    };

    for (i, seed) in CONTEXT_SEEDS.iter().enumerate() {
        let spec = ContextColorSpec::Harmonized {
            hue: seed.hue,
            chroma: seed.chroma,
        };
        let rgb = profile.resolve_context_color(&spec);

        let da = gtk4::DrawingArea::new();
        da.set_content_width(12);
        da.set_content_height(12);
        let active_for_draw = active.clone();
        let spec_for_draw = spec.clone();
        da.set_draw_func(move |_da, cr, width, height| {
            let ringed = active_for_draw().is_some_and(|a| a.same_choice(&spec_for_draw));
            draw_swatch(cr, width, height, rgb, ringed);
        });

        let btn = gtk4::Button::new();
        btn.set_child(Some(&da));
        btn.add_css_class("flat");
        btn.add_css_class("circular");
        btn.add_css_class("context-dot");
        let name = gettext(seed.name);
        btn.set_tooltip_text(Some(&name));
        btn.update_property(&[gtk4::accessible::Property::Label(&name)]);

        let pick = pick.clone();
        btn.connect_clicked(move |_| pick(spec.clone()));

        // Long-press on a dot opens the color picker.
        let fixed_cb = set_fixed.clone();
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

    {
        let active = active.clone();
        custom_btn.connect_clicked(move |_| {
            // The swatch shows the active custom colour, so this re-click
            // clears it through the same toggle as the seed dots.
            if let Some(spec @ ContextColorSpec::Fixed(_)) = active() {
                pick(spec);
            }
        });
    }
    row2.append(&custom_btn);

    let icon = gtk4::Image::from_icon_name("tililix-palette-symbolic");
    icon.set_pixel_size(16);
    let picker_btn = gtk4::Button::new();
    picker_btn.set_child(Some(&icon));
    picker_btn.add_css_class("flat");
    picker_btn.add_css_class("circular");
    picker_btn.add_css_class("context-picker");
    // Translators: [tooltip] Context colour menu › Palette button. Opens a colour chooser to mark the pane or tab with any colour. Also the accessible name. Max 30 chars.
    let picker_label = gettext("Pick custom color");
    picker_btn.set_tooltip_text(Some(&picker_label));
    picker_btn.update_property(&[gtk4::accessible::Property::Label(&picker_label)]);
    picker_btn.connect_clicked(move |btn| {
        show_color_chooser(btn, &set_fixed);
    });
    row2.append(&picker_btn);

    container.append(&row1);
    container.append(&row2);

    container
}

/// The swatch showing the active custom colour, hidden until one is active.
/// Its colour is read from `active` on every draw, like the seed dots' ring.
fn custom_swatch(profile: &SchemeColorProfile, active: ActiveSpec) -> gtk4::Button {
    let da = gtk4::DrawingArea::new();
    da.set_content_width(12);
    da.set_content_height(12);
    let profile = profile.clone();
    da.set_draw_func(move |_da, cr, width, height| {
        if let Some(spec @ ContextColorSpec::Fixed(_)) = active() {
            let rgb = profile.resolve_context_color(&spec);
            draw_swatch(cr, width, height, rgb, true);
        }
    });

    let btn = gtk4::Button::new();
    btn.set_child(Some(&da));
    btn.add_css_class("flat");
    btn.add_css_class("circular");
    btn.add_css_class("context-dot");
    btn.add_css_class("context-custom");
    let label = gettext(CUSTOM_SWATCH_LABEL);
    btn.set_tooltip_text(Some(&label));
    btn.update_property(&[gtk4::accessible::Property::Label(&label)]);
    btn.set_visible(false);
    btn
}

/// Paints one colour dot centred in a `width`×`height` area, with a contrast
/// ring around it when `ringed` (black on light colours, white on dark).
fn draw_swatch(
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    (r, g, b): (u8, u8, u8),
    ringed: bool,
) {
    let cx = width as f64 / 2.0;
    let cy = height as f64 / 2.0;

    cr.arc(cx, cy, 4.0, 0.0, 2.0 * std::f64::consts::PI);
    cr.set_source_rgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let _ = cr.fill();

    if ringed {
        let lum = 0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64;
        let ring = if lum > 128.0 { 0.0 } else { 1.0 };
        cr.arc(cx, cy, 5.5, 0.0, 2.0 * std::f64::consts::PI);
        cr.set_source_rgb(ring, ring, ring);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
    }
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
pub(crate) fn attach_transient(popover: &impl IsA<gtk4::Popover>, parent: &impl IsA<gtk4::Widget>) {
    let popover = popover.upcast_ref::<gtk4::Popover>();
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
/// native menu items (Open Link and Copy Link Address when `link`, Copy,
/// Paste, Find…, Split, Profile submenu, Close).
///
/// Uses `PopoverMenu` with a `gio::Menu` model so menu items render with
/// native GTK styling; the action items are [`MenuRow`](crate::menu_row::MenuRow)s
/// showing their shortcut from the live keybind table, read at build time.
/// The dot menu is embedded as a custom widget above the menu items.
/// `profiles` (in the caller's order, the user's profile order) become a
/// Profile submenu on the stateful `terminal.profile` action, each row with its
/// theme's swatch and a check on `current`; an empty list omits the submenu.
#[allow(clippy::too_many_arguments)]
pub fn build_terminal_popover(
    parent: &impl IsA<gtk4::Widget>,
    profile: &SchemeColorProfile,
    active: ActiveSpec,
    profiles: &[MenuProfile],
    current: Option<&str>,
    link: bool,
    on_change: impl Fn(Option<ContextColorSpec>) + Clone + 'static,
) -> gtk4::PopoverMenu {
    let menu = gio::Menu::new();

    let custom_item = gio::MenuItem::new(None, None);
    custom_item.set_attribute_value("custom", Some(&"dot-menu".to_variant()));
    menu.append_item(&custom_item);

    if link {
        let links = gio::Menu::new();
        links.append_item(&menu_row(
            // Translators: [menu-item] Terminal context menu. Opens the link under the pointer in its default application. Max 30 chars.
            &gettext("Open Link"),
            "terminal.open-link",
        ));
        links.append_item(&menu_row(
            // Translators: [menu-item] Terminal context menu. Copies the address of the link under the pointer to the clipboard. Max 30 chars.
            &gettext("Copy Link Address"),
            "terminal.copy-link",
        ));
        menu.append_section(None, &links);
    }

    let clipboard = gio::Menu::new();
    // Translators: [menu-item] Terminal context menu. Copies the selected text to the clipboard. Max 30 chars.
    clipboard.append_item(&menu_row(&gettext("Copy"), "terminal.copy"));
    // Translators: [menu-item] Terminal context menu. Pastes the clipboard into this terminal. Max 30 chars.
    let paste = pgettext("pane-menu", "Paste");
    clipboard.append_item(&menu_row(&paste, "terminal.paste"));
    // Translators: [menu-item] Terminal context menu. Opens the find bar to search this pane's text and scrollback. Max 30 chars.
    clipboard.append_item(&menu_row(&gettext("Find…"), "terminal.find"));
    menu.append_section(None, &clipboard);

    let splits = gio::Menu::new();
    splits.append_item(&menu_row(
        // Translators: [menu-item, physical] Pane context menu. Splits the pane and puts the new one on its right, also in right-to-left languages. Max 30 chars.
        &gettext("Split Right"),
        "pane.split-right",
    ));
    splits.append_item(&menu_row(
        // Translators: [menu-item, physical] Pane context menu. Splits the pane and puts the new one below it. Max 30 chars.
        &gettext("Split Down"),
        "pane.split-down",
    ));
    menu.append_section(None, &splits);

    if !profiles.is_empty() {
        menu.append_submenu(
            // Translators: [menu-item] Pane context menu. Submenu listing the profiles to switch this pane to. Max 30 chars.
            Some(&gettext("Profile")),
            &profile_submenu(profiles),
        );
    }

    let close = gio::Menu::new();
    close.append_item(&menu_row(
        // Translators: [menu-item] Pane context menu. Closes this pane and ends its program. Max 30 chars.
        &gettext("Close Pane"),
        "terminal.close",
    ));
    menu.append_section(None, &close);

    let popover = gtk4::PopoverMenu::from_model(Some(&menu));
    popover.set_has_arrow(false);
    attach_rows(&popover, &menu);
    attach_profile_rows(&popover, profiles, "terminal.profile", current);
    attach_transient(&popover, parent);

    let dot_menu = build_dot_menu(profile, active, on_change);
    popover.add_child(&dot_menu, "dot-menu");

    popover
}

/// Builds a header/tab right-click popover menu: dot menu header +
/// Split/Profile/Close only (no Copy/Paste — those are terminal actions).
/// `profiles` and `current` are handled as in [`build_terminal_popover`], on
/// `profile_action`.
pub fn build_chrome_popover(
    parent: &impl IsA<gtk4::Widget>,
    profile: &SchemeColorProfile,
    active: ActiveSpec,
    profiles: &[MenuProfile],
    current: Option<&str>,
    profile_action: &str,
    on_change: impl Fn(Option<ContextColorSpec>) + Clone + 'static,
) -> gtk4::PopoverMenu {
    let menu = gio::Menu::new();

    let custom_item = gio::MenuItem::new(None, None);
    custom_item.set_attribute_value("custom", Some(&"dot-menu".to_variant()));
    menu.append_item(&custom_item);

    let splits = gio::Menu::new();
    splits.append_item(&menu_row(
        // Translators: [menu-item, physical] Pane context menu. Splits the pane and puts the new one on its right, also in right-to-left languages. Max 30 chars.
        &gettext("Split Right"),
        "pane.split-right",
    ));
    splits.append_item(&menu_row(
        // Translators: [menu-item, physical] Pane context menu. Splits the pane and puts the new one below it. Max 30 chars.
        &gettext("Split Down"),
        "pane.split-down",
    ));
    menu.append_section(None, &splits);

    if !profiles.is_empty() {
        menu.append_submenu(
            // Translators: [menu-item] Pane context menu. Submenu listing the profiles to switch this pane to. Max 30 chars.
            Some(&gettext("Profile")),
            &profile_submenu(profiles),
        );
    }

    let close = gio::Menu::new();
    close.append_item(&menu_row(
        // Translators: [menu-item] Pane context menu. Closes this pane and ends its program. Max 30 chars.
        &gettext("Close Pane"),
        "terminal.close",
    ));
    menu.append_section(None, &close);

    let popover = gtk4::PopoverMenu::from_model(Some(&menu));
    popover.set_has_arrow(false);
    attach_rows(&popover, &menu);
    attach_profile_rows(&popover, profiles, profile_action, current);
    attach_transient(&popover, parent);

    let dot_menu = build_dot_menu(profile, active, on_change);
    popover.add_child(&dot_menu, "dot-menu");

    popover
}

/// A profile as the menus list it: its name and the theme its swatch shows.
pub(crate) struct MenuProfile {
    pub(crate) name: String,
    pub(crate) scheme: tililix_core::ColorScheme,
}

/// Prefix of the `custom` id of a profile row slot; the row's index follows.
const PROFILE_ROW_PREFIX: &str = "tililix-profile:";

/// The Profile submenu: one slot per profile, filled by [`attach_profile_rows`].
fn profile_submenu(profiles: &[MenuProfile]) -> gio::Menu {
    let menu = gio::Menu::new();
    for (index, profile) in profiles.iter().enumerate() {
        let item = gio::MenuItem::new(Some(&profile.name), None);
        let id = format!("{PROFILE_ROW_PREFIX}{index}");
        item.set_attribute_value("custom", Some(&id.to_variant()));
        menu.append_item(&item);
    }
    menu
}

/// Fills [`profile_submenu`]'s slots with profile rows on `action`, the one named `current`
/// checked.
fn attach_profile_rows(
    popover: &gtk4::PopoverMenu,
    profiles: &[MenuProfile],
    action: &str,
    current: Option<&str>,
) {
    for (index, profile) in profiles.iter().enumerate() {
        let row = crate::menu_row::MenuRow::profile(
            &profile.name,
            action,
            &profile.scheme,
            current == Some(profile.name.as_str()),
        );
        popover.add_child(&row, &format!("{PROFILE_ROW_PREFIX}{index}"));
    }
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
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    /// A neutral profile: the dots' exact hues are irrelevant here.
    /// An [`ActiveSpec`] that reports no assigned context colour.
    fn no_active() -> ActiveSpec {
        Rc::new(|| None)
    }

    fn test_profile() -> SchemeColorProfile {
        SchemeColorProfile {
            palette_oklch: vec![(0.0, 0.13, 0.5); 16],
            median_chroma: 0.13,
            bg_lightness: 0.2,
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
        add(&terminal_group, "terminal", "find");
        add(&terminal_group, "terminal", "close");
        add(&terminal_group, "terminal", "open-link");
        add(&terminal_group, "terminal", "copy-link");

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

    /// Collects every menu item in `root`'s subtree labelled `label`: our
    /// [`MenuRow`](crate::menu_row::MenuRow)s and GTK's native model buttons
    /// (the Profile submenu and its radios).
    fn model_buttons(root: &gtk4::Widget, label: &str, out: &mut Vec<gtk4::Widget>) {
        let item_label = match root.downcast_ref::<crate::menu_row::MenuRow>() {
            Some(row) => Some(row.label()),
            None => {
                (root.type_().name() == "GtkModelButton").then(|| root.property::<String>("text"))
            }
        };
        if item_label.as_deref() == Some(label) {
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

    /// Runs the main loop for about `ms` milliseconds, so real X input sent
    /// meanwhile arrives.
    fn settle_for(ms: u64) {
        let ctx = glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < deadline {
            ctx.iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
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

        let names = menu_profiles(&["Dark", "Light"]);
        for label in [
            "Copy",
            "Paste",
            "Find…",
            "Split Right",
            "Split Down",
            "Close Pane",
        ] {
            let popover = build_terminal_popover(
                &anchor,
                &test_profile(),
                no_active(),
                &names,
                None,
                false,
                |_| {},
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
                "terminal.find",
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

        let names = menu_profiles(&["Dark", "Light"]);
        let popover = build_terminal_popover(
            &anchor,
            &test_profile(),
            no_active(),
            &names,
            None,
            false,
            |_| {},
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

    /// Profiles named `names`, each on the default theme.
    fn menu_profiles(names: &[&str]) -> Vec<MenuProfile> {
        names
            .iter()
            .map(|name| MenuProfile {
                name: (*name).to_owned(),
                scheme: tililix_core::color_scheme::default_scheme().clone(),
            })
            .collect()
    }

    /// The single menu row labelled `label` inside `popover`.
    fn row(popover: &gtk4::PopoverMenu, label: &str) -> crate::menu_row::MenuRow {
        let mut hits = Vec::new();
        model_buttons(popover.upcast_ref::<gtk4::Widget>(), label, &mut hits);
        assert_eq!(hits.len(), 1, "one {label:?} item");
        hits[0]
            .clone()
            .downcast::<crate::menu_row::MenuRow>()
            .expect("a menu row")
    }

    /// Menu rows show the live table's shortcut: a rebind moves the keycaps,
    /// an unbound action shows none, and a profile radio stays native.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh terminal_popover_shows_rebound_shortcuts"]
    fn terminal_popover_shows_rebound_shortcuts() {
        crate::test_display::init_test_display();
        let window = gtk4::Window::new();
        let (anchor, _log) = parent_with_actions();
        window.set_child(Some(&anchor));
        let overrides = [
            ("ctrl+shift+e".to_string(), "pane.split-right".to_string()),
            ("ctrl+shift+v".to_string(), String::new()),
        ];
        crate::keybinds::reload_keybinds(&overrides.into_iter().collect());

        let names = menu_profiles(&["Dark"]);
        let popover = build_terminal_popover(
            &anchor,
            &test_profile(),
            no_active(),
            &names,
            None,
            false,
            |_| {},
        );
        window.present();
        popover.popup();
        settle();
        let combo = |s: &str| tililix_core::KeyCombo::from_config_str(s).expect(s);
        // The keycaps a row draws, as text ("" for the Shift icon).
        let caps = |label: &str| -> Vec<String> {
            let row = row(&popover, label);
            let Some(kbd) = row
                .child()
                .and_then(|content| content.last_child())
                .and_then(|w| w.downcast::<crate::kbd::Kbd>().ok())
            else {
                return Vec::new();
            };
            std::iter::successors(kbd.first_child(), |w| w.next_sibling())
                .filter(|w| w.has_css_class("keycap"))
                .map(|cap| match cap.downcast::<gtk4::Label>() {
                    Ok(label) => label.text().to_string(),
                    Err(_) => String::new(),
                })
                .collect()
        };
        let ctrl = crate::kbd::modifier_label(tililix_core::KeyModifiers::CTRL);
        assert!(!ctrl.is_empty() && !ctrl.contains('+'), "{ctrl:?}");

        assert_eq!(
            row(&popover, "Split Right").combo(),
            Some(combo("ctrl+shift+e"))
        );
        assert_eq!(
            caps("Split Right"),
            [ctrl.clone(), String::new(), "E".into()]
        );
        assert_eq!(
            row(&popover, "Split Down").combo(),
            Some(combo("ctrl+alt+d"))
        );
        assert_eq!(caps("Copy"), [ctrl, String::new(), "C".into()]);
        assert_eq!(row(&popover, "Paste").combo(), None, "unbound by the user");
        assert!(caps("Paste").is_empty());
        // The rows' only native neighbour on the menu page is the Profile
        // submenu opener: the one item `menu_row::selection` must unselect.
        let mut natives = Vec::new();
        let mut stack = vec![popover.clone().upcast::<gtk4::Widget>()];
        while let Some(widget) = stack.pop() {
            if widget.type_().name() == "GtkModelButton" && widget.is_drawable() {
                natives.push(widget.property::<String>("text"));
            }
            stack.extend(std::iter::successors(widget.first_child(), |w| {
                w.next_sibling()
            }));
        }
        assert_eq!(natives, ["Profile"]);
        let mut profiles = Vec::new();
        model_buttons(popover.upcast_ref(), "Dark", &mut profiles);
        assert_eq!(profiles.len(), 1);
        let swatches = std::iter::successors(profiles[0].first_child(), |w| w.first_child())
            .find_map(|content| {
                let mut found = Vec::new();
                let mut child = content.first_child();
                while let Some(widget) = child {
                    if widget.is::<gtk4::DrawingArea>() {
                        found.push(widget.clone());
                    }
                    child = widget.next_sibling();
                }
                (!found.is_empty()).then_some(found)
            })
            .unwrap_or_default();
        assert_eq!(
            swatches.len(),
            1,
            "a profile row carries its theme's swatch"
        );
        crate::keybinds::reload_keybinds(&std::collections::HashMap::new());
    }

    /// A row whose action is disabled is insensitive, and follows the action
    /// back when it is enabled again.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_disabled_action_leaves_its_row_insensitive"]
    fn a_disabled_action_leaves_its_row_insensitive() {
        crate::test_display::init_test_display();
        let window = gtk4::Window::new();
        let anchor = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let group = gio::SimpleActionGroup::new();
        for name in ["copy", "paste", "close"] {
            group.add_action(&gio::SimpleAction::new(name, None));
        }
        let paste = group
            .lookup_action("paste")
            .and_downcast::<gio::SimpleAction>()
            .expect("paste");
        paste.set_enabled(false);
        anchor.insert_action_group("terminal", Some(&group));
        window.set_child(Some(&anchor));

        let popover = build_terminal_popover(
            &anchor,
            &test_profile(),
            no_active(),
            &[],
            None,
            false,
            |_| {},
        );
        window.present();
        popover.popup();
        settle();
        assert!(row(&popover, "Copy").is_sensitive());
        assert!(!row(&popover, "Paste").is_sensitive());
        paste.set_enabled(true);
        settle();
        assert!(row(&popover, "Paste").is_sensitive());
    }

    /// Keyboard navigation reaches the rows: from Copy, Down then Return
    /// runs Paste, the row below.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh arrow_keys_and_return_activate_a_row"]
    fn arrow_keys_and_return_activate_a_row() {
        use crate::test_display::{point_at, xdotool};
        crate::test_display::init_test_display();
        let window = gtk4::Window::new();
        let (anchor, log) = parent_with_actions();
        window.set_child(Some(&anchor));
        let popover = build_terminal_popover(
            &anchor,
            &test_profile(),
            no_active(),
            &[],
            None,
            false,
            |_| {},
        );
        window.present();
        popover.popup();
        settle();

        // Hovering a row gives it the keyboard focus, as a model button does.
        let copy = row(&popover, "Copy");
        point_at(&copy);
        settle_for(300);
        assert!(copy.has_focus(), "hover focuses the row");
        assert!(copy.state_flags().contains(gtk4::StateFlags::SELECTED));

        xdotool(&["key", "Down"]);
        settle_for(300);
        let paste = row(&popover, "Paste");
        assert!(paste.has_focus(), "Down moves to the next row");
        assert!(paste.state_flags().contains(gtk4::StateFlags::SELECTED));
        assert!(!copy.state_flags().contains(gtk4::StateFlags::SELECTED));

        xdotool(&["key", "Return"]);
        settle_for(300);
        assert_eq!(
            log.borrow().as_slice(),
            [("terminal.paste".to_string(), None)]
        );
        assert!(!popover.is_visible(), "the row closes its menu");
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
                None,
                "terminal.profile",
                |_| {},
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
            None,
            false,
            |_| {},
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

        let picked = Rc::new(RefCell::new(None));
        let sink = picked.clone();
        let popover = build_terminal_popover(
            &anchor,
            &test_profile(),
            no_active(),
            &[],
            None,
            false,
            move |spec| *sink.borrow_mut() = Some(spec),
        );
        window.present();
        popover.popup();
        settle();

        let dot = find_button(popover.upcast_ref::<gtk4::Widget>(), "context-dot")
            .expect("a dot button exists");
        dot.emit_clicked();
        settle();

        let first = &CONTEXT_SEEDS[0];
        assert_eq!(
            *picked.borrow(),
            Some(Some(ContextColorSpec::Harmonized {
                hue: first.hue,
                chroma: first.chroma,
            })),
            "the first dot assigns the first seed"
        );
    }

    /// The first button carrying CSS class `class` under `root`, depth-first.
    fn find_button(root: &gtk4::Widget, class: &str) -> Option<gtk4::Button> {
        if root.has_css_class(class) {
            return root.clone().downcast::<gtk4::Button>().ok();
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            if let Some(found) = find_button(&c, class) {
                return Some(found);
            }
            child = c.next_sibling();
        }
        None
    }

    /// An active custom colour gets its own ringed swatch, and clicking it
    /// clears the colour through the same toggle as the seed dots; with no
    /// custom colour active the swatch is hidden.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_custom_swatch_clears_the_active_custom_colour"]
    fn the_custom_swatch_clears_the_active_custom_colour() {
        crate::test_display::init_test_display();
        let window = gtk4::Window::new();
        let custom = ContextColorSpec::Fixed(HexColor {
            r: 10,
            g: 200,
            b: 30,
        });
        let current = Rc::new(RefCell::new(Some(custom)));
        let active: ActiveSpec = {
            let current = current.clone();
            Rc::new(move || current.borrow().clone())
        };
        let sink = current.clone();
        let row = build_dot_menu(&test_profile(), active, move |spec| {
            *sink.borrow_mut() = spec
        });
        window.set_child(Some(&row));
        window.present();
        settle();

        let swatch = find_button(row.upcast_ref::<gtk4::Widget>(), "context-custom")
            .expect("the custom swatch exists");
        assert!(swatch.is_visible(), "an active custom colour is shown");

        swatch.emit_clicked();
        settle();

        assert_eq!(*current.borrow(), None, "re-clicking it clears it");
        assert!(!swatch.is_visible(), "no custom colour, no swatch");
    }

    /// Over a link the menu adds "Open Link" and "Copy Link Address", which
    /// reach their actions; elsewhere they are absent.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh link_items_reach_their_actions"]
    fn link_items_reach_their_actions() {
        crate::test_display::init_test_display();
        let window = gtk4::Window::new();
        let (anchor, log) = parent_with_actions();
        window.set_child(Some(&anchor));
        for label in ["Open Link", "Copy Link Address"] {
            let popover = build_terminal_popover(
                &anchor,
                &test_profile(),
                no_active(),
                &[],
                None,
                true,
                |_| {},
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
            ["terminal.open-link", "terminal.copy-link"]
        );
        let plain = build_terminal_popover(
            &anchor,
            &test_profile(),
            no_active(),
            &[],
            None,
            false,
            |_| {},
        );
        plain.popup();
        settle();
        let mut hits = Vec::new();
        model_buttons(plain.upcast_ref::<gtk4::Widget>(), "Open Link", &mut hits);
        assert!(hits.is_empty(), "no link, no link items");
    }
}
