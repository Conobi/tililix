//! Main application window for Tililix.
//!
//! Subclasses [`libadwaita::ApplicationWindow`] to hold the terminal
//! widget tree. For now contains a single [`TerminalWidget`] in a
//! vertical `GtkBox`.

mod imp {
    use glib::subclass::prelude::*;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;
    use libadwaita::prelude::*;
    use libadwaita::subclass::prelude::*;

    /// Inner implementation for [`super::Window`].
    #[derive(Default)]
    pub struct Window;

    #[glib::object_subclass]
    impl ObjectSubclass for Window {
        const NAME: &'static str = "TililixWindow";
        type Type = super::Window;
        type ParentType = libadwaita::ApplicationWindow;
    }

    impl ObjectImpl for Window {
        fn constructed(&self) {
            self.parent_constructed();

            let window = self.obj();
            window.set_default_size(800, 600);
            window.set_title(Some("Tililix"));

            let container = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            let terminal = crate::terminal_widget::TerminalWidget::new();
            container.append(&terminal);
            window.set_content(Some(&container));
        }
    }

    impl WidgetImpl for Window {}
    impl WindowImpl for Window {}
    impl ApplicationWindowImpl for Window {}
    impl AdwApplicationWindowImpl for Window {}
}

use glib::Object;

glib::wrapper! {
    /// The main Tililix application window.
    ///
    /// An [`libadwaita::ApplicationWindow`] subclass that holds the
    /// terminal widget tree. Default size is 800x600.
    pub struct Window(ObjectSubclass<imp::Window>)
        @extends libadwaita::ApplicationWindow, gtk4::ApplicationWindow,
                 gtk4::Window, gtk4::Widget,
        @implements gio::ActionMap, gio::ActionGroup;
}

impl Window {
    /// Creates a new main window attached to the given application.
    pub fn new(app: &crate::application::Application) -> Self {
        Object::builder().property("application", app).build()
    }
}
