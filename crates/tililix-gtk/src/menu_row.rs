//! Menu rows that show their shortcut as keycaps.
//!
//! A `GtkModelButton` can only show GTK's accelerator label, Shift first
//! and spelled out, so hinted items are `custom` menu items filled with a
//! [`MenuRow`]. The row rebuilds, through public API, what a model button
//! does natively (gtkmodelbutton.c): the `modelbutton` CSS node with an
//! `accelerator` child, the menu-item role, the action's enabled state as
//! sensitivity, the selected highlight that follows hover and keyboard
//! focus, closing the menu on click, and the shortcut that clicks the row
//! while its menu is open.
//!
//! Builders stay declarative: they add [`menu_row`] items to their
//! `gio::Menu`, then call [`attach_rows`] once the `PopoverMenu` exists.
//!
//! Only the `:selected` highlight copies private GTK code; it lives in
//! [`selection`], line by line against the GTK source. The rest is public
//! API. The parity tests drive a native item and a row side by side, so a
//! GTK or libadwaita change to native rows fails a test. If an update breaks
//! the rows anyway, [`NATIVE_ROWS`] switches every hinted item back to
//! GTK's own.

use std::cell::{Cell, RefCell};

use gtk4::gio;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use tililix_core::KeyCombo;

/// Prefix of the `custom` id of a row slot; the action name follows.
const ROW_ID_PREFIX: &str = "tililix-row:";

/// Escape hatch: `true` makes [`menu_row`] emit GTK's native items, with
/// the shortcut as their `"accel"` attribute (GTK's label: Shift first,
/// spelled out), for when a GTK update breaks [`MenuRow`].
const NATIVE_ROWS: bool = false;

/// The menu item for `action`, the single choke point of hinted menus: a
/// slot that [`attach_rows`] fills with a [`MenuRow`], or with
/// [`NATIVE_ROWS`] a native item. The slot id derives from `action`, so one
/// menu holds at most one row per action.
pub(crate) fn menu_row(label: &str, action: &str) -> gio::MenuItem {
    if NATIVE_ROWS {
        native_item(label, action)
    } else {
        row_slot(label, action)
    }
}

/// A `custom` item that [`attach_rows`] fills with a [`MenuRow`].
fn row_slot(label: &str, action: &str) -> gio::MenuItem {
    let item = gio::MenuItem::new(Some(label), None);
    let id = format!("{ROW_ID_PREFIX}{action}");
    item.set_attribute_value("custom", Some(&id.to_variant()));
    item
}

/// A native item for `action` that GTK draws with its shortcut: the
/// `"accel"` attribute, which GtkModelButton also binds to the key while
/// the menu is open (gtkmodelbutton.c `update_accel`).
fn native_item(label: &str, action: &str) -> gio::MenuItem {
    let item = gio::MenuItem::new(Some(label), Some(action));
    if let Some(combo) = crate::keybinds::display_combo(action) {
        let accel = crate::keybinds::to_gtk_accelerator(&combo);
        item.set_attribute_value("accel", Some(&accel.to_variant()));
    }
    item
}

/// Fills the row slots of `model` (sections and submenus included) in
/// `popover`, whose model `model` is or is part of. Each row reads its
/// shortcut from the live keybind table now: a rebind needs a new menu.
pub(crate) fn attach_rows(popover: &gtk4::PopoverMenu, model: &impl IsA<gio::MenuModel>) {
    let model = model.upcast_ref::<gio::MenuModel>();
    for i in 0..model.n_items() {
        let custom = model
            .item_attribute_value(i, "custom", Some(glib::VariantTy::STRING))
            .and_then(|v| v.get::<String>());
        if let Some(action) = custom
            .as_deref()
            .and_then(|id| id.strip_prefix(ROW_ID_PREFIX))
        {
            let label = model
                .item_attribute_value(i, "label", Some(glib::VariantTy::STRING))
                .and_then(|v| v.get::<String>())
                .unwrap_or_default();
            let id = format!("{ROW_ID_PREFIX}{action}");
            popover.add_child(&MenuRow::new(&label, action), &id);
        }
        for link in [gio::MENU_LINK_SECTION, gio::MENU_LINK_SUBMENU] {
            if let Some(child) = model.item_link(i, link) {
                attach_rows(popover, &child);
            }
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct MenuRow {
        pub(super) combo: Cell<Option<KeyCombo>>,
        pub(super) shortcut: RefCell<Option<gtk4::ShortcutController>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MenuRow {
        const NAME: &'static str = "TililixMenuRow";
        type Type = super::MenuRow;
        type ParentType = gtk4::Button;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("modelbutton");
            klass.set_accessible_role(gtk4::AccessibleRole::MenuItem);
            // A popover's Enter activates its focus widget: click at once,
            // as a model button does, without GtkButton's pressed animation.
            klass.set_activate_signal_from_name("clicked");
        }
    }

    impl ObjectImpl for MenuRow {
        fn constructed(&self) {
            self.parent_constructed();
            super::selection::track(self.obj().upcast_ref());
        }
    }

    impl WidgetImpl for MenuRow {
        /// Installs the in-menu shortcut once the row is in a popover, as
        /// `update_accel` does: managed scope, so the popover dispatches it
        /// only while open, and nowhere else.
        fn root(&self) {
            self.parent_root();
            let row = self.obj();
            let in_popover = row.native().is_some_and(|n| n.is::<gtk4::Popover>());
            if !in_popover || self.shortcut.borrow().is_some() {
                return;
            }
            let Some(combo) = self.combo.get() else {
                return;
            };
            let accel = crate::keybinds::to_gtk_accelerator(&combo);
            let Some((key, mods)) = gtk4::accelerator_parse(accel.as_str()) else {
                return;
            };
            let controller = gtk4::ShortcutController::new();
            controller.set_scope(gtk4::ShortcutScope::Managed);
            controller.add_shortcut(gtk4::Shortcut::new(
                Some(gtk4::KeyvalTrigger::new(key, mods)),
                Some(gtk4::SignalAction::new("clicked")),
            ));
            row.add_controller(controller.clone());
            *self.shortcut.borrow_mut() = Some(controller);
        }
    }

    impl ButtonImpl for MenuRow {
        /// Closes the menu, then runs the action, in a model button's order.
        fn clicked(&self) {
            let row = self.obj();
            if let Some(popover) = row
                .ancestor(gtk4::Popover::static_type())
                .and_downcast::<gtk4::Popover>()
            {
                popover.popdown();
            }
            self.parent_clicked();
        }
    }
}

/// The `:selected` highlight, the one part of a row that copies private GTK
/// code: GtkPopoverMenu marks its active item through
/// `gtk_popover_menu_set_active_item`, which is not public API. Each line
/// names the GTK 4.22 code it reproduces; diff those lines on a GTK update.
mod selection {
    use gtk4::prelude::*;

    /// Type name of GTK's native menu item.
    const NATIVE_ITEM: &str = "GtkModelButton";

    /// Keeps `row`'s `:selected` flag the way GtkPopoverMenu keeps its
    /// active item's.
    pub(super) fn track(row: &gtk4::Widget) {
        let motion = gtk4::EventControllerMotion::new();
        // gtkmodelbutton.c:1449 pointer_cb, entering: open_submenu makes the
        // item active (:1398), and set_active_item grabs the focus
        // (gtkpopovermenu.c:268), which selects it below.
        motion.connect_enter(|controller, _, _| {
            if let Some(row) = controller.widget() {
                row.grab_focus();
            }
        });
        // gtkmodelbutton.c:1477 pointer_cb, leaving: set_active_item (NULL)
        // unselects the item (gtkpopovermenu.c:249) and leaves the focus.
        motion.connect_leave(|controller| {
            if let Some(row) = controller.widget() {
                row.unset_state_flags(gtk4::StateFlags::SELECTED);
            }
        });
        row.add_controller(motion);

        let focus = gtk4::EventControllerFocus::new();
        // gtkmodelbutton.c:1501 focus_in_cb: set_active_item (row) unselects
        // the previous active item and selects this one
        // (gtkpopovermenu.c:245-261). Rows unselect themselves on leaving, so
        // the previous item still selected can only be a native one, on the
        // same page: in a hinted menu, the Profile submenu opener.
        focus.connect_enter(|controller| {
            if let Some(row) = controller.widget() {
                for native in natives_on_page(&row) {
                    native.unset_state_flags(gtk4::StateFlags::SELECTED);
                }
                row.set_state_flags(gtk4::StateFlags::SELECTED, false);
            }
        });
        // Focus going back to that native item finds it still the menu's
        // active item, so its own focus_in_cb (gtkmodelbutton.c:1501) makes
        // no change (gtkpopovermenu.c:245) and would leave it unselected:
        // select it as set_active_item would (gtkpopovermenu.c:261).
        focus.connect_leave(|controller| {
            let Some(row) = controller.widget() else {
                return;
            };
            row.unset_state_flags(gtk4::StateFlags::SELECTED);
            glib::idle_add_local_once(move || {
                let focused = row.root().and_then(|root| root.focus());
                if let Some(native) = focused {
                    if natives_on_page(&row).contains(&native) {
                        native.set_state_flags(gtk4::StateFlags::SELECTED, false);
                    }
                }
            });
        });
        row.add_controller(focus);
    }

    /// The native items on `row`'s menu page: the stack page holding it, or
    /// the whole menu outside a stack.
    fn natives_on_page(row: &gtk4::Widget) -> Vec<gtk4::Widget> {
        let mut page = row.clone();
        while let Some(parent) = page.parent() {
            if parent.is::<gtk4::Stack>() || parent.is::<gtk4::PopoverMenu>() {
                break;
            }
            page = parent;
        }
        let mut found = Vec::new();
        let mut stack = vec![page];
        while let Some(widget) = stack.pop() {
            if widget.type_().name() == NATIVE_ITEM {
                found.push(widget.clone());
            }
            stack.extend(std::iter::successors(widget.first_child(), |w| {
                w.next_sibling()
            }));
        }
        found
    }
}

glib::wrapper! {
    /// One menu row: a label and, when the action is bound, its keycaps.
    pub struct MenuRow(ObjectSubclass<imp::MenuRow>)
        @extends gtk4::Button, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Actionable, gtk4::Buildable,
            gtk4::ConstraintTarget;
}

impl MenuRow {
    /// A row for `action`, with the keycaps of its current shortcut. The
    /// row's sensitivity follows the action's enabled state.
    pub(crate) fn new(label: &str, action: &str) -> Self {
        let row: Self = glib::Object::builder()
            .property("action-name", action)
            .build();
        let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        let text = gtk4::Label::builder()
            .label(label)
            .halign(gtk4::Align::Start)
            .accessible_role(gtk4::AccessibleRole::Presentation)
            .build();
        content.append(&text);
        row.update_property(&[gtk4::accessible::Property::Label(label)]);
        let combo = crate::keybinds::display_combo(action);
        if let Some(combo) = &combo {
            let kbd = crate::kbd::Kbd::new(combo);
            kbd.set_hexpand(true);
            kbd.set_halign(gtk4::Align::End);
            content.append(&kbd);
            let shortcut = crate::kbd::aria_shortcut(combo);
            row.update_property(&[gtk4::accessible::Property::KeyShortcuts(&shortcut)]);
        }
        row.set_child(Some(&content));
        row.imp().combo.set(combo);
        row
    }

    /// A choice for the radio `action` (`terminal.profile`, `tab.profile`) naming profile
    /// `name`: the name, a check when it is `current`, then its theme's swatch
    /// ([`crate::theme_swatch`]), laid out as the profile picker's rows. Clicking closes the
    /// menu and runs `action` with the name.
    pub(crate) fn profile(
        name: &str,
        action: &str,
        scheme: &tililix_core::ColorScheme,
        current: bool,
    ) -> Self {
        let row: Self = glib::Object::builder()
            .property("action-name", action)
            .property("action-target", name.to_variant())
            .build();
        let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let text = gtk4::Label::builder()
            .label(name)
            .halign(gtk4::Align::Start)
            .hexpand(true)
            .accessible_role(gtk4::AccessibleRole::Presentation)
            .build();
        content.append(&text);
        let check = gtk4::Image::from_icon_name("object-select-symbolic");
        // Kept in place when not current, so every row's swatch lines up.
        check.set_opacity(if current { 1.0 } else { 0.0 });
        content.append(&check);
        content.append(&crate::theme_swatch::swatch(scheme));
        row.set_child(Some(&content));
        row.update_property(&[gtk4::accessible::Property::Label(name)]);
        if current {
            row.update_state(&[gtk4::accessible::State::Checked(
                gtk4::AccessibleTristate::True,
            )]);
        }
        row
    }

    /// The row's label, as built.
    #[cfg(test)]
    pub(crate) fn label(&self) -> String {
        self.child()
            .and_then(|content| content.first_child())
            .and_downcast::<gtk4::Label>()
            .map(|label| label.text().into())
            .unwrap_or_default()
    }

    /// The combo the row shows, `None` without keycaps.
    #[cfg(test)]
    pub(crate) fn combo(&self) -> Option<KeyCombo> {
        self.imp().combo.get()
    }
}

/// Parity with GTK's native item: each test drives a native item and a row
/// in the same menu with the same input and expects the same result, so a
/// GTK or libadwaita change to native items turns a test red.
#[cfg(test)]
mod parity_tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::test_display::{point_at, xdotool};

    /// Actions run so far, by full name.
    type Log = Rc<RefCell<Vec<String>>>;

    /// An open menu over a presented window, with what its actions log.
    struct Menu {
        _window: gtk4::Window,
        popover: gtk4::PopoverMenu,
        log: Log,
        groups: Vec<gio::SimpleActionGroup>,
    }

    /// One menu item: `(label, action, native)`. Every action gets a
    /// logging `SimpleAction`, grouped by prefix on the menu's parent.
    fn open_menu(items: &[(&str, &str, bool)]) -> Menu {
        crate::test_display::init_test_display();
        let log: Log = Rc::default();
        let anchor = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        anchor.set_size_request(300, 300);
        let mut groups: Vec<(String, gio::SimpleActionGroup)> = Vec::new();
        let menu = gio::Menu::new();
        for &(label, action, native) in items {
            let (prefix, name) = action.split_once('.').expect("a prefixed action");
            if !groups.iter().any(|(p, _)| p == prefix) {
                groups.push((prefix.to_string(), gio::SimpleActionGroup::new()));
            }
            let (_, group) = groups.iter().find(|(p, _)| p == prefix).expect("added");
            let simple = gio::SimpleAction::new(name, None);
            let (log, full) = (log.clone(), action.to_string());
            simple.connect_activate(move |_, _| log.borrow_mut().push(full.clone()));
            group.add_action(&simple);
            let item = if native {
                native_item(label, action)
            } else {
                row_slot(label, action)
            };
            menu.append_item(&item);
        }
        for (prefix, group) in &groups {
            anchor.insert_action_group(prefix, Some(group));
        }
        let window = gtk4::Window::new();
        window.set_child(Some(&anchor));
        // The app's keycap styling, as the application loads it.
        crate::kbd::install_css(&gtk4::prelude::WidgetExt::display(&window));
        let popover = gtk4::PopoverMenu::from_model(Some(&menu));
        attach_rows(&popover, &menu);
        crate::context_menu::attach_transient(&popover, &anchor);
        window.present();
        popover.popup();
        settle(300);
        Menu {
            _window: window,
            popover,
            log,
            groups: groups.into_iter().map(|(_, g)| g).collect(),
        }
    }

    /// Runs the main loop for about `ms` milliseconds, so X input sent
    /// meanwhile arrives.
    fn settle(ms: u64) {
        let ctx = glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < deadline {
            ctx.iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// The label a menu item shows, native or row.
    fn label_of(widget: &gtk4::Widget) -> Option<String> {
        match widget.downcast_ref::<MenuRow>() {
            Some(row) => Some(row.label()),
            None => (widget.type_().name() == "GtkModelButton")
                .then(|| widget.property::<String>("text")),
        }
    }

    /// Every menu item in `popover`, native or row, in no particular order.
    fn items(popover: &gtk4::PopoverMenu) -> Vec<gtk4::Widget> {
        let mut found = Vec::new();
        let mut stack = vec![popover.clone().upcast::<gtk4::Widget>()];
        while let Some(widget) = stack.pop() {
            if label_of(&widget).is_some() {
                found.push(widget.clone());
            }
            stack.extend(std::iter::successors(widget.first_child(), |w| {
                w.next_sibling()
            }));
        }
        found
    }

    /// The item labelled `label`.
    fn item(popover: &gtk4::PopoverMenu, label: &str) -> gtk4::Widget {
        items(popover)
            .into_iter()
            .find(|w| label_of(w).as_deref() == Some(label))
            .unwrap_or_else(|| panic!("no {label:?} item"))
    }

    /// Labels of the items flagged `:selected`, sorted.
    fn selected(popover: &gtk4::PopoverMenu) -> Vec<String> {
        let mut labels: Vec<String> = items(popover)
            .iter()
            .filter(|w| w.state_flags().contains(gtk4::StateFlags::SELECTED))
            .filter_map(label_of)
            .collect();
        labels.sort();
        labels
    }

    /// The label of `popover`'s focused item, if an item has the focus.
    fn focused(popover: &gtk4::PopoverMenu) -> Option<String> {
        items(popover)
            .into_iter()
            .find(|w| w.has_focus())
            .and_then(|w| label_of(&w))
    }

    const NATIVE: (&str, &str, bool) = ("Native A", "t.native-a", true);
    const ROW: (&str, &str, bool) = ("Row B", "t.row-b", false);

    /// Hovering selects the item; leaving the menu unselects it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh parity_hover"]
    fn parity_hover_selects_and_leaving_unselects() {
        let menu = open_menu(&[NATIVE, ROW, ("Native C", "t.native-c", true)]);
        for label in ["Native A", "Row B"] {
            point_at(&item(&menu.popover, label));
            settle(300);
            assert_eq!(selected(&menu.popover), [label], "hovering {label}");
            xdotool(&["mousemove", "1279", "799"]);
            settle(300);
            assert!(
                selected(&menu.popover).is_empty(),
                "leaving {label}: {:?}",
                selected(&menu.popover)
            );
        }
    }

    /// The arrow keys' `move-focus` walks native items and rows alike, both
    /// ways, with exactly the focused item selected at every step.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh parity_arrow"]
    fn parity_arrow_focus_keeps_exactly_one_selected() {
        let menu = open_menu(&[
            NATIVE,
            ROW,
            ("Native C", "t.native-c", true),
            ("Row D", "t.row-d", false),
        ]);
        item(&menu.popover, "Native A").grab_focus();
        settle(100);
        assert_eq!(selected(&menu.popover), ["Native A"]);
        let walk = [
            (gtk4::DirectionType::Down, "Row B"),
            (gtk4::DirectionType::Down, "Native C"),
            (gtk4::DirectionType::Down, "Row D"),
            (gtk4::DirectionType::Up, "Native C"),
            (gtk4::DirectionType::Up, "Row B"),
            (gtk4::DirectionType::Up, "Native A"),
            (gtk4::DirectionType::Down, "Row B"),
            (gtk4::DirectionType::Up, "Native A"),
        ];
        for (direction, expected) in walk {
            // What the arrow keys' binding emits (gtkpopovermenu.c:553).
            menu.popover.emit_by_name::<()>("move-focus", &[&direction]);
            settle(100);
            assert_eq!(
                focused(&menu.popover).as_deref(),
                Some(expected),
                "{direction:?}"
            );
            assert_eq!(
                selected(&menu.popover),
                [expected],
                "{direction:?} to {expected}"
            );
        }
    }

    /// A click closes the menu and runs the item's action once.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh parity_click"]
    fn parity_click_closes_the_menu_and_runs_once() {
        for (label, action, native) in [NATIVE, ROW] {
            let menu = open_menu(&[(label, action, native)]);
            point_at(&item(&menu.popover, label));
            settle(200);
            xdotool(&["click", "1"]);
            settle(400);
            assert_eq!(
                menu.log.borrow().as_slice(),
                [action.to_string()],
                "{label}"
            );
            assert!(!menu.popover.is_visible(), "{label} closes its menu");
        }
    }

    /// A disabled action leaves either item insensitive.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh parity_disabled"]
    fn parity_disabled_action_makes_the_item_insensitive() {
        let menu = open_menu(&[NATIVE, ROW]);
        for (label, name) in [("Native A", "native-a"), ("Row B", "row-b")] {
            assert!(item(&menu.popover, label).is_sensitive(), "{label}");
            menu.groups[0]
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
                .expect(name)
                .set_enabled(false);
            settle(50);
            assert!(
                !item(&menu.popover, label).is_sensitive(),
                "{label} disabled"
            );
        }
    }

    /// Same height, same label inset, same accessible role, with and without
    /// a shortcut: the native item draws GTK's accelerator, the row keycaps.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh parity_metrics"]
    fn parity_metrics_and_role() {
        let menu = open_menu(&[
            NATIVE,
            ROW,
            ("Paste", "terminal.paste", true),
            ("Copy", "terminal.copy", false),
        ]);
        // The item's first label in widget order: its text, not its shortcut.
        fn first_label(widget: &gtk4::Widget) -> Option<gtk4::Label> {
            if let Ok(label) = widget.clone().downcast::<gtk4::Label>() {
                return Some(label);
            }
            std::iter::successors(widget.first_child(), |w| w.next_sibling())
                .find_map(|child| first_label(&child))
        }
        let label_inset = |item: &gtk4::Widget| {
            let label = first_label(item).expect("a label");
            let origin = label
                .compute_point(item, &gtk4::graphene::Point::zero())
                .expect("inside its item");
            (origin.x(), origin.y(), label.height())
        };
        for (native, row) in [("Native A", "Row B"), ("Paste", "Copy")] {
            let (native, row) = (item(&menu.popover, native), item(&menu.popover, row));
            let height = |w: &gtk4::Widget| w.measure(gtk4::Orientation::Vertical, -1).1;
            assert_eq!(height(&native), height(&row), "preferred height");
            assert_eq!(native.height(), row.height(), "allocated height");
            assert_eq!(native.width(), row.width(), "width");
            assert_eq!(label_inset(&native), label_inset(&row), "label inset");
            assert_eq!(native.accessible_role(), row.accessible_role());
        }
        // Keycaps take the native accelerator's colour: the native item's
        // second label is its accelerator, the row's second its first cap.
        let second_label = |item: &gtk4::Widget| {
            let mut labels = Vec::new();
            let mut stack = vec![item.clone()];
            while let Some(widget) = stack.pop() {
                if let Ok(label) = widget.clone().downcast::<gtk4::Label>() {
                    labels.push(label);
                }
                let children: Vec<_> =
                    std::iter::successors(widget.first_child(), |w| w.next_sibling()).collect();
                stack.extend(children.into_iter().rev());
            }
            labels.into_iter().nth(1).expect("a shortcut label")
        };
        let accel = second_label(&item(&menu.popover, "Paste"));
        let cap = second_label(&item(&menu.popover, "Copy"));
        assert_eq!(accel.css_name(), "accelerator", "the native accelerator");
        assert_eq!(
            cap.color(),
            accel.color(),
            "keycaps wear the accelerator colour"
        );
    }

    /// The escape hatch builds GTK's own item, carrying the shortcut as its
    /// accel.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh native_fallback"]
    fn native_fallback_item_is_native_with_its_accel() {
        let menu = open_menu(&[("Copy", "terminal.copy", true)]);
        let copy = item(&menu.popover, "Copy");
        assert_eq!(copy.type_().name(), "GtkModelButton");
        assert_eq!(
            copy.property::<Option<String>>("accel").as_deref(),
            Some("<Ctrl><Shift>c")
        );
    }
}
