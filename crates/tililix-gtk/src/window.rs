//! Main application window for Tililix.
//!
//! Hosts an [`adw::TabView`] for multi-session support, wrapped in an
//! [`adw::TabOverview`] that provides a full-screen thumbnail grid as the
//! session switcher. An [`adw::TabButton`] in the header bar shows the
//! session count and opens the overview.

mod imp {
    use std::cell::Cell;

    use glib::subclass::prelude::*;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;
    use libadwaita as adw;
    use libadwaita::prelude::*;
    use libadwaita::subclass::prelude::*;

    /// Inner implementation for [`super::Window`].
    pub struct Window {
        /// The tab view holding session pages.
        pub(super) tab_view: adw::TabView,
        /// Monotonically increasing session counter for unique titles.
        pub(super) next_session_number: Cell<u32>,
    }

    impl Default for Window {
        fn default() -> Self {
            Self {
                tab_view: adw::TabView::new(),
                next_session_number: Cell::new(0),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Window {
        const NAME: &'static str = "TililixWindow";
        type Type = super::Window;
        type ParentType = adw::ApplicationWindow;
    }

    impl ObjectImpl for Window {
        fn constructed(&self) {
            self.parent_constructed();

            let window = self.obj();
            window.set_default_size(800, 600);
            window.set_title(Some("Tililix"));

            let tab_view = &self.tab_view;

            // --- Header bar with tab button ---
            let tab_button = adw::TabButton::new();
            tab_button.set_view(Some(tab_view));
            tab_button.set_action_name(Some("overview.open"));

            let header_bar = adw::HeaderBar::new();
            header_bar.pack_start(&tab_button);

            // --- Toolbar view: header bar + tab view content ---
            let toolbar_view = adw::ToolbarView::new();
            toolbar_view.add_top_bar(&header_bar);
            toolbar_view.set_content(Some(tab_view));

            // --- Tab overview: wraps everything, provides thumbnail grid ---
            let tab_overview = adw::TabOverview::new();
            tab_overview.set_view(Some(tab_view));
            tab_overview.set_child(Some(&toolbar_view));
            tab_overview.set_enable_new_tab(true);
            tab_overview.set_enable_search(true);

            window.set_content(Some(&tab_overview));

            // --- Signal: create-tab (from overview "+" button) ---
            let w = window.downgrade();
            tab_overview.connect_create_tab(move |_overview| {
                let window = w.upgrade().expect("window should exist during create-tab");
                window.create_session()
            });

            // --- Signal: close-page (confirm closure, handle last tab) ---
            let w = window.downgrade();
            tab_view.connect_close_page(move |tab_view, page| {
                tab_view.close_page_finish(page, true);

                if tab_view.n_pages() == 0 {
                    if let Some(window) = w.upgrade() {
                        window.close();
                    }
                }

                glib::Propagation::Stop
            });

            // --- Signal: create-window (tab tear-off to new window) ---
            tab_view.connect_create_window(move |_tab_view| {
                let app = gio::Application::default()
                    .and_then(|a| a.downcast::<crate::application::Application>().ok());
                let app = match app {
                    Some(a) => a,
                    None => return None,
                };
                let new_window = super::Window::new(&app);
                new_window.present();
                Some(new_window.tab_view().clone())
            });

            // --- Window action group ---
            let win_actions = gio::SimpleActionGroup::new();

            let action_overview = gio::SimpleAction::new("toggle-overview", None);
            let overview_ref = tab_overview.downgrade();
            action_overview.connect_activate(move |_, _| {
                if let Some(ov) = overview_ref.upgrade() {
                    ov.set_open(!ov.is_open());
                }
            });
            win_actions.add_action(&action_overview);

            let action_new_session = gio::SimpleAction::new("new-session", None);
            let w = window.downgrade();
            action_new_session.connect_activate(move |_, _| {
                if let Some(window) = w.upgrade() {
                    window.create_session();
                }
            });
            win_actions.add_action(&action_new_session);

            let action_close_session = gio::SimpleAction::new("close-session", None);
            let tv = tab_view.downgrade();
            action_close_session.connect_activate(move |_, _| {
                if let Some(tv) = tv.upgrade() {
                    if let Some(page) = tv.selected_page() {
                        tv.close_page(&page);
                    }
                }
            });
            win_actions.add_action(&action_close_session);

            window.insert_action_group("win", Some(&win_actions));

            // --- Create the initial session ---
            window.create_session();
        }
    }

    impl WidgetImpl for Window {}
    impl WindowImpl for Window {}
    impl ApplicationWindowImpl for Window {}
    impl AdwApplicationWindowImpl for Window {}
}

use glib::subclass::types::ObjectSubclassIsExt;
use glib::Object;
use libadwaita as adw;

glib::wrapper! {
    /// The main Tililix application window.
    ///
    /// Hosts an [`adw::TabView`] for multi-session support with a thumbnail
    /// overview accessible via the header bar badge or F12.
    pub struct Window(ObjectSubclass<imp::Window>)
        @extends adw::ApplicationWindow, gtk4::ApplicationWindow,
                 gtk4::Window, gtk4::Widget,
        @implements gio::ActionMap, gio::ActionGroup;
}

impl Window {
    /// Creates a new main window attached to the given application.
    pub fn new(app: &crate::application::Application) -> Self {
        Object::builder().property("application", app).build()
    }

    /// Returns a reference to the window's tab view.
    pub fn tab_view(&self) -> &adw::TabView {
        &self.imp().tab_view
    }

    /// Creates a new session (tab page with a SessionWidget).
    ///
    /// Returns the new [`adw::TabPage`]. The session is selected and focused.
    pub fn create_session(&self) -> adw::TabPage {
        let imp = self.imp();
        let n = imp.next_session_number.get() + 1;
        imp.next_session_number.set(n);

        let session = crate::session::SessionWidget::new();
        let page = imp.tab_view.append(&session);
        page.set_title(&format!("Session {n}"));
        imp.tab_view.set_selected_page(&page);

        page
    }
}
