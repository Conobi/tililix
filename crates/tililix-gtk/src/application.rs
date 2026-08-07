//! Tililix GApplication subclass.
//!
//! Wraps [`libadwaita::Application`] to provide the main application
//! lifecycle: activation, window creation, and single-instance management.

mod imp {
    use std::cell::{Cell, RefCell};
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
        /// The current parsed configuration (hot-reloadable).
        pub(super) config: RefCell<tililix_core::Config>,
        /// File watcher for config hot-reload (None if watching failed).
        pub(super) config_watcher: RefCell<Option<crate::config_watcher::ConfigWatcher>>,
        /// The window CSS provider, stored for hot-reload color updates.
        pub(super) css_provider: RefCell<Option<gtk4::CssProvider>>,
        /// Origin guard for a close in flight: set to the `SessionId` whose page
        /// libadwaita's user tab-close is already removing (via
        /// `close_page_finish`), so the reconcile's session teardown does **not**
        /// `close_page` it a second time and loop. `None` for a model-originated
        /// removal (last pane closed, window emptied), where the reconcile owns
        /// closing the page.
        pub(super) closing_from_ui: Cell<Option<SessionId>>,
        /// Re-entrancy guard: set while a native tab transfer is being mirrored
        /// into the model, so the `page-attached` handler ignores the reconcile's
        /// own page moves.
        pub(super) syncing_native_transfer: Cell<bool>,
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
            gtk4::IconTheme::for_display(&display).add_resource_path("/dev/tililix/Tililix/icons");

            // Load initial config from file (missing file → defaults).
            let config_path = crate::config_watcher::config_path();
            let (initial_config, _) = crate::config_watcher::load_config_file(&config_path)
                .unwrap_or_else(|| (tililix_core::Config::default(), Vec::new()));

            // Set color scheme based on the terminal background's luminance.
            let (bg_r, bg_g, bg_b) = initial_config.colors.background.to_f64();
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
            let alpha = initial_config.colors.background_opacity;
            let window_bg = format!(
                "rgba({},{},{},{alpha})",
                (bg_r * 255.0) as u8,
                (bg_g * 255.0) as u8,
                (bg_b * 255.0) as u8,
            );
            let fg = if dark { "white" } else { "black" };
            let bg_css = format!(
                "@define-color headerbar_fg_color {fg}; \
                 @define-color headerbar_border_color {fg}; \
                 @define-color window_fg_color {fg}; \
                 window, window:backdrop {{ \
                     background-color: {window_bg}; \
                     --headerbar-backdrop-color: transparent; \
                     --headerbar-fg-color: {fg}; \
                     --headerbar-border-color: {fg}; \
                     --window-fg-color: {fg}; \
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

            // Store the window CSS provider for hot-reload updates.
            *self.css_provider.borrow_mut() = Some(css);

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
                 }} \
                 .terminal-scrollbar {{ \
                     opacity: 0.3; \
                 }} \
                 .terminal-scrollbar:hover {{ \
                     opacity: 0.7; \
                 }} \
                 .terminal-scrollbar range trough {{ \
                     min-width: 6px; \
                 }} \
                 .terminal-scrollbar range slider {{ \
                     min-width: 4px; \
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

            // Keyboard shortcuts are handled by the keybind resolver in the
            // terminal widget's key handler (see keybinds.rs). No
            // set_accels_for_action calls needed — the resolver dispatches
            // via activate_action directly.

            // App-level menu actions
            let app = self.obj();
            let action_new_window = gio::SimpleAction::new("new-window", None);
            let app_weak = app.downgrade();
            action_new_window.connect_activate(move |_, _| {
                if let Some(app) = app_weak.upgrade() {
                    // Borrow dropped at the semicolon, before `apply` re-enters GTK.
                    let summary = app
                        .workspace()
                        .borrow_mut()
                        .new_window()
                        .expect("new_window never refuses");
                    crate::reconcile::apply(&app, &summary);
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

            // Apply initial keybinding overrides from config.
            if !initial_config.keybindings.is_empty() {
                crate::keybinds::reload_keybinds(&initial_config.keybindings);
            }

            // Store initial config and start file watcher.
            *self.config.borrow_mut() = initial_config;
            *self.config_watcher.borrow_mut() = crate::config_watcher::ConfigWatcher::start();
        }

        fn activate(&self) {
            self.parent_activate();

            let app = self.obj();
            // `FLAGS_NONE` fires `activate` on every launch of this
            // single-instance app. Seed the `Workspace` exactly once (guarded on
            // the `Option` field); a later activation opens a new window rather
            // than re-seeding and orphaning every existing window.
            if self.workspace.borrow().is_none() {
                app.build_initial_ui();
            } else {
                let summary = app
                    .workspace()
                    .borrow_mut()
                    .new_window()
                    .expect("new_window never refuses");
                crate::reconcile::apply(&app, &summary);
            }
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
    /// Creates the application singleton.
    ///
    /// The D-Bus application ID defaults to `dev.tililix.Tililix` but
    /// can be overridden via the `TILILIX_APP_ID` environment variable
    /// for test isolation. Uses default (single-instance) flags.
    pub fn new() -> Self {
        let app_id =
            std::env::var("TILILIX_APP_ID").unwrap_or_else(|_| "dev.tililix.Tililix".to_string());
        Object::builder()
            .property("application-id", &app_id)
            .property("flags", gio::ApplicationFlags::FLAGS_NONE)
            .build()
    }

    /// Returns the shared workspace model.
    ///
    /// Clones the `Rc` handle out of the cell so no `RefCell` borrow of the
    /// registry outlives the call. Panics if invoked before `build_initial_ui`
    /// seeds the workspace — an unreachable ordering, since every gesture runs
    /// after the first `activate`.
    pub(crate) fn workspace(&self) -> std::rc::Rc<std::cell::RefCell<tililix_core::Workspace>> {
        self.imp()
            .workspace
            .borrow()
            .clone()
            .expect("workspace is seeded by build_initial_ui before any op")
    }

    /// Returns a clone of the current config.
    ///
    /// Used by terminal creation to read scrollback, shell, and cursor settings.
    pub(crate) fn config(&self) -> tililix_core::Config {
        self.imp().config.borrow().clone()
    }

    /// Registers a session tab widget under its `SessionId`.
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
    pub(crate) fn unregister_session(&self, id: tililix_core::SessionId) {
        self.imp().session_widgets.borrow_mut().remove(&id);
    }

    /// Resolves a `SessionId` to a clone of its live session widget, if any.
    pub(crate) fn session_widget(
        &self,
        id: tililix_core::SessionId,
    ) -> Option<crate::session::SessionWidget> {
        self.imp().session_widgets.borrow().get(&id).cloned()
    }

    /// Registers a window widget under its `WindowId`.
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
    pub(crate) fn unregister_window(&self, id: tililix_core::WindowId) {
        self.imp().windows_by_id.borrow_mut().remove(&id);
    }

    /// Sets (or clears) the origin guard for a close in flight.
    ///
    /// Pass `Some(sid)` before letting libadwaita complete a user tab-close of
    /// `sid`'s page, so the reconcile's session teardown skips `close_page`;
    /// clear it (`None`) once the reconcile has run.
    pub(crate) fn set_closing_from_ui(&self, session: Option<tililix_core::SessionId>) {
        self.imp().closing_from_ui.set(session);
    }

    /// Returns the session whose page a user tab-close is already removing, if
    /// any. The reconcile's `remove_session` skips `close_page` for a match.
    pub(crate) fn closing_from_ui(&self) -> Option<tililix_core::SessionId> {
        self.imp().closing_from_ui.get()
    }

    /// Marks that a native tab transfer is being mirrored into the model, so the
    /// `page-attached` handler ignores the reconcile's own page moves (re-entrancy).
    pub(crate) fn set_syncing_native_transfer(&self, syncing: bool) {
        self.imp().syncing_native_transfer.set(syncing);
    }

    /// Whether a native tab transfer is currently being mirrored into the model.
    pub(crate) fn is_syncing_native_transfer(&self) -> bool {
        self.imp().syncing_native_transfer.get()
    }

    /// Resolves a `WindowId` to a clone of its live window widget, if any.
    pub(crate) fn window_widget(
        &self,
        id: tililix_core::WindowId,
    ) -> Option<crate::window::Window> {
        self.imp().windows_by_id.borrow().get(&id).cloned()
    }

    /// Snapshots every registered session widget (clones the handles out) so the
    /// orphan sweep can iterate them without holding the registry borrow across
    /// a `drop_pane` GTK call.
    pub(crate) fn session_widgets_snapshot(&self) -> Vec<crate::session::SessionWidget> {
        self.imp()
            .session_widgets
            .borrow()
            .values()
            .cloned()
            .collect()
    }

    /// Re-reads the config file, diffs against current, and applies changes.
    ///
    /// Called by `ConfigWatcher` on the GTK main thread after debounce.
    /// If the config file was deleted, the current config is preserved
    /// (spec: "Config file deleted while running → keep current config").
    pub fn reload_config(&self) {
        let path = crate::config_watcher::config_path();
        let Some((new_config, _)) = crate::config_watcher::load_config_file(&path) else {
            log::info!("config file missing, keeping current config");
            return;
        };
        let imp = self.imp();

        let changes = {
            let old = imp.config.borrow();
            old.diff(&new_config)
        };

        if changes.is_empty() {
            return;
        }

        log::info!("config changed: {changes:?}");
        *imp.config.borrow_mut() = new_config.clone();
        self.apply_config_changes(&new_config, changes);
    }

    /// Dispatches config changes to the appropriate subsystems.
    ///
    /// Each flag in `changes` gates one subsystem update, so unchanged
    /// sections incur zero work. Order matters only insofar as keybinds
    /// should reload before any action that might trigger a bound key.
    fn apply_config_changes(
        &self,
        config: &tililix_core::Config,
        changes: tililix_core::ConfigChange,
    ) {
        if changes.contains(tililix_core::ConfigChange::KEYBINDINGS) {
            crate::keybinds::reload_keybinds(&config.keybindings);
        }

        if changes.contains(tililix_core::ConfigChange::COLORS) {
            self.apply_color_changes(config);
        }

        if changes.contains(tililix_core::ConfigChange::FONT) {
            self.apply_font_changes(config);
        }

        if changes.contains(tililix_core::ConfigChange::CURSOR) {
            self.apply_cursor_changes(config);
        }

        if changes.contains(tililix_core::ConfigChange::PROFILES)
            || changes.contains(tililix_core::ConfigChange::COLOR_SCHEMES)
            || changes.contains(tililix_core::ConfigChange::COLORS)
        {
            self.apply_profile_changes(config);
        }
    }

    /// Applies color config changes to the window CSS and all terminal renderers.
    ///
    /// Updates the global CSS provider (background color + opacity), adjusts
    /// the libadwaita color scheme (dark/light), and pushes new default colors
    /// and palette overrides to every live terminal widget.
    fn apply_color_changes(&self, config: &tililix_core::Config) {
        // Update the application CSS provider with new background color/opacity.
        if let Some(ref css) = *self.imp().css_provider.borrow() {
            let (bg_r, bg_g, bg_b) = config.colors.background.to_f64();
            let bg_alpha = config.colors.background_opacity;
            let dark = crate::renderer::is_dark_background(bg_r, bg_g, bg_b);
            let fg = if dark { "white" } else { "black" };

            // Switch libadwaita color scheme FIRST so its theme CSS is applied
            // before we load ours — our provider at PRIORITY_USER then wins.
            if let Some(display) = gdk4::Display::default() {
                let style_manager = libadwaita::StyleManager::for_display(&display);
                style_manager.set_color_scheme(if dark {
                    libadwaita::ColorScheme::ForceDark
                } else {
                    libadwaita::ColorScheme::ForceLight
                });
            }

            let css_str = format!(
                "@define-color headerbar_fg_color {fg}; \
                 @define-color headerbar_border_color {fg}; \
                 @define-color window_fg_color {fg}; \
                 window, window:backdrop {{ \
                     background-color: rgba({},{},{},{bg_alpha}); \
                     --headerbar-backdrop-color: transparent; \
                     --headerbar-fg-color: {fg}; \
                     --headerbar-border-color: {fg}; \
                     --window-fg-color: {fg}; \
                 }} \
                 headerbar, headerbar:backdrop {{ background: none; color: {fg}; }} \
                 headerbar button {{ color: {fg}; }} \
                 headerbar .title {{ color: {fg}; }}",
                (bg_r * 255.0) as u8,
                (bg_g * 255.0) as u8,
                (bg_b * 255.0) as u8,
            );
            css.load_from_string(&css_str);
        }

        // Update each terminal's renderer colors and palette overrides.
        let fg = config.colors.foreground.to_f64();
        let bg = config.colors.background.to_f64();
        let cursor = config.colors.cursor.to_f64();

        self.for_each_terminal(|tw| {
            tw.apply_color_config(fg, bg, cursor, &config.colors);
        });
    }

    /// Applies font config changes to all terminal renderers.
    ///
    /// Pushes the new font family and size to every live terminal widget,
    /// which remeasures cell dimensions and resizes the grid if needed.
    fn apply_font_changes(&self, config: &tililix_core::Config) {
        self.for_each_terminal(|tw| {
            tw.apply_font_config(&config.font.family, config.font.size);
        });
    }

    /// Applies cursor style changes to all terminal widgets.
    ///
    /// Sends a DECSCUSR escape sequence to each live terminal so the
    /// cursor shape updates immediately.
    fn apply_cursor_changes(&self, config: &tililix_core::Config) {
        self.for_each_terminal(|tw| {
            tw.apply_cursor_config(config.terminal.cursor_style);
        });
    }

    /// Re-resolves and re-applies profiles for all terminals.
    ///
    /// Called when `ConfigChange::PROFILES` or `ConfigChange::COLOR_SCHEMES` is
    /// set. For each live terminal, looks up its profile from the workspace
    /// model, resolves the profile and color scheme, and applies the scheme.
    /// Terminals without a profile assignment and no profiles defined in
    /// config are skipped — their colors come from the global `[colors]`
    /// section, handled by `apply_color_changes`.
    fn apply_profile_changes(&self, config: &tililix_core::Config) {
        let ws = self.workspace();
        let ws = ws.borrow();

        self.for_each_terminal_with_id(|pane_id, tw| {
            let profile_name = ws
                .sessions()
                .flat_map(|s| s.layout.find_leaf(pane_id))
                .next()
                .and_then(|leaf| leaf.profile.as_deref());

            if profile_name.is_none() && config.profiles.is_empty() {
                return;
            }

            let (profile, warnings) = tililix_core::resolve_profile(
                profile_name,
                &config.default_profile,
                &config.profiles,
            );
            for w in &warnings {
                log::warn!("profile hot-reload: {w:?}");
            }
            let (scheme, scheme_warnings) =
                tililix_core::resolve_color_scheme(&profile.color_scheme, &config.color_schemes);
            for w in &scheme_warnings {
                log::warn!("color scheme hot-reload: {w:?}");
            }
            tw.apply_profile_scheme(scheme);
        });
    }

    /// Iterates all live terminal widgets across all sessions.
    ///
    /// Snapshots the session registry before iteration so no `RefCell`
    /// guard outlives any callback invocation.
    fn for_each_terminal(&self, mut f: impl FnMut(&crate::terminal_widget::TerminalWidget)) {
        let sessions: Vec<crate::session::SessionWidget> = self
            .imp()
            .session_widgets
            .borrow()
            .values()
            .cloned()
            .collect();
        for session_widget in &sessions {
            session_widget.for_each_terminal(&mut f);
        }
    }

    /// Iterates all live terminal widgets with their pane IDs.
    ///
    /// Used by the PROFILES/COLOR_SCHEMES reload to look up each pane's
    /// assigned profile from the workspace model.
    fn for_each_terminal_with_id(
        &self,
        mut f: impl FnMut(tililix_core::PaneId, &crate::terminal_widget::TerminalWidget),
    ) {
        let sessions: Vec<crate::session::SessionWidget> = self
            .imp()
            .session_widgets
            .borrow()
            .values()
            .cloned()
            .collect();
        for session_widget in &sessions {
            session_widget.for_each_terminal_with_id(&mut f);
        }
    }

    /// Updates the window CSS provider to match a given background color.
    ///
    /// Called when a per-pane color scheme is applied so the header bar and
    /// window chrome track the active pane's background.
    pub(crate) fn update_window_background(&self, bg: &tililix_core::HexColor, opacity: f64) {
        if let Some(ref css) = *self.imp().css_provider.borrow() {
            let (bg_r, bg_g, bg_b) = bg.to_f64();
            let dark = crate::renderer::is_dark_background(bg_r, bg_g, bg_b);
            let fg = if dark { "white" } else { "black" };

            // Switch libadwaita color scheme FIRST so its theme CSS is applied
            // before we load ours — our provider at PRIORITY_USER then wins.
            if let Some(display) = gdk4::Display::default() {
                let style_manager = libadwaita::StyleManager::for_display(&display);
                style_manager.set_color_scheme(if dark {
                    libadwaita::ColorScheme::ForceDark
                } else {
                    libadwaita::ColorScheme::ForceLight
                });
            }

            let css_str = format!(
                "@define-color headerbar_fg_color {fg}; \
                 @define-color headerbar_border_color {fg}; \
                 @define-color window_fg_color {fg}; \
                 window, window:backdrop {{ \
                     background-color: rgba({},{},{},{opacity}); \
                     --headerbar-backdrop-color: transparent; \
                     --headerbar-fg-color: {fg}; \
                     --headerbar-border-color: {fg}; \
                     --window-fg-color: {fg}; \
                 }} \
                 headerbar, headerbar:backdrop {{ background: none; color: {fg}; }} \
                 headerbar button {{ color: {fg}; }} \
                 headerbar .title {{ color: {fg}; }}",
                (bg_r * 255.0) as u8,
                (bg_g * 255.0) as u8,
                (bg_b * 255.0) as u8,
            );
            css.load_from_string(&css_str);
        }
    }

    /// Seeds the workspace and builds the first window, tab, and pane.
    ///
    /// Called once, on the first `activate` (guarded on the `workspace` field
    /// being `None`). Constructs a fresh [`tililix_core::Workspace`], stores it
    /// as the singleton, and reconciles its initial window+session into the view.
    /// A second `activate` must **not** re-seed — it opens a new window via the
    /// `new_window` op instead, or every existing window would be orphaned.
    pub(crate) fn build_initial_ui(&self) {
        let ws = std::rc::Rc::new(std::cell::RefCell::new(tililix_core::Workspace::new(
            tililix_core::IdSource::random(),
        )));
        *self.imp().workspace.borrow_mut() = Some(ws.clone());

        // Read the seed ids, then drop the borrow before reconciling.
        let (wid, sid) = {
            let ws = ws.borrow();
            let w = &ws.windows()[0];
            (w.id, w.sessions[0])
        };
        let summary = tililix_core::ChangeSummary {
            created_windows: vec![wid],
            created_sessions: vec![sid],
            ..Default::default()
        };
        crate::reconcile::apply(self, &summary);
    }
}

impl Default for Application {
    fn default() -> Self {
        Self::new()
    }
}
