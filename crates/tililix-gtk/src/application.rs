//! Tililix GApplication subclass.
//!
//! Wraps [`libadwaita::Application`] to provide the main application
//! lifecycle: activation, window creation, and single-instance management.

mod imp {
    use glib::subclass::prelude::*;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;
    use libadwaita::subclass::prelude::*;

    /// Inner implementation for [`super::Application`].
    #[derive(Default)]
    pub struct Application;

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

            // Force dark color scheme — terminal emulators are dark by default.
            let style_manager = libadwaita::StyleManager::for_display(&display);
            style_manager.set_color_scheme(libadwaita::ColorScheme::ForceDark);
            log::info!(
                "dark mode forced: dark={}",
                style_manager.is_dark()
            );

            // Set CSS so the window background matches the terminal's
            // Catppuccin Mocha base color, eliminating visible padding
            // gaps when the cell grid doesn't perfectly fill the window.
            let css = gtk4::CssProvider::new();
            css.load_from_string("window { background-color: #1e1e2e; }");
            gtk4::style_context_add_provider_for_display(
                &display,
                &css,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );

            // Focused-pane outline CSS.
            let pane_css = gtk4::CssProvider::new();
            pane_css.load_from_string(
                ".focused-pane { outline: 2px solid alpha(@accent_color, 0.7); outline-offset: -2px; }"
            );
            gtk4::style_context_add_provider_for_display(
                &display,
                &pane_css,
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
}

impl Default for Application {
    fn default() -> Self {
        Self::new()
    }
}
