//! Tililix GApplication subclass.
//!
//! Wraps [`libadwaita::Application`] to provide the main application
//! lifecycle: activation, window creation, and single-instance management.

mod imp {
    use glib::subclass::prelude::*;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;
    use libadwaita::prelude::AdwDialogExt;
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
                 }}"
            ));
            gtk4::style_context_add_provider_for_display(
                &display,
                &pane_css,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );

            // Tab bar CSS.
            //
            // Sizing/radius and hover/active intensities are chosen to track
            // native AdwTabBar (`tabbar tab`) as closely as our plain-Box
            // layout allows: min-height 26-28px, border-radius 9px, and
            // background tints scaled off currentColor at roughly the same
            // 7%/10-16% ratios Adwaita uses for hover/selected. Unlike
            // AdwTabBar, our bar has no header-level background of its own
            // (see the `.toolbar` box above), so unselected tabs keep a
            // faint default tint to stay visually distinct — a deliberate
            // deviation from native (where unselected tabs are fully
            // transparent) to avoid the "no tab decorations" look.
            let tab_css = gtk4::CssProvider::new();
            let (default_bg, hover_bg, active_bg) = if dark {
                (
                    "rgba(255,255,255,0.03)",
                    "rgba(255,255,255,0.07)",
                    "rgba(255,255,255,0.12)",
                )
            } else {
                ("rgba(0,0,0,0.03)", "rgba(0,0,0,0.07)", "rgba(0,0,0,0.12)")
            };
            tab_css.load_from_string(&format!(
                ".tililix-tab {{ \
                     padding: 4px 10px; \
                     border-radius: 9px; \
                     margin: 2px 1px; \
                     min-height: 28px; \
                     background: {default_bg}; \
                     transition: background-color 150ms ease-in-out, \
                                 opacity 150ms ease-in-out; \
                 }} \
                 .tililix-tab:hover {{ background: {hover_bg}; }} \
                 .tililix-tab.active {{ background: {active_bg}; }} \
                 .tililix-tab.tab-entering {{ opacity: 0; }} \
                 .tililix-tab.tab-leaving {{ opacity: 0; pointer-events: none; }} \
                 .tililix-tab.dragging {{ opacity: 0.3; }} \
                 .tililix-tab label {{ margin-end: 4px; color: {fg}; }} \
                 .tililix-tab .close {{ \
                     min-width: 24px; \
                     min-height: 24px; \
                     border-radius: 99px; \
                     padding: 2px; \
                     color: {fg}; \
                     opacity: 1; \
                     transition: opacity 150ms ease-in-out; \
                 }} \
                 .tililix-tab .close.close-hidden {{ \
                     opacity: 0; \
                     pointer-events: none; \
                 }} \
                 .tililix-tab.drop-before {{ border-left: 2px solid @accent_color; }} \
                 .tililix-tab.drop-after {{ border-right: 2px solid @accent_color; }}"
            ));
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
