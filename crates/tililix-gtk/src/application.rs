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
            let css = gtk4::CssProvider::new();
            let bg = format!(
                "rgb({},{},{})",
                (bg_r * 255.0) as u8,
                (bg_g * 255.0) as u8,
                (bg_b * 255.0) as u8,
            );
            let fg = if dark { "white" } else { "black" };
            let dimmed_bg = format!(
                "rgb({},{},{})",
                ((bg_r * 0.85) * 255.0) as u8,
                ((bg_g * 0.85) * 255.0) as u8,
                ((bg_b * 0.85) * 255.0) as u8,
            );
            let bg_css = format!(
                "window {{ background-color: {bg}; }} \
                 headerbar {{ background-color: {bg}; color: {fg}; }} \
                 headerbar button {{ color: {fg}; }} \
                 headerbar .title {{ color: {fg}; }} \
                 window.multi-pane {{ background-color: {dimmed_bg}; }} \
                 window.multi-pane headerbar {{ background-color: {dimmed_bg}; }}",
            );
            css.load_from_string(&bg_css);
            gtk4::style_context_add_provider_for_display(
                &display,
                &css,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );

            // Focused-pane outline + pane header CSS.
            let pane_css = gtk4::CssProvider::new();
            let header_bg = format!(
                "rgba({},{},{},0.85)",
                (bg_r * 255.0) as u8,
                (bg_g * 255.0) as u8,
                (bg_b * 255.0) as u8,
            );
            let focused_bg = format!(
                "rgba({},{},{},0.95)",
                ((bg_r * 255.0) as u8).saturating_add(20),
                ((bg_g * 255.0) as u8).saturating_add(20),
                ((bg_b * 255.0) as u8).saturating_add(20),
            );
            let separator_color = if dark {
                format!(
                    "rgb({},{},{})",
                    ((bg_r * 255.0) as u8).saturating_add(30),
                    ((bg_g * 255.0) as u8).saturating_add(30),
                    ((bg_b * 255.0) as u8).saturating_add(30),
                )
            } else {
                format!(
                    "rgb({},{},{})",
                    ((bg_r * 255.0) as u8).saturating_sub(40),
                    ((bg_g * 255.0) as u8).saturating_sub(40),
                    ((bg_b * 255.0) as u8).saturating_sub(40),
                )
            };
            pane_css.load_from_string(&format!(
                "paned > separator {{ \
                     background-color: {separator_color}; \
                     min-width: 2px; \
                     min-height: 2px; \
                 }} \
                 .pane-header {{ \
                     background-color: {header_bg}; \
                     color: {fg}; \
                     padding: 4px 8px; \
                     font-size: 0.9em; \
                     min-height: 26px; \
                 }} \
                 .pane-header.focused-header {{ \
                     background-color: {focused_bg}; \
                 }} \
                 .pane-header button {{ \
                     min-width: 20px; \
                     min-height: 20px; \
                     padding: 2px; \
                     color: {fg}; \
                 }}"
            ));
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
