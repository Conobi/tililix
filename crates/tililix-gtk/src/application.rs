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
    pub(crate) fn workspace(&self) -> std::rc::Rc<std::cell::RefCell<tililix_core::Workspace>> {
        self.imp()
            .workspace
            .borrow()
            .clone()
            .expect("workspace is seeded by build_initial_ui before any op")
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
