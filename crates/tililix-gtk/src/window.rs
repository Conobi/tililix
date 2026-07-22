//! Main application window for Tililix.
//!
//! Hosts an [`adw::TabView`] for multi-session support, wrapped in an
//! [`adw::TabOverview`] that provides a full-screen thumbnail grid as the
//! session switcher. An [`adw::TabBar`] (Row 1) auto-hides with a single tab,
//! while an [`adw::HeaderBar`] (Row 2) holds CSD controls, split buttons,
//! the dynamic title label, and a hamburger menu.

mod imp {
    use std::cell::{Cell, RefCell};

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
        /// The toolbar title label (Row 2 center).
        pub(super) title_label: RefCell<Option<gtk4::Label>>,
        /// Signal handler tracking the active session's focused-title-changed.
        pub(super) title_signal: RefCell<Option<(glib::Object, glib::SignalHandlerId)>>,
        /// Split-horizontal toolbar button (sensitivity tracks maximize state).
        pub(super) split_h_btn: RefCell<Option<gtk4::Button>>,
        /// Split-vertical toolbar button (sensitivity tracks maximize state).
        pub(super) split_v_btn: RefCell<Option<gtk4::Button>>,
    }

    impl Default for Window {
        fn default() -> Self {
            Self {
                tab_view: adw::TabView::new(),
                next_session_number: Cell::new(0),
                title_label: RefCell::new(None),
                title_signal: RefCell::new(None),
                split_h_btn: RefCell::new(None),
                split_v_btn: RefCell::new(None),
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

            // === Row 1: TabBar (auto-hides with 1 tab) ===
            let tab_bar = adw::TabBar::new();
            tab_bar.set_view(Some(tab_view));
            tab_bar.set_autohide(true);

            // Start action widget: [+] button + vertical separator
            let new_tab_btn = gtk4::Button::from_icon_name("tab-new-symbolic");
            new_tab_btn.set_tooltip_text(Some("New Session"));
            new_tab_btn.add_css_class("flat");

            let w = window.downgrade();
            new_tab_btn.connect_clicked(move |_| {
                if let Some(window) = w.upgrade() {
                    window.create_session();
                }
            });

            let tab_bar_start_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            tab_bar_start_box.append(&new_tab_btn);
            tab_bar_start_box.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));
            tab_bar.set_start_action_widget(Some(&tab_bar_start_box));

            // === Row 2: HeaderBar (CSD controls) ===
            let header_bar = adw::HeaderBar::new();
            header_bar.set_show_title(true);

            // -- Start: split buttons --
            let split_v_btn = gtk4::Button::from_icon_name("object-flip-vertical-symbolic");
            split_v_btn.set_tooltip_text(Some("Split Vertically"));
            split_v_btn.add_css_class("flat");

            let split_h_btn = gtk4::Button::from_icon_name("object-flip-horizontal-symbolic");
            split_h_btn.set_tooltip_text(Some("Split Horizontally"));
            split_h_btn.add_css_class("flat");

            let tv_weak = tab_view.downgrade();
            split_v_btn.connect_clicked(move |_| {
                if let Some(tv) = tv_weak.upgrade() {
                    if let Some(page) = tv.selected_page() {
                        if let Some(session) =
                            page.child().downcast_ref::<crate::session::SessionWidget>()
                        {
                            session.split_focused(tililix_core::SplitDirection::Vertical);
                        }
                    }
                }
            });

            let tv_weak = tab_view.downgrade();
            split_h_btn.connect_clicked(move |_| {
                if let Some(tv) = tv_weak.upgrade() {
                    if let Some(page) = tv.selected_page() {
                        if let Some(session) =
                            page.child().downcast_ref::<crate::session::SessionWidget>()
                        {
                            session.split_focused(tililix_core::SplitDirection::Horizontal);
                        }
                    }
                }
            });

            header_bar.pack_start(&split_v_btn);
            header_bar.pack_start(&split_h_btn);

            // -- Center: dynamic title label --
            let title_label = gtk4::Label::new(Some("Tililix"));
            title_label.set_ellipsize(pango::EllipsizeMode::End);
            title_label.add_css_class("title");
            header_bar.set_title_widget(Some(&title_label));

            // -- End: hamburger menu --
            let menu = gio::Menu::new();

            let section1 = gio::Menu::new();
            section1.append(Some("New Session"), Some("win.new-session"));
            section1.append(Some("New Window"), Some("app.new-window"));
            menu.append_section(None, &section1);

            let section2 = gio::Menu::new();
            let prefs_item = gio::MenuItem::new(Some("Preferences"), Some("app.preferences"));
            section2.append_item(&prefs_item);
            section2.append(Some("Keyboard Shortcuts"), Some("app.shortcuts"));
            section2.append(Some("About Tililix"), Some("app.about"));
            menu.append_section(None, &section2);

            let menu_button = gtk4::MenuButton::new();
            menu_button.set_icon_name("open-menu-symbolic");
            menu_button.set_menu_model(Some(&menu));
            menu_button.set_tooltip_text(Some("Main Menu"));
            menu_button.add_css_class("flat");

            header_bar.pack_end(&menu_button);

            // Store references for later updates.
            *self.title_label.borrow_mut() = Some(title_label);
            *self.split_h_btn.borrow_mut() = Some(split_h_btn);
            *self.split_v_btn.borrow_mut() = Some(split_v_btn);

            // === Toolbar view: TabBar + HeaderBar + TabView content ===
            let toolbar_view = adw::ToolbarView::new();
            toolbar_view.add_top_bar(&tab_bar);
            toolbar_view.add_top_bar(&header_bar);
            toolbar_view.set_content(Some(tab_view));

            // === Tab overview: wraps everything, provides thumbnail grid ===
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

            // --- Signal: selected-page changes → rewire title + split sensitivity ---
            let w = window.downgrade();
            tab_view.connect_selected_page_notify(move |_tv| {
                if let Some(window) = w.upgrade() {
                    window.wire_active_session_title();
                    window.update_split_sensitivity();
                }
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

use glib::prelude::*;
use glib::subclass::types::ObjectSubclassIsExt;
use glib::Object;
use gtk4::prelude::*;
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
        session.set_session_number(n);

        let page = imp.tab_view.append(&session);
        page.set_title(&format!("Session {n}"));
        imp.tab_view.set_selected_page(&page);

        self.wire_active_session_title();
        self.update_split_sensitivity();

        page
    }

    /// Wires the active session's `focused-title-changed` signal to the title label.
    ///
    /// Disconnects from the previously active session, connects to the newly
    /// selected one, and immediately sets the current title on both the label
    /// and the tab page.
    fn wire_active_session_title(&self) {
        let imp = self.imp();

        // Disconnect old handler.
        if let Some((old_obj, old_id)) = imp.title_signal.borrow_mut().take() {
            old_obj.disconnect(old_id);
        }

        let Some(page) = imp.tab_view.selected_page() else {
            return;
        };
        let Some(session) = page
            .child()
            .downcast_ref::<crate::session::SessionWidget>()
            .cloned()
        else {
            return;
        };

        let fallback = format!("Session {}", session.session_number());

        // Connect to focused-title-changed.
        let label_weak = imp.title_label.borrow().as_ref().map(|l| l.downgrade());
        let page_weak = page.downgrade();
        let fallback_clone = fallback.clone();
        let handler_id = session.connect_local("focused-title-changed", false, move |values| {
            let title = values[1].get::<String>().unwrap_or_default();
            if let Some(Some(label)) = label_weak.as_ref().map(|w| w.upgrade()) {
                if title.is_empty() {
                    label.set_text("Tililix");
                } else {
                    label.set_text(&format!("Tililix: {title}"));
                }
            }
            if let Some(page) = page_weak.upgrade() {
                if title.is_empty() {
                    page.set_title(&fallback_clone);
                } else {
                    page.set_title(&title);
                }
            }
            None
        });

        let obj: glib::Object = session.clone().upcast();
        *imp.title_signal.borrow_mut() = Some((obj, handler_id));

        // Immediately set the current title.
        let title = session.focused_title();
        if let Some(ref label) = *imp.title_label.borrow() {
            if title.is_empty() {
                label.set_text("Tililix");
            } else {
                label.set_text(&format!("Tililix: {title}"));
            }
        }
        if title.is_empty() {
            page.set_title(&fallback);
        } else {
            page.set_title(&title);
        }
    }

    /// Updates the sensitivity of split buttons based on maximize state.
    ///
    /// When the active session has a maximized pane, splitting is blocked,
    /// so both split buttons are disabled to communicate that visually.
    pub(crate) fn update_split_sensitivity(&self) {
        let imp = self.imp();

        let sensitive = imp
            .tab_view
            .selected_page()
            .and_then(|page| {
                page.child()
                    .downcast_ref::<crate::session::SessionWidget>()
                    .cloned()
            })
            .is_none_or(|session| !session.is_maximized());

        if let Some(ref btn) = *imp.split_h_btn.borrow() {
            btn.set_sensitive(sensitive);
        }
        if let Some(ref btn) = *imp.split_v_btn.borrow() {
            btn.set_sensitive(sensitive);
        }
    }
}
