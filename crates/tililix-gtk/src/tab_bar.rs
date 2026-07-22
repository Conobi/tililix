//! Custom tab bar widget for Tililix.
//!
//! Replaces `adw::TabBar` with a fully controlled horizontal box of
//! tab buttons. Syncs with `adw::TabView` via GObject signals.

mod imp {
    use std::cell::RefCell;

    use glib::subclass::prelude::*;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;

    /// Inner implementation for [`super::TililixTabBar`].
    pub struct TililixTabBar {
        /// The backing TabView page model.
        pub(super) tab_view: RefCell<Option<libadwaita::TabView>>,
        /// The "+" button (always last child).
        pub(super) plus_button: gtk4::Button,
        /// Per-page signal handlers (disconnected on rebuild).
        pub(super) page_signals: RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>,
        /// TabView-level signal handlers (disconnected on set_view(None)).
        pub(super) view_signals: RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>,
    }

    impl Default for TililixTabBar {
        fn default() -> Self {
            Self {
                tab_view: RefCell::new(None),
                plus_button: gtk4::Button::from_icon_name("tab-new-symbolic"),
                page_signals: RefCell::new(Vec::new()),
                view_signals: RefCell::new(Vec::new()),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TililixTabBar {
        const NAME: &'static str = "TililixTabBar";
        type Type = super::TililixTabBar;
        type ParentType = gtk4::Box;
    }

    impl ObjectImpl for TililixTabBar {
        fn constructed(&self) {
            self.parent_constructed();

            let bar = self.obj();
            bar.set_orientation(gtk4::Orientation::Horizontal);
            bar.set_spacing(2);

            self.plus_button.set_tooltip_text(Some("New Session"));
            self.plus_button.add_css_class("flat");
            self.plus_button.add_css_class("tililix-tab-new");
            self.plus_button.set_action_name(Some("win.new-session"));

            bar.append(&self.plus_button);
        }

        fn dispose(&self) {
            // Disconnect all per-page signals.
            for (obj, id) in self.page_signals.borrow_mut().drain(..) {
                obj.disconnect(id);
            }
            // Disconnect all TabView-level signals.
            for (obj, id) in self.view_signals.borrow_mut().drain(..) {
                obj.disconnect(id);
            }
        }
    }

    impl WidgetImpl for TililixTabBar {}
    impl BoxImpl for TililixTabBar {}
}

use glib::prelude::*;
use glib::subclass::types::ObjectSubclassIsExt;
use glib::Object;
use gtk4::prelude::*;

glib::wrapper! {
    /// A custom tab bar that syncs with an `adw::TabView`.
    ///
    /// Displays one button per tab page plus a "+" button. Handles
    /// tab switching, closing, hover-reveal close buttons, and DnD
    /// reorder/detach.
    pub struct TililixTabBar(ObjectSubclass<imp::TililixTabBar>)
        @extends gtk4::Box, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget, gtk4::Orientable;
}

impl TililixTabBar {
    /// Creates a new empty tab bar.
    pub fn new() -> Self {
        Object::builder().build()
    }

    /// Connects to a TabView and starts syncing, or disconnects.
    pub fn set_view(&self, view: Option<&libadwaita::TabView>) {
        let imp = self.imp();

        // Disconnect old signals.
        for (obj, id) in imp.view_signals.borrow_mut().drain(..) {
            obj.disconnect(id);
        }
        for (obj, id) in imp.page_signals.borrow_mut().drain(..) {
            obj.disconnect(id);
        }

        *imp.tab_view.borrow_mut() = view.cloned();

        let Some(tab_view) = view else {
            self.clear_tabs();
            return;
        };

        // Connect n-pages notify → rebuild.
        let weak = self.downgrade();
        let id = tab_view.connect_notify_local(Some("n-pages"), move |_tv, _| {
            if let Some(bar) = weak.upgrade() {
                bar.rebuild();
            }
        });
        let obj: glib::Object = tab_view.clone().upcast();
        imp.view_signals.borrow_mut().push((obj, id));

        // Connect selected-page notify → update selection.
        let weak = self.downgrade();
        let id = tab_view.connect_selected_page_notify(move |_tv| {
            if let Some(bar) = weak.upgrade() {
                bar.update_selection();
            }
        });
        let obj: glib::Object = tab_view.clone().upcast();
        imp.view_signals.borrow_mut().push((obj, id));

        self.rebuild();
    }

    /// Removes all tab button children, leaving only the "+" button.
    fn clear_tabs(&self) {
        let imp = self.imp();
        let mut child = self.first_child();
        while let Some(c) = child {
            let next = c.next_sibling();
            if c != *imp.plus_button.upcast_ref::<gtk4::Widget>() {
                c.unparent();
            }
            child = next;
        }
    }

    /// Rebuilds all tab buttons from the TabView's current pages.
    ///
    /// Disconnects stale per-page signal handlers, clears existing tab
    /// buttons, then recreates one tab `Box` per page in order, marking
    /// the active page and auto-hiding the sole tab when there is only
    /// one session. The "+" button is kept last.
    fn rebuild(&self) {
        let imp = self.imp();

        // Disconnect old per-page signals.
        for (obj, id) in imp.page_signals.borrow_mut().drain(..) {
            obj.disconnect(id);
        }

        // Remove all tab children (keep "+").
        self.clear_tabs();

        // Get the TabView.
        let tab_view = match *imp.tab_view.borrow() {
            Some(ref tv) => tv.clone(),
            None => return,
        };

        let n = tab_view.n_pages();
        let selected = tab_view.selected_page();

        // Create a tab Box for each page.
        for i in 0..n {
            let page = tab_view.nth_page(i);
            let tab_box = self.create_tab_button(&tab_view, &page);

            // Single-session autohide.
            if n == 1 {
                tab_box.set_visible(false);
            }

            // Active tab.
            if selected.as_ref() == Some(&page) {
                tab_box.add_css_class("active");
            }

            // Insert before the "+" button.
            self.insert_child_after(&tab_box, self.last_non_plus_child().as_ref());
        }

        // Ensure "+" is last.
        if imp.plus_button.parent().is_some() {
            self.reorder_child_after(&imp.plus_button, self.last_non_plus_child().as_ref());
        } else {
            self.append(&imp.plus_button);
        }
    }

    /// Creates a single tab button `Box` for a `TabPage`.
    ///
    /// Wires click-to-switch and title synchronization; the title signal
    /// handler is tracked in `page_signals` so `rebuild()` can disconnect
    /// it later.
    fn create_tab_button(
        &self,
        tab_view: &libadwaita::TabView,
        page: &libadwaita::TabPage,
    ) -> gtk4::Box {
        let imp = self.imp();
        let tab_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        tab_box.add_css_class("tililix-tab");
        tab_box.set_focusable(true);

        // Label.
        let label = gtk4::Label::new(Some(&page.title()));
        label.set_ellipsize(pango::EllipsizeMode::End);
        label.set_max_width_chars(20);
        tab_box.append(&label);

        // Click to switch tab. The page is captured directly (rather than
        // its child widget) to avoid TabView::page()'s reverse lookup,
        // which returns a null pointer (and unsound behavior) if the
        // widget is ever no longer a child of the view.
        //
        // The gesture is attached to the label (not tab_box) so it doesn't
        // overlap with the close button's own click handler: GTK4 gesture
        // propagation doesn't stop an independent parent GestureClick from
        // firing when a child button is clicked, which previously caused
        // a background tab to switch-then-close on a single × click.
        let tv_weak = tab_view.downgrade();
        let page_weak = page.downgrade();
        let click = gtk4::GestureClick::new();
        click.set_button(1);
        click.connect_released(move |_, _, _, _| {
            if let Some(tv) = tv_weak.upgrade() {
                if let Some(p) = page_weak.upgrade() {
                    tv.set_selected_page(&p);
                }
            }
        });
        label.add_controller(click);

        // Title sync: page notify::title → update label.
        let label_weak = label.downgrade();
        let id = page.connect_notify_local(Some("title"), move |page, _| {
            if let Some(label) = label_weak.upgrade() {
                label.set_text(&page.title());
            }
        });
        let obj: glib::Object = page.clone().upcast();
        imp.page_signals.borrow_mut().push((obj, id));

        // Close button (visible on active, hover-reveal on inactive).
        let close_btn = gtk4::Button::from_icon_name("window-close-symbolic");
        close_btn.add_css_class("flat");
        close_btn.add_css_class("circular");
        close_btn.add_css_class("close");
        close_btn.set_tooltip_text(Some("Close Tab"));
        tab_box.append(&close_btn);

        // Close button click.
        let tv_weak = tab_view.downgrade();
        let page_weak = page.downgrade();
        close_btn.connect_clicked(move |_| {
            if let Some(tv) = tv_weak.upgrade() {
                if let Some(p) = page_weak.upgrade() {
                    tv.close_page(&p);
                }
            }
        });

        // Initial visibility: hidden unless this is the active tab.
        let selected = tab_view.selected_page();
        let is_active = selected.as_ref() == Some(page);
        close_btn.set_visible(is_active);

        // Hover-reveal for close button on inactive tabs.
        let motion = gtk4::EventControllerMotion::new();
        let close_weak = close_btn.downgrade();
        let hide_timeout: std::rc::Rc<std::cell::Cell<Option<glib::SourceId>>> =
            std::rc::Rc::new(std::cell::Cell::new(None));

        let ht = hide_timeout.clone();
        let cw = close_weak.clone();
        motion.connect_enter(move |_, _, _| {
            if let Some(id) = ht.take() {
                id.remove();
            }
            if let Some(btn) = cw.upgrade() {
                btn.set_visible(true);
            }
        });

        let ht = hide_timeout.clone();
        let cw = close_weak.clone();
        let tv_weak_hover = tab_view.downgrade();
        let page_weak_hover = page.downgrade();
        motion.connect_leave(move |_| {
            let cw2 = cw.clone();
            let tv_w = tv_weak_hover.clone();
            let pw = page_weak_hover.clone();
            let ht_inner = ht.clone();
            let id =
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    ht_inner.set(None);
                    // Don't hide if this is the active tab.
                    if let Some(tv) = tv_w.upgrade() {
                        if let Some(p) = pw.upgrade() {
                            if tv.selected_page().as_ref() == Some(&p) {
                                return;
                            }
                        }
                    }
                    if let Some(btn) = cw2.upgrade() {
                        btn.set_visible(false);
                    }
                });
            ht.set(Some(id));
        });

        tab_box.add_controller(motion);

        // Middle-click closes the tab.
        let middle_click = gtk4::GestureClick::new();
        middle_click.set_button(2);
        let tv_weak_mid = tab_view.downgrade();
        let page_weak_mid = page.downgrade();
        middle_click.connect_released(move |_, _, _, _| {
            if let Some(tv) = tv_weak_mid.upgrade() {
                if let Some(p) = page_weak_mid.upgrade() {
                    tv.close_page(&p);
                }
            }
        });
        tab_box.add_controller(middle_click);

        // Keyboard activation: Enter/Space switches, Delete closes.
        let key_ctrl = gtk4::EventControllerKey::new();
        let tv_weak_key = tab_view.downgrade();
        let page_weak_key = page.downgrade();
        key_ctrl.connect_key_pressed(move |_, keyval, _, _| match keyval {
            gdk4::Key::Return | gdk4::Key::KP_Enter | gdk4::Key::space => {
                if let Some(tv) = tv_weak_key.upgrade() {
                    if let Some(p) = page_weak_key.upgrade() {
                        tv.set_selected_page(&p);
                    }
                }
                glib::Propagation::Stop
            }
            gdk4::Key::Delete => {
                if let Some(tv) = tv_weak_key.upgrade() {
                    if let Some(p) = page_weak_key.upgrade() {
                        tv.close_page(&p);
                    }
                }
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        tab_box.add_controller(key_ctrl);

        tab_box
    }

    /// Returns the last child that is not the "+" button, or `None`.
    fn last_non_plus_child(&self) -> Option<gtk4::Widget> {
        let imp = self.imp();
        let mut last = None;
        let mut child = self.first_child();
        while let Some(c) = child {
            if c != *imp.plus_button.upcast_ref::<gtk4::Widget>() {
                last = Some(c.clone());
            }
            child = c.next_sibling();
        }
        last
    }

    /// Updates the `.active` CSS class on tab buttons without rebuilding.
    fn update_selection(&self) {
        let imp = self.imp();
        let tab_view = match *imp.tab_view.borrow() {
            Some(ref tv) => tv.clone(),
            None => return,
        };
        let selected = tab_view.selected_page();

        let mut child = self.first_child();
        let mut page_idx: i32 = 0;
        while let Some(c) = child {
            let next = c.next_sibling();
            if c == *imp.plus_button.upcast_ref::<gtk4::Widget>() {
                child = next;
                continue;
            }
            if c.has_css_class("tililix-tab") {
                let page = tab_view.nth_page(page_idx);
                let is_active = selected.as_ref() == Some(&page);
                if is_active {
                    c.add_css_class("active");
                } else {
                    c.remove_css_class("active");
                }
                // Toggle close button visibility.
                if let Some(close_btn) = Self::find_close_button(&c) {
                    close_btn.set_visible(is_active);
                }
                page_idx += 1;
            }
            child = next;
        }
    }

    /// Finds the close button inside a tab Box.
    fn find_close_button(tab_box: &gtk4::Widget) -> Option<gtk4::Button> {
        let mut child = tab_box.first_child();
        while let Some(c) = child {
            if let Some(btn) = c.downcast_ref::<gtk4::Button>() {
                if btn.has_css_class("close") {
                    return Some(btn.clone());
                }
            }
            child = c.next_sibling();
        }
        None
    }
}

impl Default for TililixTabBar {
    fn default() -> Self {
        Self::new()
    }
}
