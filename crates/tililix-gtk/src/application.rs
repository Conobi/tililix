//! Tililix GApplication subclass.
//!
//! Wraps [`libadwaita::Application`] to provide the main application
//! lifecycle: activation, window creation, and single-instance management.

mod imp {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    use glib::subclass::prelude::*;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;
    use libadwaita::prelude::AdwDialogExt;
    use libadwaita::subclass::prelude::*;

    use tililix_core::{SessionId, WindowId};

    /// Inner implementation for [`super::Application`].
    ///
    /// Holds the single authoritative [`tililix_core::Workspace`] and the two
    /// id→widget registries that resolve model ids to live GTK widgets. The
    /// `workspace` is an `Option` because it is seeded lazily on the first
    /// `activate` (a fresh `Workspace` before then would be replaced and orphan
    /// every window on a re-activation).
    #[derive(Default)]
    pub struct Application {
        /// The single source of truth, seeded once by `build_initial_ui`.
        pub(super) workspace: RefCell<Option<Rc<RefCell<tililix_core::Workspace>>>>,
        /// Registry resolving a `SessionId` to its live session tab widget.
        pub(super) session_widgets: RefCell<HashMap<SessionId, crate::session::SessionWidget>>,
        /// Registry resolving a `WindowId` to its live window widget.
        pub(super) windows_by_id: RefCell<HashMap<WindowId, crate::window::Window>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Application {
        const NAME: &'static str = "TililixApplication";
        type Type = super::Application;
        type ParentType = libadwaita::Application;
    }

    impl ObjectImpl for Application {}

    impl ApplicationImpl for Application {
        fn startup(&self) {
            self.parent_startup();

            let display = gdk4::Display::default().expect("display should exist");

            // Make bundled symbolic icons discoverable by name. GTK looks
            // for `<path>/scalable/actions/<name>.svg`, and recolors any
            // `-symbolic` icon to the current foreground color.
            gtk4::IconTheme::for_display(&display)
                .add_resource_path("/dev/tililix/Tililix/icons");

            // Set color scheme based on the terminal background's luminance.
            let (bg_r, bg_g, bg_b) = crate::renderer::default_background();
            let dark = crate::renderer::is_dark_background(bg_r, bg_g, bg_b);
            let style_manager = libadwaita::StyleManager::for_display(&display);
            style_manager.set_color_scheme(if dark {
                libadwaita::ColorScheme::ForceDark
            } else {
                libadwaita::ColorScheme::ForceLight
            });
            log::info!(
                "color scheme: dark={dark} (luminance={:.4})",
                crate::renderer::relative_luminance(bg_r, bg_g, bg_b)
            );

            // Style the window and header bar to match the terminal's
            // background color, with proper foreground contrast derived
            // from WCAG luminance.
            // Single window background with alpha — the only source of the
            // terminal background color. All chrome (headerbar, pane headers)
            // inherits it by having no background of their own.
            let css = gtk4::CssProvider::new();
            let alpha = crate::renderer::default_background_alpha();
            let window_bg = format!(
                "rgba({},{},{},{alpha})",
                (bg_r * 255.0) as u8,
                (bg_g * 255.0) as u8,
                (bg_b * 255.0) as u8,
            );
            let fg = if dark { "white" } else { "black" };
            let bg_css = format!(
                "window, window:backdrop {{ \
                     background-color: {window_bg}; \
                     --headerbar-backdrop-color: transparent; \
                 }} \
                 headerbar, headerbar:backdrop {{ background: none; color: {fg}; }} \
                 headerbar button {{ color: {fg}; }} \
                 headerbar .title {{ color: {fg}; }}",
            );
            css.load_from_string(&bg_css);
            gtk4::style_context_add_provider_for_display(
                &display,
                &css,
                gtk4::STYLE_PROVIDER_PRIORITY_USER,
            );

            // Pane chrome CSS — no backgrounds, inherit from window.
            let pane_css = gtk4::CssProvider::new();
            let separator_color = if dark {
                format!(
                    "rgba({},{},{},0.3)",
                    ((bg_r * 255.0) as u8).saturating_add(80),
                    ((bg_g * 255.0) as u8).saturating_add(80),
                    ((bg_b * 255.0) as u8).saturating_add(80),
                )
            } else {
                format!(
                    "rgba({},{},{},0.3)",
                    ((bg_r * 255.0) as u8).saturating_sub(80),
                    ((bg_g * 255.0) as u8).saturating_sub(80),
                    ((bg_b * 255.0) as u8).saturating_sub(80),
                )
            };
            pane_css.load_from_string(&format!(
                "paned > separator {{ \
                     background-color: {separator_color}; \
                     min-width: 2px; \
                     min-height: 2px; \
                 }} \
                 .pane-header {{ \
                     background-color: rgba(255,255,255,0.06); \
                     color: {fg}; \
                     padding: 4px 8px; \
                     font-size: 0.9em; \
                     min-height: 26px; \
                 }} \
                 .pane-header button {{ \
                     min-width: 20px; \
                     min-height: 20px; \
                     padding: 2px; \
                     color: {fg}; \
                     -gtk-icon-size: 14px; \
                 }}"
            ));
            gtk4::style_context_add_provider_for_display(
                &display,
                &pane_css,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );

            // Per-tab color CSS — subtle background tints applied via
            // runtime widget tree walking (see tab_bar module). Each
            // `tab-color-N` class maps to a palette color.
            //
            // The tint is painted as a `background-image` rather than a
            // `background-color`: libadwaita expresses tab selection and
            // hover as `background-color` on `tabbar tab`, and this provider
            // outranks the theme. A background-image composites *over* that
            // color, so the translucent tint layers on top of Adwaita's
            // state feedback instead of erasing it.
            let tab_css = gtk4::CssProvider::new();
            let colors: &[&str] = if dark {
                &[
                    "rgba(255,120,120,0.12)", // 0: red
                    "rgba(120,180,255,0.12)", // 1: blue
                    "rgba(120,230,160,0.12)", // 2: green
                    "rgba(255,200,100,0.12)", // 3: orange
                    "rgba(200,150,255,0.12)", // 4: purple
                    "rgba(255,160,200,0.12)", // 5: pink
                    "rgba(100,220,220,0.12)", // 6: cyan
                    "rgba(220,220,100,0.12)", // 7: yellow
                ]
            } else {
                &[
                    "rgba(220,60,60,0.10)",   // 0: red
                    "rgba(60,120,220,0.10)",  // 1: blue
                    "rgba(40,160,80,0.10)",   // 2: green
                    "rgba(200,140,40,0.10)",  // 3: orange
                    "rgba(140,80,220,0.10)",  // 4: purple
                    "rgba(220,100,160,0.10)", // 5: pink
                    "rgba(40,170,170,0.10)",  // 6: cyan
                    "rgba(170,170,40,0.10)",  // 7: yellow
                ]
            };
            let mut rules = String::new();
            for (i, color) in colors.iter().enumerate() {
                rules.push_str(&format!(
                    "tabbar tab.tab-color-{i} {{ \
                         background-image: linear-gradient({color}, {color}); \
                     }} "
                ));
            }
            tab_css.load_from_string(&rules);
            gtk4::style_context_add_provider_for_display(
                &display,
                &tab_css,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );

            // Keyboard accelerators
            let app = self.obj();

            // Pane split/close/resize
            app.set_accels_for_action("session.add-right", &["<Ctrl><Alt>r"]);
            app.set_accels_for_action("session.add-down", &["<Ctrl><Alt>d"]);
            app.set_accels_for_action("session.add-auto", &["<Ctrl><Alt>a"]);
            app.set_accels_for_action("terminal.close", &["<Ctrl><Shift>w"]);

            // Pane focus navigation (directional only)
            app.set_accels_for_action("session.focus-up", &["<Alt>Up"]);
            app.set_accels_for_action("session.focus-down", &["<Alt>Down"]);
            app.set_accels_for_action("session.focus-left", &["<Alt>Left"]);
            app.set_accels_for_action("session.focus-right", &["<Alt>Right"]);

            // Pane resize
            app.set_accels_for_action("session.resize-terminal-up", &["<Shift><Alt>Up"]);
            app.set_accels_for_action("session.resize-terminal-down", &["<Shift><Alt>Down"]);
            app.set_accels_for_action("session.resize-terminal-left", &["<Shift><Alt>Left"]);
            app.set_accels_for_action("session.resize-terminal-right", &["<Shift><Alt>Right"]);

            // Session management
            app.set_accels_for_action("win.new-session", &["<Ctrl><Shift>t"]);
            app.set_accels_for_action("win.close-session", &["<Ctrl><Shift>q"]);
            app.set_accels_for_action("win.toggle-overview", &["F12"]);

            // App-level menu actions
            let action_new_window = gio::SimpleAction::new("new-window", None);
            let app_weak = app.downgrade();
            action_new_window.connect_activate(move |_, _| {
                if let Some(app) = app_weak.upgrade() {
                    let window = crate::window::Window::new(
                        app.downcast_ref::<crate::application::Application>()
                            .expect("app is Application"),
                    );
                    window.present();
                }
            });
            app.add_action(&action_new_window);

            let action_prefs = gio::SimpleAction::new("preferences", None);
            action_prefs.set_enabled(false);
            app.add_action(&action_prefs);

            let action_shortcuts = gio::SimpleAction::new("shortcuts", None);
            action_shortcuts.connect_activate(move |_, _| {
                log::info!("keyboard shortcuts action (not yet implemented)");
            });
            app.add_action(&action_shortcuts);

            let action_about = gio::SimpleAction::new("about", None);
            let app_weak = app.downgrade();
            action_about.connect_activate(move |_, _| {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let about = libadwaita::AboutDialog::builder()
                    .application_name("Tililix")
                    .developer_name("Tililix Contributors")
                    .version("0.1.0")
                    .comments("A tiling terminal emulator for Linux")
                    .license_type(gtk4::License::MitX11)
                    .build();
                about.present(app.active_window().as_ref());
            });
            app.add_action(&action_about);
        }

        fn activate(&self) {
            self.parent_activate();

            let app = self.obj();
            let window = crate::window::Window::new(&app);
            window.present();
        }
    }

    impl GtkApplicationImpl for Application {}
    impl AdwApplicationImpl for Application {}
}

use glib::subclass::types::ObjectSubclassIsExt;
use glib::Object;

glib::wrapper! {
    /// The main Tililix application.
    ///
    /// Subclasses [`libadwaita::Application`] to manage the application
    /// lifecycle. On activation, creates and presents the main window.
    pub struct Application(ObjectSubclass<imp::Application>)
        @extends libadwaita::Application, gtk4::Application, gio::Application,
        @implements gio::ActionMap, gio::ActionGroup;
}

impl Application {
    /// Creates a new Tililix application instance.
    ///
    /// Uses the app ID `dev.tililix.Tililix` with default (single-instance)
    /// flags.
    pub fn new() -> Self {
        Object::builder()
            .property("application-id", "dev.tililix.Tililix")
            .property("flags", gio::ApplicationFlags::FLAGS_NONE)
            .build()
    }

    /// Returns the shared workspace model.
    ///
    /// Clones the `Rc` handle out of the cell so no `RefCell` borrow of the
    /// registry outlives the call. Panics if invoked before `build_initial_ui`
    /// seeds the workspace — an unreachable ordering, since every gesture runs
    /// after the first `activate`.
    #[allow(dead_code)] // used by the reconciler and gesture routing.
    pub(crate) fn workspace(&self) -> std::rc::Rc<std::cell::RefCell<tililix_core::Workspace>> {
        self.imp()
            .workspace
            .borrow()
            .clone()
            .expect("workspace is seeded by build_initial_ui before any op")
    }

    /// Registers a session tab widget under its `SessionId`.
    #[allow(dead_code)] // used by the session builders.
    pub(crate) fn register_session(
        &self,
        id: tililix_core::SessionId,
        widget: &crate::session::SessionWidget,
    ) {
        self.imp()
            .session_widgets
            .borrow_mut()
            .insert(id, widget.clone());
    }

    /// Drops a session tab widget from the registry.
    #[allow(dead_code)] // used by session removal.
    pub(crate) fn unregister_session(&self, id: tililix_core::SessionId) {
        self.imp().session_widgets.borrow_mut().remove(&id);
    }

    /// Resolves a `SessionId` to a clone of its live session widget, if any.
    #[allow(dead_code)] // used by the reconcile helpers.
    pub(crate) fn session_widget(
        &self,
        id: tililix_core::SessionId,
    ) -> Option<crate::session::SessionWidget> {
        self.imp().session_widgets.borrow().get(&id).cloned()
    }

    /// Registers a window widget under its `WindowId`.
    #[allow(dead_code)] // used by the create-window path.
    pub(crate) fn register_window(
        &self,
        id: tililix_core::WindowId,
        widget: &crate::window::Window,
    ) {
        self.imp()
            .windows_by_id
            .borrow_mut()
            .insert(id, widget.clone());
    }

    /// Drops a window widget from the registry.
    #[allow(dead_code)] // used by window removal.
    pub(crate) fn unregister_window(&self, id: tililix_core::WindowId) {
        self.imp().windows_by_id.borrow_mut().remove(&id);
    }

    /// Resolves a `WindowId` to a clone of its live window widget, if any.
    #[allow(dead_code)] // used by the reconcile helpers.
    pub(crate) fn window_widget(
        &self,
        id: tililix_core::WindowId,
    ) -> Option<crate::window::Window> {
        self.imp().windows_by_id.borrow().get(&id).cloned()
    }
}

impl Default for Application {
    fn default() -> Self {
        Self::new()
    }
}
