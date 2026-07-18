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

            // Set CSS so the window background matches the terminal's
            // Catppuccin Mocha base color, eliminating visible padding
            // gaps when the cell grid doesn't perfectly fill the window.
            let css = gtk4::CssProvider::new();
            css.load_from_string("window { background-color: #1e1e2e; }");
            gtk4::style_context_add_provider_for_display(
                &gdk4::Display::default().expect("display should exist"),
                &css,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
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
