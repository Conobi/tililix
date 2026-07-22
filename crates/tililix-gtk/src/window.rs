//! Main application window for Tililix.
//!
//! Hosts an [`adw::TabView`] for multi-session support, wrapped in an
//! [`adw::TabOverview`] that provides a full-screen thumbnail grid as the
//! session switcher. A single [`adw::HeaderBar`] holds split buttons,
//! an inline [`adw::TabBar`], overview and menu buttons, and CSD controls.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};

/// Globally unique session counter for cross-window DnD identification.
pub(crate) static NEXT_SESSION_NUMBER: AtomicU32 = AtomicU32::new(1);

thread_local! {
    /// When true, Window::constructed() skips create_session().
    /// Set by new_empty(), cleared immediately after construction.
    static SKIP_INITIAL_SESSION: Cell<bool> = const { Cell::new(false) };
}

mod imp {
    use std::cell::RefCell;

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
        /// Signal handler tracking the active session's focused-title-changed.
        pub(super) title_signal: RefCell<Option<(glib::Object, glib::SignalHandlerId)>>,
        /// Split-horizontal toolbar button (sensitivity tracks maximize state).
        pub(super) split_h_btn: RefCell<Option<gtk4::Button>>,
        /// Split-vertical toolbar button (sensitivity tracks maximize state).
        pub(super) split_v_btn: RefCell<Option<gtk4::Button>>,
        /// The TabBar widget (visible with 2+ sessions).
        pub(super) tab_bar: RefCell<Option<adw::TabBar>>,
        /// The title label (visible with 1 session).
        pub(super) title_label: RefCell<Option<gtk4::Label>>,
        /// Standalone new-session button (visible only with 1 session).
        pub(super) new_tab_solo: RefCell<Option<gtk4::Button>>,
    }

    impl Default for Window {
        fn default() -> Self {
            Self {
                tab_view: adw::TabView::new(),
                title_signal: RefCell::new(None),
                split_h_btn: RefCell::new(None),
                split_v_btn: RefCell::new(None),
                tab_bar: RefCell::new(None),
                title_label: RefCell::new(None),
                new_tab_solo: RefCell::new(None),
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

            // === Custom header bar: Box inside WindowHandle for full layout control ===
            let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            bar.add_css_class("toolbar");
            bar.set_margin_start(6);
            bar.set_margin_end(6);

            // -- Left: split buttons + new-session button --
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

            // "+" for single-session mode (hidden when tabs appear).
            let new_tab_solo = gtk4::Button::with_label("+");
            new_tab_solo.set_tooltip_text(Some("New Session"));
            new_tab_solo.add_css_class("flat");

            let w = window.downgrade();
            new_tab_solo.connect_clicked(move |_| {
                if let Some(window) = w.upgrade() {
                    window.create_session();
                }
            });

            bar.append(&split_v_btn);
            bar.append(&split_h_btn);
            bar.append(&new_tab_solo);

            // -- Center: TabBar (with inline "+") OR title label --
            let tab_bar = adw::TabBar::new();
            tab_bar.set_view(Some(tab_view));
            tab_bar.set_autohide(false);
            tab_bar.set_expand_tabs(false);

            let new_tab_inline = gtk4::Button::with_label("+");
            new_tab_inline.set_tooltip_text(Some("New Session"));
            new_tab_inline.add_css_class("flat");

            let w = window.downgrade();
            new_tab_inline.connect_clicked(move |_| {
                if let Some(window) = w.upgrade() {
                    window.create_session();
                }
            });
            tab_bar.set_end_action_widget(Some(&new_tab_inline));

            let title_label = gtk4::Label::new(Some("Tililix"));
            title_label.set_ellipsize(pango::EllipsizeMode::End);
            title_label.add_css_class("title");
            title_label.set_margin_start(6);

            // Tabs hidden initially (1 session).
            tab_bar.set_visible(false);

            bar.append(&tab_bar);
            bar.append(&title_label);

            // -- Spacer pushes right-side buttons to the end --
            let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            spacer.set_hexpand(true);
            bar.append(&spacer);

            // -- Right: overview, menu, CSD --
            let overview_btn = gtk4::Button::from_icon_name("view-grid-symbolic");
            overview_btn.set_tooltip_text(Some("Session Overview"));
            overview_btn.add_css_class("flat");
            overview_btn.set_action_name(Some("win.toggle-overview"));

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

            let window_controls = gtk4::WindowControls::new(gtk4::PackType::End);

            bar.append(&overview_btn);
            bar.append(&menu_button);
            bar.append(&window_controls);

            // Wrap in WindowHandle for window dragging.
            let handle = gtk4::WindowHandle::new();
            handle.set_child(Some(&bar));

            // Store references.
            *self.tab_bar.borrow_mut() = Some(tab_bar);
            *self.title_label.borrow_mut() = Some(title_label);
            *self.new_tab_solo.borrow_mut() = Some(new_tab_solo);
            *self.split_h_btn.borrow_mut() = Some(split_h_btn);
            *self.split_v_btn.borrow_mut() = Some(split_v_btn);

            // === Toolbar view: custom header + content ===
            let toolbar_view = adw::ToolbarView::new();
            toolbar_view.add_top_bar(&handle);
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

            // --- Signal: page count changes → swap title/TabBar ---
            let w = window.downgrade();
            tab_view.connect_notify_local(Some("n-pages"), move |_tv, _| {
                if let Some(window) = w.upgrade() {
                    window.update_header_content();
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

            // --- Create the initial session (skipped for new_empty) ---
            if !super::SKIP_INITIAL_SESSION.get() {
                window.create_session();
            }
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
    /// overview accessible via the header bar or F12.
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

    /// Creates a new window without an initial session.
    ///
    /// Used by tab DnD detach-to-new-window to avoid spawning and
    /// immediately killing a shell process.
    pub fn new_empty(app: &crate::application::Application) -> Self {
        SKIP_INITIAL_SESSION.set(true);
        let window: Self = Object::builder().property("application", app).build();
        SKIP_INITIAL_SESSION.set(false);
        window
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
        let n = NEXT_SESSION_NUMBER.fetch_add(1, Ordering::Relaxed);

        let session = crate::session::SessionWidget::new();
        session.set_session_number(n);

        let page = imp.tab_view.append(&session);
        page.set_title(&format!("Session {n}"));
        imp.tab_view.set_selected_page(&page);

        self.wire_active_session_title();
        self.update_split_sensitivity();

        page
    }

    /// Toggles between title label (1 session) and TabBar (2+ sessions).
    fn update_header_content(&self) {
        let imp = self.imp();
        let multi = imp.tab_view.n_pages() >= 2;

        if let Some(ref tab_bar) = *imp.tab_bar.borrow() {
            tab_bar.set_visible(multi);
        }
        if let Some(ref label) = *imp.title_label.borrow() {
            label.set_visible(!multi);
        }
        if let Some(ref btn) = *imp.new_tab_solo.borrow() {
            btn.set_visible(!multi);
        }
    }

    /// Wires the active session's `focused-title-changed` signal to the tab page title.
    ///
    /// Disconnects from the previously active session, connects to the newly
    /// selected one, and immediately sets the current title on the tab page.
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

        // Connect to focused-title-changed → update tab page title + title label.
        let page_weak = page.downgrade();
        let fallback_clone = fallback.clone();
        let label_weak = imp.title_label.borrow().as_ref().map(|l| l.downgrade());
        let handler_id = session.connect_local("focused-title-changed", false, move |values| {
            let title = values[1].get::<String>().unwrap_or_default();
            if let Some(page) = page_weak.upgrade() {
                if title.is_empty() {
                    page.set_title(&fallback_clone);
                } else {
                    page.set_title(&title);
                }
            }
            if let Some(Some(label)) = label_weak.as_ref().map(|w| w.upgrade()) {
                if title.is_empty() {
                    label.set_text("Tililix");
                } else {
                    label.set_text(&format!("Tililix: {title}"));
                }
            }
            None
        });

        let obj: glib::Object = session.clone().upcast();
        *imp.title_signal.borrow_mut() = Some((obj, handler_id));

        // Immediately set the current title.
        let title = session.focused_title();
        if title.is_empty() {
            page.set_title(&fallback);
        } else {
            page.set_title(&title);
        }
        if let Some(ref label) = *imp.title_label.borrow() {
            if title.is_empty() {
                label.set_text("Tililix");
            } else {
                label.set_text(&format!("Tililix: {title}"));
            }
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
