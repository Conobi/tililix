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
    fn rebuild(&self) {
        // Placeholder — implemented in a follow-up change.
    }

    /// Updates the `.active` CSS class on tab buttons.
    fn update_selection(&self) {
        // Placeholder — implemented in a follow-up change.
    }
}

impl Default for TililixTabBar {
    fn default() -> Self {
        Self::new()
    }
}
