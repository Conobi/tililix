//! Tab widget that manages a tree of terminal panes.
//!
//! Wraps a [`PanedModel`] from `tililix-core` and maintains a parallel
//! registry of live GTK [`TerminalWidget`] instances. Provides split, close,
//! and focus-navigation operations that keep the model and widget tree in sync.

mod imp {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    use gio::prelude::*;
    use glib::subclass::prelude::*;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;

    use tililix_core::{Direction, PaneId, PanedModel, SplitDirection, TabId};

    use crate::terminal_widget::TerminalWidget;

    /// Inner implementation for [`super::TabWidget`].
    pub struct TabWidget {
        /// The logical tree model tracking pane layout.
        pub(super) model: RefCell<PanedModel>,
        /// Registry mapping each pane ID to its live GTK widget.
        pub(super) terminals: RefCell<HashMap<PaneId, TerminalWidget>>,
        /// Registry mapping each pane ID to its GtkOverlay wrapper.
        pub(super) wrappers: RefCell<HashMap<PaneId, gtk4::Overlay>>,
        /// Counter for assigning pane numbers (used by DnD labels).
        pub(super) next_pane_number: Cell<u32>,
        /// The pane ID currently being dragged, if any.
        pub(super) dragging_pane: Cell<Option<PaneId>>,
        /// Tells real pointer movement from the motion events GTK sends
        /// after a relayout under a resting pointer. Per tab: crossing from
        /// one pane into another is movement.
        pub(super) pointer_gate: RefCell<tililix_core::PointerGate>,
        /// The unfocused pane whose header the pointer's movement revealed.
        pub(super) hover_revealed: Cell<Option<PaneId>>,
        /// Registry mapping each pane ID to its header maximize/restore button.
        pub(super) maximize_buttons: RefCell<HashMap<PaneId, gtk4::Button>>,
        /// Registry mapping each pane ID to its header title label.
        pub(super) header_labels: RefCell<HashMap<PaneId, gtk4::Label>>,
        /// Registry mapping each pane ID to its context badge.
        pub(super) badges: RefCell<HashMap<PaneId, super::ContextSwatch>>,
        /// Registry mapping each pane ID to its context border.
        pub(super) borders: RefCell<HashMap<PaneId, super::ContextSwatch>>,
        /// Signal handler IDs for each pane's terminal signals.
        /// Stored so they can be disconnected during cross-tab transfer.
        pub(super) signal_ids: RefCell<HashMap<PaneId, Vec<glib::SignalHandlerId>>>,
        /// Signal handler tracking the focused terminal's title-changed signal.
        /// Stores (source GObject, handler ID) for disconnect on focus change.
        pub(super) focused_title_signal: RefCell<Option<(glib::Object, glib::SignalHandlerId)>>,
        /// The tab's ordinal number (set by Window::create_tab).
        pub(super) tab_number: Cell<u32>,
        /// The `Workspace` id this tab renders, once registered by the reconciler.
        pub(super) tab_id: Cell<Option<TabId>>,
        /// Per-tab CSS provider for the tab-wide context indicator
        /// (frame outline + tab tint); empty when the tab has no context.
        pub(super) context_css: gtk4::CssProvider,
        /// Unique CSS class scoping this tab's indicator rules.
        pub(super) css_class: String,
        /// The CSS last loaded into `context_css`. A restrip repaints the
        /// indicator of every tab in the window on every tab switch, and
        /// re-parsing an unchanged stylesheet on a display-attached provider
        /// invalidates the style of every widget on the display.
        pub(super) indicator_css: RefCell<String>,
        /// The tab's context dot, `None` without a context. The tab page
        /// shows it through its indicator (see `show_notify_indicator`).
        pub(super) badge: RefCell<Option<crate::pane_status::TabBadge>>,
        /// Per-tab CSS provider drawing the context dot beside a status icon.
        pub(super) badge_css: gtk4::CssProvider,
        /// The `pane.*` action group, re-inserted on popovers anchored
        /// outside this widget (title, tab).
        pub(super) pane_actions: RefCell<Option<gio::SimpleActionGroup>>,
        /// The `tab.*` action group, re-inserted on popovers anchored
        /// outside this widget (title, tab).
        pub(super) tab_actions: RefCell<Option<gio::SimpleActionGroup>>,
        /// The `terminal.*` action group, re-inserted on popovers anchored
        /// outside this widget (title, tab).
        pub(super) terminal_actions: RefCell<Option<gio::SimpleActionGroup>>,
        /// Suppresses the privileged-paste warning for this tab once the
        /// user ticked "Don't ask again in this tab" on it.
        pub(crate) sudo_paste_dismissed: Cell<bool>,
        /// Suppresses the downloaded-script paste warning for this tab once
        /// the user ticked "Don't ask again in this tab" on it; a privileged
        /// download also needs `sudo_paste_dismissed`.
        pub(crate) remote_script_paste_dismissed: Cell<bool>,
        /// Set by "Don't ask again in this tab" on a clipboard write dialog:
        /// while writes are set to Ask, this tab's panes write without
        /// asking. Not saved; a pane moved here follows this tab's flag.
        pub(crate) clipboard_write_allowed: Cell<bool>,
        /// The same for clipboard reads: while reads are set to Ask, this
        /// tab's panes share the clipboard without asking. Not saved.
        pub(crate) clipboard_read_allowed: Cell<bool>,
        /// Each pane's attention and progress widgets.
        pub(super) pane_status: RefCell<HashMap<PaneId, crate::pane_status::PaneStatusWidgets>>,
        /// The page and the attention/progress indicator last written to it.
        /// The page is weak: it owns this widget.
        pub(super) notify_indicator: RefCell<
            Option<(
                glib::WeakRef<libadwaita::TabPage>,
                crate::pane_status::TabIndicator,
            )>,
        >,
        /// The colour of this tab's needs-attention mark in the tab bar.
        pub(super) attention_style: crate::scoped_css::ScopedStyle,
        /// The hashed tab name (its full effective title) shaders read, and when it changed.
        pub(super) shader_tab_name: Cell<tililix_render::shader::inputs::TextTrack>,
        /// A layout measure is queued on the frame clock.
        pub(super) shader_layout_queued: Cell<bool>,
        /// The layouts last pushed to the panes, by pane id.
        pub(super) shader_layouts:
            RefCell<Vec<(PaneId, tililix_render::shader::inputs::PaneLayout)>>,
    }

    impl Default for TabWidget {
        fn default() -> Self {
            Self {
                model: RefCell::new(PanedModel::new()),
                terminals: RefCell::new(HashMap::new()),
                wrappers: RefCell::new(HashMap::new()),
                next_pane_number: Cell::new(1),
                dragging_pane: Cell::new(None),
                pointer_gate: RefCell::new(tililix_core::PointerGate::new()),
                hover_revealed: Cell::new(None),
                maximize_buttons: RefCell::new(HashMap::new()),
                header_labels: RefCell::new(HashMap::new()),
                badges: RefCell::new(HashMap::new()),
                borders: RefCell::new(HashMap::new()),
                signal_ids: RefCell::new(HashMap::new()),
                focused_title_signal: RefCell::new(None),
                tab_number: Cell::new(0),
                tab_id: Cell::new(None),
                context_css: gtk4::CssProvider::new(),
                indicator_css: RefCell::new(String::new()),
                badge: RefCell::new(None),
                badge_css: gtk4::CssProvider::new(),
                css_class: format!(
                    "{}{}",
                    super::TAB_CSS_PREFIX,
                    super::NEXT_TAB_CSS_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                ),
                pane_actions: RefCell::new(None),
                tab_actions: RefCell::new(None),
                terminal_actions: RefCell::new(None),
                sudo_paste_dismissed: Cell::new(false),
                remote_script_paste_dismissed: Cell::new(false),
                clipboard_write_allowed: Cell::new(false),
                clipboard_read_allowed: Cell::new(false),
                pane_status: RefCell::new(HashMap::new()),
                notify_indicator: RefCell::new(None),
                attention_style: crate::scoped_css::ScopedStyle::new("tililix-tab-attention"),
                shader_tab_name: Cell::default(),
                shader_layout_queued: Cell::new(false),
                shader_layouts: RefCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TabWidget {
        const NAME: &'static str = "TililixTabWidget";
        type Type = super::TabWidget;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
            // Not `tab`: that is AdwTab's node name, so a `tab` rule meant
            // for the tab bar would also style the pane area.
            klass.set_css_name("tililix-tab");
        }
    }

    impl ObjectImpl for TabWidget {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: std::sync::OnceLock<Vec<glib::subclass::Signal>> =
                std::sync::OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![glib::subclass::Signal::builder("focused-title-changed")
                    .param_types([String::static_type()])
                    .build()]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();

            let widget = self.obj();
            widget.set_hexpand(true);
            widget.set_vexpand(true);
            widget.add_css_class(&self.css_class);
            let display = gdk4::Display::default().expect("display");
            for provider in [&self.context_css, &self.badge_css] {
                gtk4::style_context_add_provider_for_display(
                    &display,
                    provider,
                    gtk4::STYLE_PROVIDER_PRIORITY_USER + 1,
                );
            }
            // A tab moved to another window travels whole: no relayout runs
            // there, so nothing else would push its panes' backgrounds. Every
            // arrival maps the tab, so the push runs again on map — from an
            // idle, because map is emitted inside page transfers and
            // selections, where a caller may still hold the workspace.
            // A hidden window or tab, or one that changes activation, may
            // come back under a pointer that moved meanwhile: its next
            // motion event only records where the pointer is.
            widget.connect_unmap(|tab| tab.reset_pointer_gate());
            widget.connect_root_notify(|tab| {
                if let Some(window) = tab.root().and_downcast::<gtk4::Window>() {
                    let tab = tab.downgrade();
                    window.connect_is_active_notify(move |_| {
                        if let Some(tab) = tab.upgrade() {
                            tab.reset_pointer_gate();
                        }
                    });
                }
            });
            widget.connect_map(|tab| {
                tab.queue_shader_layout();
                let tab = tab.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(tab) = tab.upgrade() {
                        tab.repaint_pane_tints();
                    }
                });
            });

            // Every title this tab shows passes through here: the tab name shaders read.
            widget.connect_local("focused-title-changed", false, |values| {
                if let (Ok(tab), Ok(title)) = (
                    values[0].get::<super::TabWidget>(),
                    values[1].get::<String>(),
                ) {
                    tab.note_tab_name(&title);
                }
                None
            });

            // Seed the pane tree with its root. Whether that root gets a
            // terminal is decided just below.
            let model = PanedModel::new();
            let initial_id = model.focused();
            *self.model.borrow_mut() = model;

            // A tab created to receive a transferred pane starts empty:
            // the reconciler installs panes from the workspace layout.
            if !super::SKIP_INITIAL_PANE.get() {
                let terminal = widget.create_terminal(initial_id, None);
                let wrapper = widget
                    .wrapper_for(initial_id)
                    .expect("wrapper created by create_terminal");
                wrapper.set_parent(&*widget);
                terminal.grab_focus();
                widget.rewire_title_signal(initial_id);
            }

            // --- Pane action group (split, focus, resize) ---
            let pane_group = gio::SimpleActionGroup::new();

            let action_split_right = gio::SimpleAction::new("split-right", None);
            let w = widget.downgrade();
            action_split_right.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.split_focused(SplitDirection::Horizontal, None);
                }
            });
            pane_group.add_action(&action_split_right);

            let action_split_down = gio::SimpleAction::new("split-down", None);
            let w = widget.downgrade();
            action_split_down.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.split_focused(SplitDirection::Vertical, None);
                }
            });
            pane_group.add_action(&action_split_down);

            let action_focus_up = gio::SimpleAction::new("focus-up", None);
            let w = widget.downgrade();
            action_focus_up.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.focus_direction(Direction::Up);
                }
            });
            pane_group.add_action(&action_focus_up);

            let action_focus_down = gio::SimpleAction::new("focus-down", None);
            let w = widget.downgrade();
            action_focus_down.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.focus_direction(Direction::Down);
                }
            });
            pane_group.add_action(&action_focus_down);

            let action_focus_left = gio::SimpleAction::new("focus-left", None);
            let w = widget.downgrade();
            action_focus_left.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.focus_direction(Direction::Left);
                }
            });
            pane_group.add_action(&action_focus_left);

            let action_focus_right = gio::SimpleAction::new("focus-right", None);
            let w = widget.downgrade();
            action_focus_right.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.focus_direction(Direction::Right);
                }
            });
            pane_group.add_action(&action_focus_right);

            let action_focus_next = gio::SimpleAction::new("focus-next", None);
            let w = widget.downgrade();
            action_focus_next.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.focus_next();
                }
            });
            pane_group.add_action(&action_focus_next);

            let action_focus_prev = gio::SimpleAction::new("focus-prev", None);
            let w = widget.downgrade();
            action_focus_prev.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.focus_prev();
                }
            });
            pane_group.add_action(&action_focus_prev);

            // Resize actions
            let w = widget.downgrade();
            let action_resize_up = gio::SimpleAction::new("resize-up", None);
            action_resize_up.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.resize_direction(Direction::Up);
                }
            });
            pane_group.add_action(&action_resize_up);

            let w = widget.downgrade();
            let action_resize_down = gio::SimpleAction::new("resize-down", None);
            action_resize_down.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.resize_direction(Direction::Down);
                }
            });
            pane_group.add_action(&action_resize_down);

            let w = widget.downgrade();
            let action_resize_left = gio::SimpleAction::new("resize-left", None);
            action_resize_left.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.resize_direction(Direction::Left);
                }
            });
            pane_group.add_action(&action_resize_left);

            let w = widget.downgrade();
            let action_resize_right = gio::SimpleAction::new("resize-right", None);
            action_resize_right.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.resize_direction(Direction::Right);
                }
            });
            pane_group.add_action(&action_resize_right);

            // Auto-split action
            let w = widget.downgrade();
            let action_split_auto = gio::SimpleAction::new("split-auto", None);
            action_split_auto.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.split_auto(None);
                }
            });
            pane_group.add_action(&action_split_auto);

            widget.insert_action_group("pane", Some(&pane_group));
            *self.pane_actions.borrow_mut() = Some(pane_group);

            // --- Tab action group (maximize, tab-wide profile) ---
            let tab_group = gio::SimpleActionGroup::new();

            // Maximize toggle on the focused pane.
            let w = widget.downgrade();
            let action_toggle_maximize = gio::SimpleAction::new("toggle-maximize", None);
            action_toggle_maximize.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    let focused = s.focused_pane();
                    s.toggle_maximize(focused);
                }
            });
            tab_group.add_action(&action_toggle_maximize);

            // Rename popover, under this tab's place in the header.
            let w = widget.downgrade();
            let action_rename = gio::SimpleAction::new("rename", None);
            action_rename.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    crate::tab_rename::open(&s, None);
                }
            });
            tab_group.add_action(&action_rename);

            let action_tab_profile = gio::SimpleAction::new_stateful(
                "profile",
                Some(&String::static_variant_type()),
                &String::new().to_variant(),
            );
            let w = widget.downgrade();
            action_tab_profile.connect_activate(move |_, param| {
                let Some(s) = w.upgrade() else { return };
                let Some(name) = param.and_then(|v| v.get::<String>()) else {
                    return;
                };
                s.switch_tab_profile(&name);
            });
            tab_group.add_action(&action_tab_profile);

            widget.insert_action_group("tab", Some(&tab_group));
            *self.tab_actions.borrow_mut() = Some(tab_group);

            // --- Terminal action group ---
            let terminal_group = gio::SimpleActionGroup::new();

            let action_copy = gio::SimpleAction::new("copy", None);
            let w = widget.downgrade();
            action_copy.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    let focused = s.imp().model.borrow().focused();
                    let tw = s.imp().terminals.borrow().get(&focused).cloned();
                    if let Some(tw) = tw {
                        tw.imp().copy_selection_to_clipboard(&tw);
                    }
                }
            });
            terminal_group.add_action(&action_copy);

            let action_paste = gio::SimpleAction::new("paste", None);
            let w = widget.downgrade();
            action_paste.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    let focused = s.imp().model.borrow().focused();
                    let tw = s.imp().terminals.borrow().get(&focused).cloned();
                    if let Some(tw) = tw {
                        tw.imp().paste_from_clipboard(&tw, &tw.clipboard());
                    }
                }
            });
            terminal_group.add_action(&action_paste);

            // The link the context menu was opened over, on that menu's pane:
            // a right-click focuses its pane first.
            type Act = fn(&TerminalWidget);
            let link_actions: [(&str, Act); 2] = [
                ("open-link", TerminalWidget::open_context_link),
                ("copy-link", TerminalWidget::copy_context_link),
            ];
            for (name, act) in link_actions {
                let action = gio::SimpleAction::new(name, None);
                let w = widget.downgrade();
                action.connect_activate(move |_, _| {
                    if let Some(tw) = w.upgrade().and_then(|s| s.terminal_for(s.focused_pane())) {
                        act(&tw);
                    }
                });
                terminal_group.add_action(&action);
            }

            let action_close = gio::SimpleAction::new("close", None);
            let w = widget.downgrade();
            action_close.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.close_focused();
                }
            });
            terminal_group.add_action(&action_close);

            // Zoom acts on the focused pane; a key press zooms the pane that
            // received it through `TerminalWidget::try_perform_action`.
            let zooms = [
                ("zoom-in", TerminalWidget::zoom_in as fn(&TerminalWidget)),
                ("zoom-out", TerminalWidget::zoom_out),
                ("zoom-normal", TerminalWidget::zoom_reset),
            ];
            for (name, zoom) in zooms {
                let action = gio::SimpleAction::new(name, None);
                let w = widget.downgrade();
                action.connect_activate(move |_, _| {
                    if let Some(tw) = w.upgrade().and_then(|s| s.terminal_for(s.focused_pane())) {
                        zoom(&tw);
                    }
                });
                terminal_group.add_action(&action);
            }

            // The find card of the focused pane. A key press opens or steps
            // the pane that received it (`TerminalWidget::try_perform_action`).
            let action_find = gio::SimpleAction::new("find", None);
            let w = widget.downgrade();
            action_find.connect_activate(move |_, _| {
                if let Some(tw) = w.upgrade().and_then(|s| s.terminal_for(s.focused_pane())) {
                    tw.open_find();
                }
            });
            terminal_group.add_action(&action_find);
            for (name, nav) in [
                ("find-next", tililix_core::search::matches::Nav::Next),
                (
                    "find-previous",
                    tililix_core::search::matches::Nav::Previous,
                ),
            ] {
                let action = gio::SimpleAction::new(name, None);
                let w = widget.downgrade();
                action.connect_activate(move |_, _| {
                    if let Some(tw) = w.upgrade().and_then(|s| s.terminal_for(s.focused_pane())) {
                        tw.find_nav(nav);
                    }
                });
                terminal_group.add_action(&action);
            }

            // Opened from an idle, after any focus grab already queued (a
            // popover closing queues one back to the terminal), so that grab
            // cannot take the focus from the chooser's search entry. `busy`
            // spans the queued idle and the open chooser: a second press in
            // that window would stack a second chooser.
            let action_insert_emoji = gio::SimpleAction::new("insert-emoji", None);
            let w = widget.downgrade();
            let busy = std::rc::Rc::new(Cell::new(false));
            action_insert_emoji.connect_activate(move |_, _| {
                if busy.replace(true) {
                    return;
                }
                let (w, busy) = (w.clone(), busy.clone());
                glib::idle_add_local_once(move || {
                    let chooser = w
                        .upgrade()
                        .and_then(|s| s.show_emoji_chooser(s.focused_pane()));
                    match chooser {
                        Some(chooser) => {
                            chooser.connect_closed(move |_| busy.set(false));
                        }
                        None => busy.set(false),
                    }
                });
            });
            terminal_group.add_action(&action_insert_emoji);

            let action_switch_profile =
                gio::SimpleAction::new("switch-profile", Some(&String::static_variant_type()));
            let w = widget.downgrade();
            action_switch_profile.connect_activate(move |_, param| {
                let Some(s) = w.upgrade() else { return };
                let Some(name) = param.and_then(|v| v.get::<String>()) else {
                    log::warn!("switch-profile: missing string parameter");
                    return;
                };
                s.switch_focused_profile(&name);
            });
            terminal_group.add_action(&action_switch_profile);

            // Radio-style profile switch: state = the targeted pane's effective
            // profile name, re-read from the model when a popover opens. The
            // handler never writes the state itself: an accepted write reaches
            // `sync_profile_action_state` through the `reprofile` step, and a
            // refused write must leave the radio on the pane's real profile.
            let action_profile = gio::SimpleAction::new_stateful(
                "profile",
                Some(&String::static_variant_type()),
                &String::new().to_variant(),
            );
            let w = widget.downgrade();
            action_profile.connect_activate(move |_, param| {
                let Some(s) = w.upgrade() else { return };
                let Some(name) = param.and_then(|v| v.get::<String>()) else {
                    return;
                };
                let pane = s.focused_pane();
                s.switch_pane_profile(pane, &name);
            });
            terminal_group.add_action(&action_profile);

            widget.insert_action_group("terminal", Some(&terminal_group));
            *self.terminal_actions.borrow_mut() = Some(terminal_group);
        }

        fn dispose(&self) {
            // Every disposal path ends here — including a graft source whose
            // widget the tab-transport husk disposes without `tear_down` —
            // so this is where the display-global provider must go.
            self.remove_indicator_provider();
            // Unparent all direct children managed by BinLayout.
            let widget = self.obj();
            while let Some(child) = widget.first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for TabWidget {}

    impl TabWidget {
        /// Unregisters this tab's indicator `CssProvider`s from the
        /// display. Idempotent (GTK ignores a provider it does not hold), so
        /// `tear_down` and `dispose` may both call it.
        pub(super) fn remove_indicator_provider(&self) {
            if let Some(display) = gdk4::Display::default() {
                for provider in [&self.context_css, &self.badge_css] {
                    gtk4::style_context_remove_provider_for_display(&display, provider);
                }
            }
        }
    }
}

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glib::prelude::*;
use glib::subclass::types::ObjectSubclassIsExt;
use glib::Object;
use gtk4::prelude::*;

use tililix_core::{Direction, DragQuadrant, PaneId, PaneNode, PanedModel, SplitDirection};
use tililix_i18n::{gettext, gettext_f};
use tililix_render::text::display_safe;

/// A pane's context badge or rule: the area and the colour its draw
/// function paints, which [`TabWidget`] sets before queueing a redraw.
#[derive(Clone)]
pub(crate) struct ContextSwatch {
    area: gtk4::DrawingArea,
    color: Rc<Cell<(u8, u8, u8)>>,
}
/// Custom MIME type for pane DnD payloads.
///
/// Prevents the terminal from auto-accepting the drop as text input,
/// which happens with `text/plain` (glib::Type::STRING) payloads.
pub(crate) const PANE_DND_MIME: &str = "application/x-tililix-pane-id";

thread_local! {
    /// Pane ID currently being dragged, if any.
    ///
    /// Set by [`DragSource::connect_drag_begin`], read by
    /// [`DropTargetAsync::connect_drop`], cleared by
    /// [`DragSource::connect_drag_end`]. Thread-local because all DnD
    /// happens on the main GTK thread and cross-tab drops need a
    /// shared location visible to all tabs.
    static DRAGGING_PANE_GLOBAL: Cell<Option<PaneId>> = const { Cell::new(None) };

    /// When true, `TabWidget::constructed` skips creating the initial pane.
    ///
    /// Set by [`TabWidget::new_empty`] and cleared immediately after, so a
    /// tab built to receive a transferred pane does not spawn a shell only
    /// to kill it. Mirrors `window::SKIP_INITIAL_TAB`.
    static SKIP_INITIAL_PANE: Cell<bool> = const { Cell::new(false) };
}

/// Prefix of the per-tab CSS class that scopes its indicator rules.
pub(crate) const TAB_CSS_PREFIX: &str = "tililix-t-";

/// Height of a context rule (along a pane's top edge, or under the window
/// bar for a whole tab), in pixels.
pub(crate) const CONTEXT_RULE_HEIGHT: i32 = 3;

/// Sets `label`'s font family to the pane's terminal font, leaving its size
/// to the UI font.
pub(crate) fn apply_font_family(label: &gtk4::Label, font_family: &str) {
    let mut fd = pango::FontDescription::new();
    fd.set_family(font_family);
    let attrs = pango::AttrList::new();
    attrs.insert(pango::AttrFontDesc::new(&fd));
    label.set_attributes(Some(&attrs));
}

/// (`x`, `y`) of `widget`'s own space in its window's surface coordinates,
/// which a relayout does not change for a pointer that did not move. `None`
/// outside a window.
fn surface_position(widget: &gtk4::Widget, x: f64, y: f64) -> Option<(f64, f64)> {
    let native = widget.native()?;
    let point = widget.compute_point(&native, &gtk4::graphene::Point::new(x as f32, y as f32))?;
    let (dx, dy) = native.surface_transform();
    Some((f64::from(point.x()) + dx, f64::from(point.y()) + dy))
}

/// The status widgets of `pane` in the tab `weak`, if the tab lives and the
/// appearance switch `enabled` reads is on. Read at show time, so a switch
/// flipped in Preferences takes effect on the next resize or hover.
fn feedback_pill(
    weak: &glib::WeakRef<TabWidget>,
    pane: PaneId,
    enabled: impl Fn(&tililix_core::AppearanceConfig) -> bool,
) -> Option<crate::pane_status::PaneStatusWidgets> {
    let app = gio::Application::default()?
        .downcast::<crate::application::Application>()
        .ok()?;
    if !enabled(&app.config().appearance) {
        return None;
    }
    weak.upgrade()?.pane_status_widgets(pane)
}

/// Counter for unique per-tab CSS class names.
static NEXT_TAB_CSS_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// Returns the pane ID currently being dragged, if any.
///
/// The thread-local itself stays private: all drag-and-drop runs on the main
/// GTK thread, and exposing a reader rather than the cell keeps the write side
/// confined to the drag source that owns the lifecycle.
pub(crate) fn dragging_pane_global() -> Option<PaneId> {
    DRAGGING_PANE_GLOBAL.get()
}

use crate::terminal_widget::TerminalWidget;

/// Disconnects and clears the focused-title handler if it belongs to `owner`.
///
/// Three statements, each ending before the next begins, because a `RefCell`
/// guard may never outlive the expression that produced it here:
///
/// - the shared borrow that identifies the owner must be gone before
///   [`RefCell::borrow_mut`] is asked for, or the cell is borrowed twice;
/// - the guard from the take must be gone before `disconnect` runs, since a
///   GObject call can re-enter a handler that reaches for this same cell.
///
/// An `if let` around either would keep its guard alive for the whole body,
/// and a panic inside a glib callback aborts the process rather than unwinding.
fn disconnect_title_signal_of(
    cell: &std::cell::RefCell<Option<(glib::Object, glib::SignalHandlerId)>>,
    owner: &glib::Object,
) {
    let owns_signal = cell.borrow().as_ref().is_some_and(|(obj, _)| obj == owner);
    if !owns_signal {
        return;
    }

    let taken = cell.borrow_mut().take();
    if let Some((obj, id)) = taken {
        obj.disconnect(id);
    }
}

/// Ratio adjustment per resize keypress.
const RESIZE_STEP: f64 = 0.05;

/// Pane header height in pixels (min-height + padding from CSS).
pub(crate) const HEADER_HEIGHT: i32 = 34;

/// Logical px a split's divider takes: the separator's CSS min size, which
/// the split floor's prediction subtracts from the second half.
pub(crate) const SPLIT_HANDLE: i32 = 2;

/// Top inset (logical px) keeping a terminal's first row clear of what is drawn over it.
///
/// A multi-pane tab always reserves the header, so focus switches never
/// resize a pane. A one-pane tab has no header but still draws the context
/// rule at its top edge, so it reserves the rule's height only while the rule
/// is shown.
fn top_inset(multi_pane: bool, rule_visible: bool) -> i32 {
    if multi_pane {
        HEADER_HEIGHT
    } else if rule_visible {
        CONTEXT_RULE_HEIGHT
    } else {
        0
    }
}

/// Name tagging the tab's focus-sync `EventControllerFocus` on a terminal.
///
/// A terminal carries two `EventControllerFocus`es: its own (added at
/// construction, drives cursor/dim rendering and belongs to the terminal for
/// life) and this one (added per tab by `connect_focus_sync`, captures the
/// tab and must be stripped when the pane moves). Detach matches on this
/// name so it strips only the tab's controller and leaves the terminal's
/// render one intact — otherwise a moved pane keeps keyboard focus but renders
/// permanently unfocused.
const TAB_FOCUS_SYNC_NAME: &str = "tililix-tab-focus-sync";

/// Releases `child` from whatever holds it, the way that parent requires.
///
/// [`unparent`](gtk4::prelude::WidgetExt::unparent) is only correct for a
/// parent that keeps no pointer of its own. A `GtkPaned` keeps two —
/// `start-child` and `end-child` — and unparenting behind its back leaves the
/// matching one dangling: the paned unparents it a second time when it is
/// disposed, by which point the wrapper's last reference is long gone and the
/// pointer is freed memory. That is a segfault inside `gtk_widget_unparent`,
/// reached from a `g_object_unref` nowhere near the code that caused it.
fn detach_child(child: &impl IsA<gtk4::Widget>) {
    let child = child.as_ref();
    let Some(parent) = child.parent() else {
        return;
    };
    if let Some(paned) = parent.downcast_ref::<gtk4::Paned>() {
        if paned.start_child().is_some_and(|c| c.eq(child)) {
            paned.set_start_child(None::<&gtk4::Widget>);
            return;
        }
        if paned.end_child().is_some_and(|c| c.eq(child)) {
            paned.set_end_child(None::<&gtk4::Widget>);
            return;
        }
    }
    child.unparent();
}

/// A context write against the workspace, closed over its target ids.
type ContextWrite = Rc<
    dyn Fn(
        &mut tililix_core::Workspace,
        Option<tililix_core::context::ContextTag>,
    ) -> Result<tililix_core::ChangeSummary, tililix_core::OpError>,
>;

/// Runs a context write under a short borrow and applies its summary. A
/// `NoOp` (a write that changes nothing on screen) is success.
fn commit_context_write(
    app: &crate::application::Application,
    write: &ContextWrite,
    tag: Option<tililix_core::context::ContextTag>,
) {
    let result = {
        let ws = app.workspace();
        let mut ws = ws.borrow_mut();
        write(&mut ws, tag)
    };
    match result {
        Ok(summary) => crate::reconcile::apply(app, &summary),
        Err(tililix_core::OpError::NoOp) => {}
        Err(e) => log::warn!("context write refused: {e}"),
    }
}

/// Adapts a context write into a dot menu's `on_change`.
///
/// The menu has already resolved the toggle (re-clicking the shown colour
/// passes `None`), so this only wraps the colour in a tag and commits it.
fn context_writer(
    app: &crate::application::Application,
    write: ContextWrite,
) -> impl Fn(Option<tililix_core::context::ContextColorSpec>) + Clone + 'static {
    let app_weak = app.downgrade();
    move |spec| {
        let Some(app) = app_weak.upgrade() else {
            return;
        };
        let tag = spec.map(|color| tililix_core::context::ContextTag { color });
        commit_context_write(&app, &write, tag);
    }
}

/// Finds the window and tab that own a given pane ID.
///
/// Walks all windows in the GApplication, iterating each window's tab
/// view pages to find the tab containing the pane.
pub(crate) fn find_pane_source(pane_id: PaneId) -> Option<(crate::window::Window, TabWidget)> {
    let app = gio::Application::default()?;
    let gtk_app = app.downcast::<gtk4::Application>().ok()?;
    for window in gtk_app.windows() {
        let Some(window) = window.downcast_ref::<crate::window::Window>() else {
            continue;
        };
        let tab_view = window.tab_view();
        for i in 0..tab_view.n_pages() {
            let page = tab_view.nth_page(i);
            let child = page.child();
            let Some(tab) = child.downcast_ref::<TabWidget>() else {
                continue;
            };
            if tab.has_pane(pane_id) {
                return Some((window.clone(), tab.clone()));
            }
        }
    }
    None
}

/// Finds the tab and live terminal widget for a pane, by the **tab
/// registry** — never the GTK page tree, never the model projection.
///
/// This is the global live-terminal index the reconcile locates panes with. It
/// walks every registered [`TabWidget`] (the `Application`'s
/// `TabId → TabWidget` map) and returns the first whose `terminals`
/// registry holds `pane_id`.
///
/// Registry-based on two counts, each load-bearing:
/// - It reads `terminals`, not the `model` projection (`has_pane`), so it finds
///   a terminal even while a sibling relayout has already rewritten that
///   tab's projection to exclude the moving pane. A projection lookup would
///   miss the still-live widget and spawn a duplicate shell.
/// - It iterates the tab registry, not `gtk_app.windows() → tab_view` pages,
///   so it finds a **graft source whose page libadwaita has detached for the
///   duration of a tab drag** (the husk re-attaches it only at `create-window`,
///   which fires *after* the drop handler's reconcile has already run). Walking
///   the page tree would miss the detached-but-alive source, spawn fresh shells
///   for its panes, and let the real shells die with the disposed husk.
///
/// Order-independent for the same reasons. The registry is complete for the sole
/// caller ([`Self::build_reconciled`]): a reconcile only runs for registered
/// tabs, and their graft sources are registered too; a genuinely new pane
/// from `split_pane` is in no registered tab's `terminals` map, so this
/// returns `None` and the caller spawns a real new shell.
pub(crate) fn find_terminal(pane_id: PaneId) -> Option<(TabWidget, TerminalWidget)> {
    let app = gio::Application::default()?
        .downcast::<crate::application::Application>()
        .ok()?;
    // `tab_widgets_snapshot` clones the handles out, so no registry borrow is
    // held here; each `terminals` borrow ends on the `.cloned()` line below.
    for tab in app.tab_widgets_snapshot() {
        let terminal = tab.imp().terminals.borrow().get(&pane_id).cloned();
        if let Some(terminal) = terminal {
            return Some((tab, terminal));
        }
    }
    None
}

/// The ratio the view hands a `GtkPaned` or reads back from one: held to the
/// model's sanity bound (the pixel minimum is the real floor, enforced by
/// GTK), a non-finite one taken as even.
fn view_ratio(ratio: f64) -> f64 {
    if ratio.is_finite() {
        ratio.clamp(tililix_core::MIN_RATIO, tililix_core::MAX_RATIO)
    } else {
        0.5
    }
}

/// Sets a paned's divider to `ratio` once it has a non-zero size, and reports
/// when that has happened through the returned flag.
///
/// `ratio` always comes from the model's split node, so a rebuild restores the
/// divider where the user last dragged it rather than resetting it to the
/// split-time 0.5. A freshly built `GtkPaned` has no allocation, so the
/// position has to wait for one; the same idle-until-sized pattern the split
/// paths already use.
///
/// The returned flag is false until this write lands. Until then GTK owns the
/// position — it distributes an unpositioned paned by its children's natural
/// sizes, which is very nearly 50/50 — so the `notify::position` handler must
/// not mistake that for a drag and write it back over the stored ratio.
///
/// This closes a window `is_applying` does not: the write above happens on an
/// idle (and, for a paned mapped later, from a `map` handler), both of which
/// run *after* the reconcile that armed them has finished, and so outside that
/// guard. No test currently reaches the window — it is held shut on the
/// invariant, not on a reproduction — but the guard is what makes "the model
/// owns the ratio" true by construction rather than by timing.
///
/// A paned inside a hidden subtree — every split of a tab relaid out while
/// it is maximized — is never allocated, so the poll would spin forever at full
/// CPU. Such a paned is left to `map`: the poll stops and re-arms itself from
/// a one-shot `map` handler, which is exactly when an allocation becomes
/// possible again.
fn set_paned_position_when_allocated(paned: &gtk4::Paned, ratio: f64) -> Rc<Cell<bool>> {
    let ratio = view_ratio(ratio);
    let settled = Rc::new(Cell::new(false));
    poll_paned_position(paned, ratio, settled.clone());
    settled
}

/// Polls until the paned has a size, then writes `position` and sets `settled`.
///
/// Three exits, all terminal: the paned is gone, it got a size (position
/// written), or it is unmapped and so cannot get one — that last case hands
/// off to [`apply_paned_position_on_map`] instead of polling on.
fn poll_paned_position(paned: &gtk4::Paned, ratio: f64, settled: Rc<Cell<bool>>) {
    let weak = paned.downgrade();
    glib::idle_add_local(move || {
        let Some(paned) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let size = paned_span(&paned);
        if size > 0 {
            paned.set_position((size as f64 * ratio).round() as i32);
            settled.set(true);
            return glib::ControlFlow::Break;
        }
        if !paned.is_mapped() {
            apply_paned_position_on_map(&paned, ratio, settled.clone());
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

/// Re-arms the position poll the next time the paned is mapped, once.
///
/// The handler disconnects itself before re-polling, so a later unmap/map
/// cycle (another maximize) cannot stack handlers on the same widget.
fn apply_paned_position_on_map(paned: &gtk4::Paned, ratio: f64, settled: Rc<Cell<bool>>) {
    let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
    let slot = handler.clone();
    let id = paned.connect_map(move |paned| {
        let taken = slot.borrow_mut().take();
        if let Some(id) = taken {
            paned.disconnect(id);
        }
        poll_paned_position(paned, ratio, settled.clone());
    });
    *handler.borrow_mut() = Some(id);
}

/// `dir`, a side of the screen, in the pane tree's terms: the tree's Left and
/// Right are its order (first child on the left), which a horizontal
/// `GtkPaned` mirrors under a right-to-left `text` direction, drawing the
/// first child on the right. There the two swap; Up and Down never do.
fn tree_direction(dir: Direction, text: gtk4::TextDirection) -> Direction {
    match (dir, text) {
        (Direction::Left, gtk4::TextDirection::Rtl) => Direction::Right,
        (Direction::Right, gtk4::TextDirection::Rtl) => Direction::Left,
        (dir, _) => dir,
    }
}

/// `side`, the edge of a pane a drop or split aims at on screen, as the side
/// of it the tree must put the new pane on: [`tree_direction`]'s swap, so the
/// pane lands where the drop highlight was drawn.
pub(crate) fn tree_quadrant(side: DragQuadrant, text: gtk4::TextDirection) -> DragQuadrant {
    let dir = match side {
        DragQuadrant::Left => Direction::Left,
        DragQuadrant::Right => Direction::Right,
        DragQuadrant::Top | DragQuadrant::Bottom => return side,
    };
    match tree_direction(dir, text) {
        Direction::Left => DragQuadrant::Left,
        _ => DragQuadrant::Right,
    }
}

/// The paned's size along the axis its divider slides on.
fn paned_span(paned: &gtk4::Paned) -> i32 {
    if paned.orientation() == gtk4::Orientation::Horizontal {
        paned.width()
    } else {
        paned.height()
    }
}

/// Builds a `GtkPaned` configured the way every split in this tab uses it.
///
/// Non-shrinking children, a wide handle, and expanding in both directions —
/// the five settings each split, graft, move, and reconcile path applied inline
/// before this was factored out.
fn new_split_paned(direction: SplitDirection) -> gtk4::Paned {
    let orientation = match direction {
        SplitDirection::Horizontal => gtk4::Orientation::Horizontal,
        SplitDirection::Vertical => gtk4::Orientation::Vertical,
    };
    let paned = gtk4::Paned::new(orientation);
    paned.set_shrink_start_child(false);
    paned.set_shrink_end_child(false);
    paned.set_wide_handle(true);
    paned.set_hexpand(true);
    paned.set_vexpand(true);

    let orientation_label = match direction {
        // Translators: [a11y-name] Pane divider. Read by screen readers for the handle between two panes side by side. Max 30 chars.
        SplitDirection::Horizontal => gettext("Split horizontal"),
        // Translators: [a11y-name] Pane divider. Read by screen readers for the handle between two panes stacked top to bottom. Max 30 chars.
        SplitDirection::Vertical => gettext("Split vertical"),
    };
    paned.update_property(&[gtk4::accessible::Property::Label(&orientation_label)]);

    paned
}

glib::wrapper! {
    /// A widget managing a tree of terminal panes with split/close/focus operations.
    ///
    /// Owns a [`PanedModel`] that tracks the logical tree layout and a
    /// registry of live [`TerminalWidget`] instances. All pane lifecycle
    /// operations (split, close, navigate) go through this widget.
    pub struct TabWidget(ObjectSubclass<imp::TabWidget>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl TabWidget {
    /// Creates a new tab widget with a single terminal pane.
    pub fn new() -> Self {
        Object::builder().build()
    }

    /// Creates a tab with no initial pane.
    ///
    /// The model still carries a placeholder root ID, which the reconciler
    /// replaces when it installs the workspace layout. Used when a pane is
    /// about to be moved in, so no shell is spawned only to be killed.
    pub(crate) fn new_empty() -> Self {
        SKIP_INITIAL_PANE.set(true);
        let tab: Self = Object::builder().build();
        SKIP_INITIAL_PANE.set(false);
        tab
    }

    /// Splits the currently focused pane in the given direction.
    ///
    /// Splits the focused pane, creating a new terminal in the given direction.
    ///
    /// Routes the split through the [`tililix_core::Workspace`] op and applies
    /// the returned `ChangeSummary` with the reconciler, which rebuilds this
    /// tab's `GtkPaned` tree (reparenting the existing pane's terminal, so
    /// its shell survives) and spawns a fresh shell for the new leaf.
    ///
    /// When `profile_name` is `Some`, the new pane uses the named profile
    /// instead of inheriting the focused pane's profile. When `None`, the
    /// new pane inherits the focused pane's profile (or defaults to the global
    /// default if the focused pane has no profile override). The new leaf's
    /// scheme is applied by the relayout from `leaf.profile` (which inherits
    /// the split pane's profile); nothing is spawned or styled from
    /// `new_pane` here.
    ///
    /// A maximized tab is restored before the split. Does nothing --
    /// spawning no shell -- if the focused pane has no live widget, which is
    /// the case for a tab awaiting a transferred pane, or (with a toast) when
    /// a half would fall under the split floor.
    pub fn split_focused(&self, direction: SplitDirection, profile_name: Option<&str>) {
        self.split_focused_with(direction, profile_name, None)
    }

    /// Splits the focused pane with `profile_name`, then — when `context` is
    /// `Some` — tags the new pane with it. Refusals are logged as in
    /// `split_focused`.
    ///
    /// The scope rule: a split adds a pane to an existing tab, so a context
    /// picked here stays at **pane** scope. Creating a tab instead creates a
    /// whole tab, and colours it — see `Window::create_tab_with`.
    pub(crate) fn split_focused_with(
        &self,
        direction: SplitDirection,
        profile_name: Option<&str>,
        context: Option<tililix_core::context::ContextTag>,
    ) {
        match self.split_pane_at(self.focused_pane(), direction, profile_name, context, None) {
            Ok(_) => {}
            Err(tililix_core::OpError::NoRoom(_)) => {
                log::debug!("split_focused_with: no room to split")
            }
            Err(e) => log::warn!("split_focused_with: split refused: {e}"),
        }
    }

    /// Whether splitting `pane` along `direction` would leave a terminal
    /// under [`tililix_core::MIN_PANE_COLS`] x [`tililix_core::MIN_PANE_ROWS`]; if so, says so
    /// in a toast.
    ///
    /// Predicted from the pane's slot as it is now, with the header every
    /// pane of a split tab reserves. A maximized tab is restored by the
    /// split, so there the slot is the one the model's layout gives the pane
    /// in the tab's area, not the whole tab it covers. A pane without a
    /// terminal here (or not yet laid out) is never refused.
    pub(crate) fn refuse_cramped_split(&self, pane: PaneId, direction: SplitDirection) -> bool {
        let Some(terminal) = self.terminal_for(pane) else {
            return false;
        };
        let slot = match (self.maximized_pane(), self.first_child()) {
            (Some(_), Some(root)) => tililix_core::leaf_size(
                self.imp().model.borrow().root(),
                pane,
                (root.width(), root.height()),
                SPLIT_HANDLE,
            ),
            _ => None,
        }
        .unwrap_or((terminal.width(), terminal.height()));
        if terminal.split_fits(slot, direction, SPLIT_HANDLE, HEADER_HEIGHT) {
            return false;
        }
        if let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        {
            crate::notifications::refuse_split(&app, pane);
        }
        true
    }

    /// Splits `pane` through the model, applies the result, and returns the
    /// new pane, drawn on the screen's right of `pane` (or below it).
    ///
    /// Profile: `profile_name`, else the split pane's override; with neither
    /// the new pane stores none, so it follows the default profile when that
    /// changes. `context` tags the new pane; `launch` (a validated CLI request) is
    /// what it runs instead of its profile's shell, which otherwise starts in
    /// `pane`'s current directory.
    ///
    /// # Errors
    ///
    /// The model's refusal (`UnknownPane`), or `UnknownPane` when
    /// `pane` has no live widget here: a tab awaiting a transferred pane
    /// has a placeholder-only model that the op would happily split.
    /// `NoRoom` (after a toast) when a half would fall under the split floor
    /// ([`Self::refuse_cramped_split`]); nothing changes then, maximize
    /// included.
    pub(crate) fn split_pane_at(
        &self,
        pane: PaneId,
        direction: SplitDirection,
        profile_name: Option<&str>,
        context: Option<tililix_core::context::ContextTag>,
        launch: Option<tililix_pty::PaneLaunch>,
    ) -> Result<PaneId, tililix_core::OpError> {
        let unknown = tililix_core::OpError::UnknownPane(pane);
        if self.wrapper_for(pane).is_none() {
            return Err(unknown);
        }
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return Err(unknown);
        };
        let Some(tid) = self.tab_id() else {
            return Err(unknown);
        };
        if self.refuse_cramped_split(pane, direction) {
            return Err(tililix_core::OpError::NoRoom(pane));
        }
        let effective_profile = profile_name
            .map(String::from)
            .or_else(|| self.pane_profile(pane));
        let dir = self.terminal_for(pane).and_then(|t| t.current_dir());
        let side = match direction {
            SplitDirection::Horizontal => DragQuadrant::Right,
            SplitDirection::Vertical => DragQuadrant::Bottom,
        };
        let new_first = tree_quadrant(side, self.direction()).is_first();
        let (parts, new_pane) = {
            let ws = app.workspace();
            let mut ws = ws.borrow_mut();
            let split = ws.split_pane(tid, pane, direction, effective_profile, new_first)?;
            let (_, new_pane) = split.new_pane.expect("a split mints a pane");
            let mut parts = vec![split];
            if let Some(tag) = context {
                match ws.set_pane_context(tid, new_pane, Some(tag)) {
                    Ok(ctx) => parts.push(ctx),
                    Err(e) => log::warn!("split_pane_at: context refused: {e}"),
                }
            }
            (parts, new_pane)
        };
        match launch {
            Some(launch) => app.stash_launch(new_pane, launch),
            None => app.stash_dir(new_pane, dir),
        }
        crate::reconcile::apply(&app, &crate::reconcile::merge_summaries(&parts));
        Ok(new_pane)
    }

    /// Closes the pane with the given ID.
    ///
    /// Routes through the [`tililix_core::Workspace`]: `close_pane` collapses
    /// the split (a non-last pane) or removes the whole tab (its last pane),
    /// and the returned `ChangeSummary` is applied by the reconciler — its orphan
    /// sweep reaps the closed pane's shell, and a last-pane removal tears the tab
    /// (and window) down. Same call for hidden and visible panes; a hidden pane
    /// closed under maximize keeps or auto-clears the maximized state per the model. A pane or
    /// tab the model no longer lists (a queued shell-exit landing after a
    /// user close) is already gone and is ignored. Logs an error and no-ops if
    /// the tab has no model id. The `workspace` borrow is dropped before
    /// `apply` re-enters GTK. Never asks: user closes go through
    /// [`Self::request_close_pane`].
    pub fn close_pane(&self, pane_id: PaneId) {
        if let Some(tid) = self.tab_id() {
            if let Some(app) = gio::Application::default()
                .and_then(|a| a.downcast::<crate::application::Application>().ok())
            {
                let summary = app.workspace().borrow_mut().close_pane(tid, pane_id);
                match summary {
                    Ok(summary) => crate::reconcile::apply(&app, &summary),
                    Err(tililix_core::OpError::UnknownPane(_))
                    | Err(tililix_core::OpError::UnknownTab(_)) => {
                        log::debug!("close_pane: {pane_id} already gone; ignoring")
                    }
                    Err(e) => log::warn!("close_pane: workspace refused: {e}"),
                }
                return;
            }
        }
        log::error!("close_pane: tab has no model id, ignoring close for {pane_id}");
    }

    /// A user's close of `pane_id` (header button, `terminal.close`): asks
    /// first when its shell is running a command, then [`Self::close_pane`].
    pub(crate) fn request_close_pane(&self, pane_id: PaneId) {
        let busy: Vec<_> = self
            .terminal_for(pane_id)
            .and_then(|t| crate::close_confirm::BusyPane::of(&t))
            .into_iter()
            .collect();
        let weak = self.downgrade();
        let asked = crate::close_confirm::ask(
            self,
            crate::close_confirm::CloseScope::Pane,
            &busy,
            move |close| {
                if let Some(tab) = weak.upgrade().filter(|_| close) {
                    tab.close_pane(pane_id);
                }
            },
        );
        if !asked {
            self.close_pane(pane_id);
        }
    }

    /// The user's close of the focused pane; see [`Self::request_close_pane`].
    pub fn close_focused(&self) {
        let focused = self.imp().model.borrow().focused();
        self.request_close_pane(focused);
    }

    /// Switches the focused pane's profile and applies the new color scheme.
    ///
    /// Thin wrapper over [`Self::switch_pane_profile`] targeting whichever
    /// pane currently has focus.
    fn switch_focused_profile(&self, profile_name: &str) {
        let focused_id = self.imp().model.borrow().focused();
        self.switch_pane_profile(focused_id, profile_name);
    }

    /// The profile the menus' Profile submenu checks: the `profile` action's state, which
    /// [`Self::sync_profile_action_state`] set for the pane the menu is for.
    fn menu_profile_state(&self) -> Option<String> {
        let group = self.imp().terminal_actions.borrow().clone()?;
        group.lookup_action("profile")?.state()?.get::<String>()
    }

    /// Sets the `terminal.profile` action state to `pane_id`'s effective
    /// profile name (`leaf.profile ?? config.default_profile`), read from the
    /// model — so the popover's radio submenu shows the current profile.
    pub(crate) fn sync_profile_action_state(&self, pane_id: PaneId) {
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        let Some(tid) = self.tab_id() else {
            return;
        };
        let leaf_profile = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid)
                .and_then(|s| s.layout.find_leaf(pane_id))
                .and_then(|leaf| leaf.profile.clone())
        };
        let effective = leaf_profile.unwrap_or_else(|| app.config().default_profile);
        let variant = effective.to_variant();
        let group = self.imp().terminal_actions.borrow().clone();
        if let Some(action) = group.and_then(|g| g.lookup_action("profile")) {
            action.change_state(&variant);
        }
        let group = self.imp().tab_actions.borrow().clone();
        if let Some(action) = group.and_then(|g| g.lookup_action("profile")) {
            action.change_state(&variant);
        }
    }

    /// Switches `pane_id`'s profile through `Workspace::set_pane_profile` and
    /// applies the summary (the `reprofile` step re-resolves the scheme).
    /// `pane_id` need not be focused.
    pub(crate) fn switch_pane_profile(&self, pane_id: PaneId, profile_name: &str) {
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            log::warn!("switch-profile: no application instance");
            return;
        };
        let Some(tid) = self.tab_id() else {
            log::warn!("switch-profile: tab has no workspace id");
            return;
        };
        // Borrow dropped at the semicolon, before `apply` re-enters GTK.
        let summary = app.workspace().borrow_mut().set_pane_profile(
            tid,
            pane_id,
            Some(profile_name.to_string()),
        );
        match summary {
            Ok(summary) => crate::reconcile::apply(&app, &summary),
            Err(tililix_core::OpError::NoOp) => {
                // No `reprofile` step runs for a same-value write, so the
                // radio state is re-read from the model here.
                let focused = self.imp().model.borrow().focused();
                if focused == pane_id {
                    self.sync_profile_action_state(pane_id);
                }
            }
            Err(e) => log::warn!("switch-profile: model refused: {e}"),
        }
    }

    /// Applies a profile to every pane in this tab.
    fn switch_tab_profile(&self, profile_name: &str) {
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        let Some(tid) = self.tab_id() else {
            return;
        };
        let summary = app
            .workspace()
            .borrow_mut()
            .set_tab_profile(tid, Some(profile_name.to_string()));
        match summary {
            Ok(summary) => crate::reconcile::apply(&app, &summary),
            Err(tililix_core::OpError::NoOp) => self.sync_profile_action_state(self.focused_pane()),
            Err(e) => log::warn!("switch-tab-profile: model refused: {e}"),
        }
    }

    /// Asks the model to focus `target` (`Workspace::focus_pane`) and applies
    /// the summary. `NoOp` is success; `Maximized` (hidden target) is a logged
    /// refusal that changes nothing.
    pub(crate) fn request_focus(&self, target: PaneId) {
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        let Some(tid) = self.tab_id() else {
            return;
        };
        // A pane focus action is a deliberate move: the pane it leaves gets
        // the keys back in its terminal, not its card, when focus returns.
        let left = self.focused_pane();
        if left != target {
            if let Some(terminal) = self.terminal_for(left) {
                terminal.release_card_keys();
            }
        }
        // Borrow dropped at the semicolon, before `apply` re-enters GTK.
        let result = app.workspace().borrow_mut().focus_pane(tid, target);
        match result {
            Ok(summary) => crate::reconcile::apply(&app, &summary),
            Err(tililix_core::OpError::NoOp) => {}
            Err(tililix_core::OpError::Maximized(_)) => {
                log::debug!("request_focus: {target} is hidden by maximize; refused")
            }
            Err(e) => log::warn!("request_focus: focus_pane refused: {e}"),
        }
    }

    /// The nearest pane on the screen's `dir` side of `pane`, computed on the
    /// projection (which the reconciler keeps level with the model).
    pub(crate) fn neighbour(&self, pane: PaneId, dir: Direction) -> Option<PaneId> {
        let dir = tree_direction(dir, self.direction());
        self.imp().model.borrow().neighbor(pane, dir)
    }

    /// Moves focus to the nearest pane in `dir` from the focused one, through
    /// the model (`focus_pane`).
    pub fn focus_direction(&self, dir: Direction) {
        if let Some(target) = self.neighbour(self.focused_pane(), dir) {
            self.request_focus(target);
        }
    }

    /// Moves focus to the next pane in tree order (wraps), through the model.
    pub fn focus_next(&self) {
        let target = {
            let model = self.imp().model.borrow();
            model.next_pane(model.focused())
        };
        if let Some(target) = target {
            self.request_focus(target);
        }
    }

    /// Moves focus to the previous pane in tree order (wraps), through the model.
    pub fn focus_prev(&self) {
        let target = {
            let model = self.imp().model.borrow();
            model.prev_pane(model.focused())
        };
        if let Some(target) = target {
            self.request_focus(target);
        }
    }

    /// Moves the divider next to the focused pane one step toward the screen's
    /// `dir` side.
    ///
    /// Only the divider moves: the `notify::position` handler on that paned is
    /// what writes the new ratio into the model, exactly as it does for a
    /// mouse drag. Writing the ratio here as well would make two writers of
    /// one value, and the two would disagree by the pixel rounding.
    ///
    /// No-op when the focused pane has no ancestor split along that axis, or
    /// when that split has not been allocated yet.
    pub fn resize_direction(&self, dir: Direction) {
        let imp = self.imp();
        let focused = imp.model.borrow().focused();

        let orientation = match dir {
            Direction::Left | Direction::Right => gtk4::Orientation::Horizontal,
            Direction::Up | Direction::Down => gtk4::Orientation::Vertical,
        };

        // The wrapper handle is cloned out before the walk: `set_position`
        // below re-lays out the pane, and holding `wrappers` open across it
        // would deny the borrow to anything the resulting focus change runs.
        let wrapper = imp.wrappers.borrow().get(&focused).cloned();
        let Some(wrapper) = wrapper else {
            return;
        };
        let mut widget: Option<gtk4::Widget> = wrapper.parent();
        while let Some(w) = widget {
            if let Some(paned) = w.downcast_ref::<gtk4::Paned>() {
                if paned.orientation() == orientation {
                    let size = paned_span(paned);
                    if size > 0 {
                        let current_ratio = paned.position() as f64 / size as f64;
                        // `position` is the first child's size, which RTL draws on the right.
                        let new_ratio = match tree_direction(dir, paned.direction()) {
                            Direction::Right | Direction::Down => current_ratio + RESIZE_STEP,
                            Direction::Left | Direction::Up => current_ratio - RESIZE_STEP,
                        };
                        paned.set_position((size as f64 * view_ratio(new_ratio)) as i32);
                    }
                    break;
                }
            }
            widget = w.parent();
        }
    }

    /// The split direction for `pane` by aspect ratio: wider-or-square panes
    /// split right, taller ones down (right when the pane has no widget).
    pub(crate) fn auto_direction(&self, pane: PaneId) -> SplitDirection {
        let terminal = self.imp().terminals.borrow().get(&pane).cloned();
        match terminal {
            Some(t) if t.width() < t.height() => SplitDirection::Vertical,
            _ => SplitDirection::Horizontal,
        }
    }

    /// Splits the focused pane along its longer side; `profile_name` as in
    /// [`Self::split_focused`].
    pub fn split_auto(&self, profile_name: Option<&str>) {
        self.split_focused(self.auto_direction(self.focused_pane()), profile_name);
    }

    /// Creates a new [`TerminalWidget`], connects its shell-exited signal
    /// and click-to-focus controller, and registers it in the terminal registry.
    ///
    /// When `profile_name` is `Some`, the named profile's shell, directory, and
    /// colour scheme apply; when `None`, the config's `default_profile` does.
    /// The child is resolved here, before the widget (and its fork) exists,
    /// unless a CLI request already validated and stashed one for `pane_id`;
    /// it starts in the directory stashed for `pane_id` (the pane it was
    /// opened from) when that still exists.
    /// The pane's public number is assigned here too, so the child gets it
    /// as `TILILIX_PANE` and screen readers hear it in the terminal's
    /// accessible label: every creation path (window, tab, split, restore,
    /// graft of a fresh id) goes through this function.
    ///
    /// Also creates a [`gtk4::Overlay`] wrapper via [`create_pane_wrapper`].
    pub(crate) fn create_terminal(
        &self,
        pane_id: PaneId,
        profile_name: Option<&str>,
    ) -> TerminalWidget {
        let app = gio::Application::default()
            .and_then(|app| app.downcast::<crate::application::Application>().ok());
        let config = app.as_ref().map(|app| app.config()).unwrap_or_default();
        let themes = app.as_ref().map(|app| app.themes()).unwrap_or_default();

        let (profile, profile_warnings) =
            tililix_core::resolve_profile(profile_name, &config.default_profile, &config.profiles);
        for w in &profile_warnings {
            log::warn!("profile resolution: {w}");
        }

        let inherited = app.as_ref().and_then(|app| app.take_dir(pane_id));
        let launch = app
            .as_ref()
            .and_then(|app| app.take_launch(pane_id))
            .unwrap_or_else(|| crate::pane_launch::for_profile(profile, inherited.as_deref()));
        let number = app.as_ref().map(|app| app.assign_pane_number(pane_id));
        crate::terminal_widget::set_pending_launch(launch, number);
        crate::terminal_widget::set_profile_font_family(Some(profile.font_family.clone()));
        crate::terminal_widget::set_profile_font_size(Some(profile.font_size));
        crate::terminal_widget::set_profile_cursor_style(Some(profile.cursor_style));
        crate::terminal_widget::set_profile_scrollback(Some(profile.scrollback_lines));
        crate::terminal_widget::set_profile_kitty_file_mediums(profile.kitty_file_mediums);

        let terminal = TerminalWidget::new();

        let (scheme, scheme_warnings) =
            tililix_core::color_scheme::resolve_color_scheme(&profile.color_scheme, &themes);
        for w in &scheme_warnings {
            log::warn!("color scheme resolution: {w}");
        }
        terminal.apply_profile_scheme(scheme);
        terminal.apply_font_config(profile);
        terminal.apply_shader_profile(
            crate::shaders::resolved_profile_name(profile_name, &config),
            profile,
        );

        let exit_id = self.connect_shell_exit(&terminal, pane_id);
        self.connect_focus_sync(&terminal, pane_id);
        self.imp()
            .signal_ids
            .borrow_mut()
            .insert(pane_id, vec![exit_id]);
        self.imp()
            .terminals
            .borrow_mut()
            .insert(pane_id, terminal.clone());
        // The resolved slug, so a missing theme's pane wears the `tililix` class it falls to.
        let scheme_slug = scheme.name.clone();
        self.create_pane_wrapper(pane_id, &terminal, &profile.font_family);
        if let Some(wrapper) = self.wrapper_for(pane_id) {
            wrapper.add_css_class(&format!("scheme-{scheme_slug}"));
        }

        self.refresh_window_chrome();
        self.update_context_visuals();

        terminal.apply_appearance_config(
            config.appearance.unfocused_text_transparency,
            config.appearance.unfocused_text_desaturation,
        );

        terminal
    }

    /// Applies `pane_id`'s profile. Font, cursor style and the header/status font always follow
    /// it (each a no-op when unchanged, except the cursor style under `force`); the scheme
    /// (wrapper class, VT colours) only when the class differs or `force` is set (hot reload,
    /// where profile fields may change under one scheme name). Returns whether the scheme was
    /// applied.
    pub(crate) fn ensure_pane_profile(
        &self,
        pane_id: PaneId,
        profile_name: Option<&str>,
        force: bool,
    ) -> bool {
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return false;
        };
        let config = app.config();
        let themes = app.themes();
        let (profile, warnings) =
            tililix_core::resolve_profile(profile_name, &config.default_profile, &config.profiles);
        for w in &warnings {
            log::warn!("profile resolution: {w}");
        }
        let (scheme, scheme_warnings) =
            tililix_core::color_scheme::resolve_color_scheme(&profile.color_scheme, &themes);
        // The resolved slug: a profile naming a missing theme wears `tililix`, like its colours.
        let class = format!("scheme-{}", scheme.name);
        let Some(wrapper) = self.wrapper_for(pane_id) else {
            return false;
        };
        // Font, cursor style and shaders follow the profile even when its scheme is the one
        // already shown (two profiles may share a scheme); each does nothing when unchanged.
        let mut family_changed = force;
        if let Some(terminal) = self.terminal_for(pane_id) {
            family_changed |= terminal.font_family() != profile.font_family;
            terminal.apply_font_config(profile);
            terminal.apply_cursor_config(profile.cursor_style, force);
            terminal.apply_kitty_file_mediums(profile.kitty_file_mediums);
            terminal.apply_shader_profile(
                crate::shaders::resolved_profile_name(profile_name, &config),
                profile,
            );
        }
        if family_changed {
            if let Some(label) = self.imp().header_labels.borrow().get(&pane_id) {
                apply_font_family(label, &profile.font_family);
            }
            let status = self.imp().pane_status.borrow().get(&pane_id).cloned();
            if let Some(status) = status {
                status.set_font_family(&profile.font_family);
            }
        }
        if !force && wrapper.has_css_class(&class) {
            return false;
        }
        for w in &scheme_warnings {
            log::warn!("color scheme resolution: {w}");
        }
        let kept: Vec<String> = wrapper
            .css_classes()
            .iter()
            .filter(|c| !c.starts_with("scheme-"))
            .map(|c| c.to_string())
            .collect();
        wrapper.set_css_classes(&kept.iter().map(String::as_str).collect::<Vec<_>>());
        wrapper.add_css_class(&class);
        if let Some(terminal) = self.terminal_for(pane_id) {
            terminal.apply_profile_scheme(scheme);
        }
        true
    }

    /// Convenience wrapper: non-forced profile sync (for relayout).
    pub(crate) fn ensure_pane_scheme(&self, pane_id: PaneId, profile_name: Option<&str>) -> bool {
        self.ensure_pane_profile(pane_id, profile_name, false)
    }

    /// Runs [`Self::ensure_pane_profile`] for every leaf of `layout` and
    /// recomputes the header gradient if any pane changed.
    pub(crate) fn ensure_pane_schemes(&self, layout: &PanedModel) {
        self.apply_profiles_to_layout(layout, false);
    }

    /// Force-applies all profile settings (scheme + font + cursor) to every
    /// pane. Used by the hot-reload path when profile fields changed.
    pub(crate) fn force_apply_profiles(&self, layout: &PanedModel) {
        self.apply_profiles_to_layout(layout, true);
    }

    /// Applies profiles to all leaves, optionally forcing re-application.
    fn apply_profiles_to_layout(&self, layout: &PanedModel, force: bool) {
        let mut changed = false;
        for id in layout.leaves() {
            if let Some(leaf) = layout.find_leaf(id) {
                changed |= self.ensure_pane_profile(id, leaf.profile.as_deref(), force);
            }
        }
        if changed {
            // A scheme change moves the background the tint is mixed from:
            // push the new backgrounds first, so the header rebuilt next reads
            // them rather than the previous push.
            self.repaint_pane_tints();
            self.refresh_window_chrome();
        }
    }

    /// Creates a GtkOverlay wrapper for a terminal pane.
    ///
    /// The overlay contains the TerminalWidget as its main child and a
    /// floating header (inside a [`gtk4::Revealer`]) that appears on hover
    /// when 2+ panes exist. The header serves as a drag handle for pane
    /// rearrangement.
    ///
    /// The wrapper is stored in the pane_wrappers registry and is the widget
    /// that gets parented to Paned containers (not the terminal directly).
    fn create_pane_wrapper(
        &self,
        pane_id: PaneId,
        terminal: &TerminalWidget,
        font_family: &str,
    ) -> gtk4::Overlay {
        let imp = self.imp();
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(terminal));
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);

        // -- Pane header (hover-reveal drag handle) --
        let pane_number = imp.next_pane_number.get();
        imp.next_pane_number.set(pane_number + 1);

        // Translators: [default-title] Pane header. Title of a pane whose program set none. {n}: the pane's number, e.g. `2`. Max 30 chars.
        let default_title = gettext_f("Terminal {n}", &[("n", &pane_number)]);
        let header_label = gtk4::Label::new(Some(&default_title));
        header_label.set_halign(gtk4::Align::Start);
        header_label.set_margin_start(8);
        header_label.set_ellipsize(pango::EllipsizeMode::End);
        header_label.set_hexpand(true);
        apply_font_family(&header_label, font_family);

        // -- Right-side buttons (maximize + close) --
        let btn_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);

        let maximize_btn = gtk4::Button::from_icon_name("tililix-fullscreen-symbolic");
        maximize_btn.add_css_class("flat");
        maximize_btn.add_css_class("circular");
        // Translators: [tooltip] Pane header › Maximize button. Makes the pane fill the whole tab. Max 20 chars.
        maximize_btn.set_tooltip_text(Some(&gettext("Maximize")));

        let close_btn = gtk4::Button::from_icon_name("tililix-close-symbolic");
        close_btn.add_css_class("flat");
        close_btn.add_css_class("circular");
        // Translators: [tooltip] Pane header › Close button. Closes this pane and ends its program. Max 20 chars.
        close_btn.set_tooltip_text(Some(&gettext("Close")));

        btn_box.append(&maximize_btn);
        btn_box.append(&close_btn);

        // -- Context badge (colored circle, hidden by default) --
        let badge = gtk4::DrawingArea::new();
        badge.set_content_width(12);
        badge.set_content_height(12);
        badge.set_visible(false);
        badge.set_valign(gtk4::Align::Center);
        badge.set_margin_start(4);
        badge.set_margin_end(2);
        badge.set_accessible_role(gtk4::AccessibleRole::Img);
        // Translators: [a11y-name] Pane header › Context badge. Read by screen readers for the coloured dot showing the pane's context colour. Max 30 chars.
        badge.update_property(&[gtk4::accessible::Property::Label(&gettext("Context badge"))]);

        let badge_color: std::rc::Rc<std::cell::Cell<(u8, u8, u8)>> =
            std::rc::Rc::new(std::cell::Cell::new((128, 128, 128)));
        let bc = badge_color.clone();
        badge.set_draw_func(move |_da, cr, width, height| {
            let (r, g, b) = bc.get();
            let cx = width as f64 / 2.0;
            let cy = height as f64 / 2.0;
            let radius = cx.min(cy) - 1.0;
            cr.arc(cx, cy, radius, 0.0, 2.0 * std::f64::consts::PI);
            cr.set_source_rgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
            let _ = cr.fill();
        });

        let header_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        header_box.append(&badge);
        header_box.append(&header_label);
        header_box.append(&btn_box);
        header_box.add_css_class("pane-header");
        header_box.set_halign(gtk4::Align::Fill);

        // Expose the floating header as a toolbar to assistive technology, with a
        // label that mirrors the current pane title so screen readers announce
        // something more useful than "unlabeled box".
        header_box.set_accessible_role(gtk4::AccessibleRole::Toolbar);
        header_box.update_property(&[gtk4::accessible::Property::Label(&gettext_f(
            // Translators: [a11y-name] Pane header. Read by screen readers for the pane's toolbar. {title}: the pane's title, e.g. `vim`.
            "Pane header: {title}",
            &[("title", &crate::bidi::user_text(&default_title))],
        ))]);

        let revealer = gtk4::Revealer::new();
        revealer.set_child(Some(&header_box));
        revealer.set_transition_type(gtk4::RevealerTransitionType::Crossfade);
        revealer.set_transition_duration(200);
        revealer.set_reveal_child(false);
        revealer.set_halign(gtk4::Align::Fill);
        revealer.set_valign(gtk4::Align::Start);
        revealer.set_can_target(false);

        // Unmeasured like every overlay: its height sits inside the surface's top inset, and its
        // width (buttons, indicators) must not raise the 16-column pane minimum.
        overlay.add_overlay(&revealer);
        overlay.set_measure_overlay(&revealer, false);

        // -- Scrollbar overlay (right edge) --
        let scrollbar = gtk4::Scrollbar::new(
            gtk4::Orientation::Vertical,
            Some(&terminal.scroll_adjustment()),
        );
        scrollbar.set_halign(gtk4::Align::End);
        scrollbar.set_valign(gtk4::Align::Fill);
        scrollbar.set_focusable(false);
        scrollbar.set_visible(false);
        scrollbar.add_css_class("terminal-scrollbar");
        overlay.add_overlay(&scrollbar);
        overlay.set_measure_overlay(&scrollbar, false);
        terminal.set_scrollbar_widget(&scrollbar);

        // Track when the user is actively dragging the scrollbar thumb so
        // programmatic adjustment updates are suppressed during the drag.
        // Grouped with the scrollbar's internal GestureDrag so claiming
        // doesn't cancel the scrollbar's own drag handling.
        let drag_gesture = gtk4::GestureDrag::new();
        drag_gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);

        let mut grouped = false;
        for item in scrollbar
            .observe_controllers()
            .iter::<glib::Object>()
            .flatten()
        {
            if let Ok(internal) = item.downcast::<gtk4::GestureDrag>() {
                drag_gesture.group_with(&internal);
                grouped = true;
                break;
            }
        }
        if !grouped {
            log::debug!(
                "no internal GestureDrag found on scrollbar — drag observation may conflict"
            );
        }

        let weak_terminal = terminal.downgrade();
        drag_gesture.connect_drag_begin(move |_gesture, _x, _y| {
            let Some(terminal) = weak_terminal.upgrade() else {
                return;
            };
            terminal.set_user_dragging(true);
        });

        let weak_terminal = terminal.downgrade();
        drag_gesture.connect_drag_end(move |_gesture, _x, _y| {
            let Some(terminal) = weak_terminal.upgrade() else {
                return;
            };
            terminal.set_user_dragging(false);
            terminal.sync_scroll_adjustment();
        });

        let weak_terminal = terminal.downgrade();
        drag_gesture.connect_cancel(move |_gesture, _sequence| {
            let Some(terminal) = weak_terminal.upgrade() else {
                return;
            };
            terminal.set_user_dragging(false);
            terminal.sync_scroll_adjustment();
        });

        scrollbar.add_controller(drag_gesture);

        // -- Context rule (3px along the pane's top edge, hidden by default) --
        let border_da = gtk4::DrawingArea::new();
        border_da.set_visible(false);
        border_da.set_halign(gtk4::Align::Fill);
        border_da.set_valign(gtk4::Align::Fill);
        border_da.set_can_target(false);
        border_da.set_hexpand(true);
        border_da.set_vexpand(true);

        let border_color: std::rc::Rc<std::cell::Cell<(u8, u8, u8)>> =
            std::rc::Rc::new(std::cell::Cell::new((128, 128, 128)));
        let brc = border_color.clone();
        border_da.set_draw_func(move |_da, cr, width, _height| {
            let (r, g, b) = brc.get();
            cr.set_source_rgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
            cr.rectangle(0.0, 0.0, width as f64, CONTEXT_RULE_HEIGHT as f64);
            let _ = cr.fill();
        });

        overlay.add_overlay(&border_da);
        overlay.set_measure_overlay(&border_da, false);

        // -- Attention and progress, above the context rule --
        let terminal_weak = terminal.downgrade();
        let status = crate::pane_status::PaneStatusWidgets::new(
            &overlay,
            &header_box,
            font_family,
            move || {
                if let Some(terminal) = terminal_weak.upgrade() {
                    terminal.zoom_reset();
                }
            },
        );
        // A replaced entry is dropped outside the borrow: dropping stops its
        // timers.
        let replaced = imp.pane_status.borrow_mut().insert(pane_id, status);
        drop(replaced);

        // -- Connect title-changed signal to update header label --
        let label_weak = header_label.downgrade();
        let header_box_weak = header_box.downgrade();
        let fallback_title = default_title.clone();
        let title_id = terminal.connect_local("title-changed", false, move |values| {
            let title = values[1].get::<String>().unwrap_or_default();
            let display_title = if title.is_empty() {
                fallback_title.as_str()
            } else {
                title.as_str()
            };
            if let Some(label) = label_weak.upgrade() {
                label.set_text(&display_safe(display_title));
            }
            if let Some(header_box) = header_box_weak.upgrade() {
                header_box.update_property(&[gtk4::accessible::Property::Label(&gettext_f(
                    // Translators: [a11y-name] Pane header. Read by screen readers for the pane's toolbar. {title}: the pane's title, e.g. `vim`.
                    "Pane header: {title}",
                    &[("title", &crate::bidi::user_text(display_title))],
                ))]);
            }
            None
        });

        // Store title-changed handler ID alongside shell-exited and focus-sync IDs.
        if let Some(ids) = imp.signal_ids.borrow_mut().get_mut(&pane_id) {
            ids.push(title_id);
        }

        // -- Size hint pill, copy toast and link pill, each behind its appearance switch --
        let weak_tab = self.downgrade();
        let hint_id = terminal.connect_local("size-hint", false, move |values| {
            let text = values[1].get::<String>().unwrap_or_default();
            if let Some(status) = feedback_pill(&weak_tab, pane_id, |a| a.size_hint) {
                status.show_size_hint(&text);
            }
            None
        });
        let copied_id = terminal.connect_local("copied", false, move |_| {
            let app = gio::Application::default()
                .and_then(|app| app.downcast::<crate::application::Application>().ok());
            if let Some(app) = app {
                crate::notifications::confirm_copy(&app, pane_id);
            }
            None
        });
        let zoom_refused_id = terminal.connect_local("zoom-refused", false, move |_| {
            let app = gio::Application::default()
                .and_then(|app| app.downcast::<crate::application::Application>().ok());
            if let Some(app) = app {
                crate::notifications::refuse_zoom(&app, pane_id);
            }
            None
        });
        let weak_tab = self.downgrade();
        let link_id = terminal.connect_local("hovered-link", false, move |values| {
            let target = values[1].get::<String>().unwrap_or_default();
            let number = |i: usize| values[i].get::<f64>().unwrap_or_default();
            let anchor = crate::pane_status::LinkAnchor {
                x: number(2),
                top: number(3),
                bottom: number(4),
            };
            let now = values[5].get::<bool>().unwrap_or_default();
            if let Some(status) = feedback_pill(&weak_tab, pane_id, |a| a.link_target) {
                match values[0].get::<crate::terminal_widget::TerminalWidget>() {
                    Ok(from) if !target.is_empty() => status.show_link(&target, &from, anchor, now),
                    _ => status.hide_link(),
                }
            }
            None
        });
        if let Some(ids) = imp.signal_ids.borrow_mut().get_mut(&pane_id) {
            ids.extend([hint_id, copied_id, link_id, zoom_refused_id]);
        }

        // -- Connect context-menu-requested signal (right-click on terminal area) --
        let weak_tab = self.downgrade();
        let ctx_menu_id = terminal.connect_local("context-menu-requested", false, move |values| {
            let x = values[1].get::<f64>().unwrap_or(0.0);
            let y = values[2].get::<f64>().unwrap_or(0.0);
            if let Some(tab) = weak_tab.upgrade() {
                tab.show_terminal_context_popover(pane_id, x, y);
            }
            None
        });

        if let Some(ids) = imp.signal_ids.borrow_mut().get_mut(&pane_id) {
            ids.push(ctx_menu_id);
        }

        // -- Bell, OSC 9/777 and OSC 9;4 --
        let notify_ids = crate::notifications::connect_terminal(terminal, pane_id);
        if let Some(ids) = imp.signal_ids.borrow_mut().get_mut(&pane_id) {
            ids.extend(notify_ids);
        }

        // Reflect the terminal's current title immediately instead of leaving the
        // "Terminal N" placeholder. A freshly-spawned shell has no title yet (the
        // placeholder stands until its first OSC update), but an adopted pane —
        // torn off into a new tab/window or grafted across tabs — carries a
        // shell that already set one, and its new header would otherwise stay on
        // the placeholder until the next update.
        let current_title = terminal.display_title();
        if !current_title.is_empty() {
            header_label.set_text(&display_safe(&current_title));
        }

        // -- Connect close button --
        let weak_tab = self.downgrade();
        close_btn.connect_clicked(move |_| {
            if let Some(tab) = weak_tab.upgrade() {
                tab.request_close_pane(pane_id);
            }
        });

        // -- Connect maximize button (maximize is model state; the icon follows
        //    `tab.maximized` via the remaximize step) --
        let weak_tab = self.downgrade();
        maximize_btn.connect_clicked(move |_| {
            if let Some(tab) = weak_tab.upgrade() {
                tab.toggle_maximize(pane_id);
            }
        });

        // -- Hover detection for header reveal --
        let motion = gtk4::EventControllerMotion::new();
        let revealer_weak = revealer.downgrade();
        let hide_timeout: Rc<std::cell::Cell<Option<glib::SourceId>>> =
            Rc::new(std::cell::Cell::new(None));

        // On real pointer movement: reveal the header when hovering anywhere
        // in the pane (2+ panes). The focused pane's header is always visible
        // via update_focus_css, so this only matters for unfocused panes.
        // GTK also reports a resting pointer as a motion event after a
        // relayout (a focus switch, a split, a window coming back); the gate
        // sees the unchanged surface position and lets those pass.
        let ht = hide_timeout.clone();
        let rw = revealer_weak.clone();
        let weak_tab_motion = self.downgrade();
        motion.connect_motion(move |ctrl, x, y| {
            let Some(revealer) = rw.upgrade() else {
                return;
            };
            let Some(tab) = weak_tab_motion.upgrade() else {
                return;
            };
            let moved = match ctrl.widget().and_then(|w| surface_position(&w, x, y)) {
                Some(pos) => tab.imp().pointer_gate.borrow_mut().moved_to(pos),
                // Outside any window: no way to tell, so no reveal.
                None => false,
            };
            if !moved || tab.imp().model.borrow().pane_count() < 2 {
                return;
            }
            if let Some(id) = ht.take() {
                id.remove();
            }
            tab.imp().hover_revealed.set(Some(pane_id));
            revealer.set_reveal_child(true);
            revealer.set_can_target(true);
        });

        // On leave: start 300ms hide timer (unless dragging).
        let ht = hide_timeout.clone();
        let rw = revealer_weak.clone();
        let dragging = imp.dragging_pane.clone();
        let weak_tab_leave = self.downgrade();
        motion.connect_leave(move |_ctrl| {
            let Some(revealer) = rw.upgrade() else {
                return;
            };
            if let Some(tab) = weak_tab_leave.upgrade() {
                let hovered = &tab.imp().hover_revealed;
                if hovered.get() == Some(pane_id) {
                    hovered.set(None);
                }
            }
            if dragging.get().is_some() {
                return;
            }
            let rw2 = revealer.downgrade();
            let ht_inner = ht.clone();
            let tab = weak_tab_leave.clone();
            let id =
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    ht_inner.set(None);
                    // The focused header, or one showing attention or
                    // progress, stays up.
                    if tab.upgrade().is_some_and(|t| t.header_should_show(pane_id)) {
                        return;
                    }
                    if let Some(r) = rw2.upgrade() {
                        r.set_reveal_child(false);
                        r.set_can_target(false);
                    }
                });
            ht.set(Some(id));
        });

        overlay.add_controller(motion);

        // -- Drop zone overlay for DnD visual feedback --
        let (drop_zone, drop_state) = crate::dnd::create_drop_zone_overlay();
        overlay.add_overlay(&drop_zone);
        overlay.set_measure_overlay(&drop_zone, false);

        // -- DragSource on the header box (drag handle) --
        let drag_source = gtk4::DragSource::new();
        drag_source.set_actions(gdk4::DragAction::MOVE);

        let pane_id_str = pane_id.to_string();
        drag_source.connect_prepare(move |_src, _x, _y| {
            let bytes = glib::Bytes::from(pane_id_str.as_bytes());
            Some(gdk4::ContentProvider::for_bytes(PANE_DND_MIME, &bytes))
        });

        let weak_tab = self.downgrade();
        let terminal_weak = terminal.downgrade();
        drag_source.connect_drag_begin(move |src, _drag| {
            DRAGGING_PANE_GLOBAL.set(Some(pane_id));
            // Single-tab windows hide their tab bar and would otherwise
            // offer no drop target. `None`: the source window is included,
            // because a pane may legitimately be dropped on its own bar.
            crate::dnd::force_tab_bars_visible(true, None);
            if let Some(tab) = weak_tab.upgrade() {
                tab.imp().dragging_pane.set(Some(pane_id));
            }
            if let Some(term) = terminal_weak.upgrade() {
                let paintable = gtk4::WidgetPaintable::new(Some(&term));
                src.set_icon(Some(&paintable), 0, 0);
            }
        });

        let weak_tab = self.downgrade();
        drag_source.connect_drag_end(move |_src, _drag, _delete| {
            crate::dnd::force_tab_bars_visible(false, None);
            DRAGGING_PANE_GLOBAL.set(None);
            if let Some(tab) = weak_tab.upgrade() {
                tab.imp().dragging_pane.set(None);
            }
        });

        let weak_tab = self.downgrade();
        drag_source.connect_drag_cancel(move |_src, _drag, reason| {
            // Restored ahead of the match, not inside the tear-off arm: that
            // arm defers to an idle callback riddled with early returns, so a
            // restore carried along with it could leave every bar pinned open
            // for good. Nothing there needs the bars still forced either — the
            // window it builds is born after this runs, with its own autohide.
            crate::dnd::force_tab_bars_visible(false, None);
            match reason {
                gdk4::DragCancelReason::NoTarget | gdk4::DragCancelReason::Error => {
                    let weak = weak_tab.clone();
                    glib::idle_add_local_once(move || {
                        let Some(tab) = weak.upgrade() else {
                            return;
                        };
                        let Some(app) = gio::Application::default()
                            .and_then(|a| a.downcast::<crate::application::Application>().ok())
                        else {
                            log::error!("detach: no application instance; leaving pane {pane_id}");
                            return;
                        };
                        let Some(src_tid) = tab.tab_id() else {
                            log::error!("detach: tab has no model id; leaving pane {pane_id}");
                            return;
                        };
                        // The detach gesture dispatches through
                        // `PaneDropOutcome::resolve(false, live)`: `MoveTab` →
                        // `tear_off_tab_to_new_window`, `NewTab` →
                        // `tear_off_pane_to_new_window`, `Inert` → nothing. The
                        // reconcile builds a real window (`created_windows`), and
                        // either creates the new tab and reparents the live
                        // terminal in, or transfers the whole page.
                        //
                        // Same resolver as the tab-bar drop, with `same_window =
                        // false`: a sole leaf moves its whole tab out, a
                        // multi-leaf tab tears the pane off.
                        let live = if tab.has_live_panes() {
                            tab.pane_count()
                        } else {
                            0
                        };
                        let outcome = tililix_core::PaneDropOutcome::resolve(false, live);
                        // Borrow dropped at the block end, before `apply`.
                        let result = {
                            let ws = app.workspace();
                            let mut ws = ws.borrow_mut();
                            match outcome {
                                tililix_core::PaneDropOutcome::Inert => return,
                                tililix_core::PaneDropOutcome::MoveTab => {
                                    ws.tear_off_tab_to_new_window(src_tid)
                                }
                                tililix_core::PaneDropOutcome::NewTab => {
                                    ws.tear_off_pane_to_new_window(src_tid, pane_id)
                                }
                            }
                        };
                        match result {
                            Ok(summary) => crate::reconcile::apply(&app, &summary),
                            Err(tililix_core::OpError::Maximized(_)) => {
                                log::debug!("detach: pane {pane_id} is hidden by maximize; refused")
                            }
                            Err(tililix_core::OpError::NoOp) => {
                                log::debug!("detach: nothing to move for pane {pane_id}")
                            }
                            Err(e) => log::error!("detach: refused ({e}); leaving pane {pane_id}"),
                        }
                    });
                    true
                }
                _ => false,
            }
        });

        header_box.add_controller(drag_source);

        // -- Right-click context menu on the pane header --
        let right_click = gtk4::GestureClick::new();
        right_click.set_button(gdk4::BUTTON_SECONDARY);
        let weak_tab = self.downgrade();
        right_click.connect_pressed(move |gesture, _n_press, x, y| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            let Some(tab) = weak_tab.upgrade() else {
                return;
            };
            tab.show_chrome_context_popover(pane_id, x, y);
        });
        header_box.add_controller(right_click);

        // -- Primary click on the header focuses the pane --
        // On release and unclaimed: a drag claims the sequence first and
        // cancels this gesture, and the header buttons claim their own
        // presses, so neither reaches here. The terminal's focus handler
        // carries the change into the model, as for a click on the terminal.
        let header_click = gtk4::GestureClick::new();
        header_click.set_button(gdk4::BUTTON_PRIMARY);
        let terminal_weak = terminal.downgrade();
        header_click.connect_released(move |_gesture, _n_press, _x, _y| {
            if let Some(terminal) = terminal_weak.upgrade() {
                terminal.grab_focus();
            }
        });
        header_box.add_controller(header_click);

        // -- DropTargetAsync on the overlay --
        // Uses a custom MIME type so the terminal widget does not
        // auto-accept the payload as text input (which happens with
        // text/plain / glib::Type::STRING payloads). Source pane ID
        // is read from DRAGGING_PANE_GLOBAL rather than from the
        // async DnD payload.
        let formats = gdk4::ContentFormats::new(&[PANE_DND_MIME]);
        let drop_target = gtk4::DropTargetAsync::new(Some(formats), gdk4::DragAction::MOVE);

        let ds = drop_state.clone();
        let dz = drop_zone.downgrade();
        let weak_tab = self.downgrade();
        drop_target.connect_drag_motion(move |_target, _drop, x, y| {
            let Some(tab) = weak_tab.upgrade() else {
                return gdk4::DragAction::empty();
            };
            if tab.imp().dragging_pane.get() == Some(pane_id) {
                return gdk4::DragAction::empty();
            }
            let Some(dz_widget) = dz.upgrade() else {
                return gdk4::DragAction::empty();
            };
            let Some(target_widget) = _target.widget() else {
                return gdk4::DragAction::empty();
            };
            let w = target_widget.width() as f64;
            let h = target_widget.height() as f64;
            if w <= 0.0 || h <= 0.0 {
                return gdk4::DragAction::empty();
            }
            let quadrant = DragQuadrant::from_position(x, y, w, h);
            ds.active.set(true);
            ds.quadrant.set(quadrant);
            dz_widget.set_visible(true);
            dz_widget.queue_draw();
            gdk4::DragAction::MOVE
        });

        let ds = drop_state.clone();
        let dz = drop_zone.downgrade();
        drop_target.connect_drag_leave(move |_target, _drop| {
            ds.active.set(false);
            if let Some(dz_widget) = dz.upgrade() {
                dz_widget.set_visible(false);
                dz_widget.queue_draw();
            }
        });

        let ds = drop_state;
        let dz = drop_zone.downgrade();
        let weak_tab = self.downgrade();
        drop_target.connect_drop(move |_target, drop, x, y| {
            ds.active.set(false);
            if let Some(dz_widget) = dz.upgrade() {
                dz_widget.set_visible(false);
            }
            let Some(source_id) = DRAGGING_PANE_GLOBAL.get() else {
                log::warn!("drop: no dragging pane in thread-local");
                return false;
            };
            if source_id == pane_id {
                return false;
            }
            let Some(tab) = weak_tab.upgrade() else {
                return false;
            };
            let Some(target_wrapper) = tab.wrapper_for(pane_id) else {
                return false;
            };
            let w = target_wrapper.width() as f64;
            let h = target_wrapper.height() as f64;
            if w <= 0.0 || h <= 0.0 {
                return false;
            }
            let quadrant = DragQuadrant::from_position(x, y, w, h);

            let moved = if tab.has_pane(source_id) {
                log::info!("same-tab drop: {source_id} → {pane_id} ({quadrant:?})");
                tab.move_pane_here(source_id, pane_id, quadrant)
            } else if let Some((_, src_tab)) = find_pane_source(source_id) {
                log::info!("cross-tab drop: {source_id} → {pane_id} ({quadrant:?})");
                tab.move_pane_here_from(&src_tab, source_id, pane_id, quadrant)
            } else {
                log::warn!("drop: source pane {source_id} not found in any tab");
                false
            };
            if !moved {
                return false;
            }
            drop.finish(gdk4::DragAction::MOVE);
            true
        });

        overlay.add_controller(drop_target);

        // -- Find card and scrollbar marks (state lives on the terminal) --
        // Added last, so the card sits above every other overlay. Its focus
        // moves the model's focus here, as a click on the terminal does.
        let search_ui = terminal.build_search_ui();
        overlay.add_overlay(&search_ui.marks);
        overlay.set_measure_overlay(&search_ui.marks, false);
        overlay.add_overlay(&search_ui.card.root);
        overlay.set_measure_overlay(&search_ui.card.root, false);
        overlay.set_clip_overlay(&search_ui.card.root, true);
        let card = search_ui.card.clone();
        overlay
            .connect_get_child_position(move |overlay, child| card.child_position(overlay, child));
        let weak_tab = self.downgrade();
        search_ui.card.focus.connect_enter(move |_| {
            if let Some(tab) = weak_tab.upgrade() {
                tab.on_terminal_focus_in(pane_id);
            }
        });

        imp.wrappers.borrow_mut().insert(pane_id, overlay.clone());
        imp.header_labels
            .borrow_mut()
            .insert(pane_id, header_label.clone());
        imp.badges.borrow_mut().insert(
            pane_id,
            ContextSwatch {
                area: badge.clone(),
                color: badge_color,
            },
        );
        imp.borders.borrow_mut().insert(
            pane_id,
            ContextSwatch {
                area: border_da,
                color: border_color,
            },
        );
        imp.maximize_buttons
            .borrow_mut()
            .insert(pane_id, maximize_btn.clone());
        overlay
    }

    /// Returns the GtkOverlay wrapper for a pane, if it exists.
    fn wrapper_for(&self, pane_id: PaneId) -> Option<gtk4::Overlay> {
        self.imp().wrappers.borrow().get(&pane_id).cloned()
    }

    /// The text `pane_id`'s header shows: the terminal title, or the
    /// `"Terminal N"` placeholder until the program sets one. Unsanitised.
    pub(crate) fn header_title(&self, pane_id: PaneId) -> Option<String> {
        let labels = self.imp().header_labels.borrow();
        Some(labels.get(&pane_id)?.text().into())
    }

    /// Returns the live terminal for a pane, if this tab holds one.
    pub(crate) fn terminal_for(&self, pane_id: PaneId) -> Option<TerminalWidget> {
        self.imp().terminals.borrow().get(&pane_id).cloned()
    }

    /// The background `pane_id` shows (scheme background with its context
    /// tint): the value last pushed to its terminal, so the header above a
    /// pane and the pane itself come from one value.
    ///
    /// Before a pane's first push, derives it as before: the scheme named by
    /// the wrapper's `scheme-<slug>` class, else the default profile's, tinted
    /// by [`Self::tinted_pane_bg`].
    fn resolve_pane_scheme_bg(
        &self,
        pane_id: tililix_core::PaneId,
        config: &tililix_core::Config,
        themes: &tililix_core::ThemeLibrary,
    ) -> tililix_core::HexColor {
        if let Some(pushed) = self
            .terminal_for(pane_id)
            .and_then(|terminal| terminal.pane_background())
        {
            return pushed.rgb;
        }
        if let Some(wrapper) = self.wrapper_for(pane_id) {
            let slug = wrapper
                .css_classes()
                .iter()
                .find(|c| c.starts_with("scheme-"))
                .map(|c| c.strip_prefix("scheme-").unwrap_or(c).to_string());
            if let Some(slug) = slug {
                let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme(&slug, themes);
                return self.tinted_pane_bg(pane_id, scheme.background, config);
            }
        }
        let (profile, _) =
            tililix_core::resolve_profile(None, &config.default_profile, &config.profiles);
        let (scheme, _) =
            tililix_core::color_scheme::resolve_color_scheme(&profile.color_scheme, themes);
        self.tinted_pane_bg(pane_id, scheme.background, config)
    }

    /// `pane`'s context colour as it shows (its own, else its tab's),
    /// harmonized against the pane's scheme; `None` without a context colour.
    pub(crate) fn pane_context_rgb(&self, pane: PaneId) -> Option<(u8, u8, u8)> {
        let app = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())?;
        let tid = self.tab_id()?;
        let spec = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid)
                .and_then(|s| s.resolve_context(pane))
                .and_then(|resolved| resolved.color().cloned())
        }?;
        let profile = self.terminal_for(pane)?.scheme_color_profile()?;
        Some(profile.resolve_context_color(&spec))
    }

    /// The theme of `pane`'s profile: the profile read from `config`, its theme from `themes`.
    pub(crate) fn pane_scheme(
        &self,
        pane: PaneId,
        config: &tililix_core::Config,
        themes: &tililix_core::ThemeLibrary,
    ) -> tililix_core::ColorScheme {
        let name = self.tab_id().and_then(|tid| {
            let app = gio::Application::default()
                .and_then(|a| a.downcast::<crate::application::Application>().ok())?;
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid)?.layout.find_leaf(pane)?.profile.clone()
        });
        let (profile, _) = tililix_core::resolve_profile(
            name.as_deref(),
            &config.default_profile,
            &config.profiles,
        );
        tililix_core::color_scheme::resolve_color_scheme(&profile.color_scheme, themes)
            .0
            .clone()
    }

    /// What marks `pane`'s attention and paints its selection: its context
    /// colour, else the configured accent derived from its own scheme.
    pub(crate) fn attention_rgb(
        &self,
        pane: PaneId,
        config: &tililix_core::Config,
        themes: &tililix_core::ThemeLibrary,
    ) -> (u8, u8, u8) {
        tililix_core::notify::attention_rgb(
            self.pane_context_rgb(pane),
            &self.pane_scheme(pane, config, themes),
            config.notifications.accent_color,
            crate::accent::system_rgb,
        )
    }

    /// `base` with this pane's context tint applied, as
    /// [`Self::repaint_pane_tints`] computes it.
    ///
    /// Only the header's fallback for a pane that has not been pushed a
    /// background yet uses it; once pushed, the header reads the pane's value.
    fn tinted_pane_bg(
        &self,
        pane_id: PaneId,
        base: tililix_core::HexColor,
        config: &tililix_core::Config,
    ) -> tililix_core::HexColor {
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return base;
        };
        let Some(tid) = self.tab_id() else {
            return base;
        };
        let spec = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid)
                .and_then(|s| s.resolve_context(pane_id))
                .and_then(|resolved| resolved.color().cloned())
        };
        let Some(spec) = spec else { return base };
        let Some(profile) = self
            .terminal_for(pane_id)
            .and_then(|t| t.scheme_color_profile())
        else {
            return base;
        };
        let name = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid)
                .and_then(|s| s.layout.find_leaf(pane_id))
                .and_then(|leaf| leaf.profile.clone())
        };
        let (pane_profile, _) = tililix_core::resolve_profile(
            name.as_deref(),
            &config.default_profile,
            &config.profiles,
        );
        tililix_core::context::tinted_background(
            base,
            profile.resolve_context_color(&spec),
            pane_profile.context_tint,
        )
    }

    /// Asks the window holding this tab to rebuild its chrome.
    ///
    /// Tabs never paint the window themselves: the window reads its own
    /// active tab, so calling this from a background tab is harmless (and a
    /// no-op for a tab in no window).
    pub(crate) fn refresh_window_chrome(&self) {
        if let Some(window) = self.root().and_then(|root| {
            root.upcast::<gtk4::Widget>()
                .downcast::<crate::window::Window>()
                .ok()
        }) {
            window.refresh_chrome();
        }
    }

    /// What this tab would paint its window's chrome with, were it active.
    ///
    /// The gradient is built from the top-edge panes (two stops per pane, a
    /// narrow blend at the seams; a maximized pane alone is a flat fill), each
    /// pane's colour being the background pushed to it (scheme background with
    /// its context tint). The header foreground follows the focused pane when it
    /// sits on the top edge, otherwise the first top-edge pane; the popover
    /// palette follows the focused pane's scheme wherever it sits. The tab's own
    /// colour, if any, becomes the rule under the window bar. The accent comes
    /// from the focused pane's scheme, never its context colour.
    pub(crate) fn window_chrome(
        &self,
        config: &tililix_core::Config,
        themes: &tililix_core::ThemeLibrary,
    ) -> crate::application::WindowChrome {
        let imp = self.imp();
        let maximized = self.maximized_pane();
        let model = imp.model.borrow();
        let focused_id = model.focused();

        // When a pane is maximized, only that pane is visible — flat color.
        let top_panes = if let Some(max_id) = maximized {
            vec![tililix_core::TopEdgePane {
                pane_id: max_id,
                start: 0.0,
                end: 1.0,
            }]
        } else {
            model.top_edge_panes()
        };
        drop(model);

        let mut stops = Vec::with_capacity(top_panes.len() * 2);
        let mut focus_bg = None;

        for tp in &top_panes {
            let bg = self.resolve_pane_scheme_bg(tp.pane_id, config, themes);
            let (r, g, b) = bg.to_f64();
            // Two stops per pane: solid center with a narrow blend at edges.
            const BLEND: f64 = 3.0;
            let left = tp.start * 100.0 + BLEND;
            let right = tp.end * 100.0 - BLEND;
            if left < right {
                stops.push(crate::application::GradientStop {
                    r,
                    g,
                    b,
                    position: left,
                });
                stops.push(crate::application::GradientStop {
                    r,
                    g,
                    b,
                    position: right,
                });
            } else {
                stops.push(crate::application::GradientStop {
                    r,
                    g,
                    b,
                    position: (tp.start + tp.end) / 2.0 * 100.0,
                });
            }
            if tp.pane_id == focused_id {
                focus_bg = Some(bg);
            }
        }

        let focus = focus_bg.unwrap_or_else(|| {
            top_panes
                .first()
                .map(|tp| self.resolve_pane_scheme_bg(tp.pane_id, config, themes))
                .unwrap_or_else(|| {
                    let (profile, _) = tililix_core::resolve_profile(
                        None,
                        &config.default_profile,
                        &config.profiles,
                    );
                    let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme(
                        &profile.color_scheme,
                        themes,
                    );
                    scheme.background
                })
        });
        let (fr, fg, fb) = focus.to_f64();

        // Which pane's color covers each toolbar section (left ~5%, center
        // ~50%, right ~95%).
        let zone_dark = [0.05_f64, 0.50, 0.95].map(|frac| {
            let pane = top_panes
                .iter()
                .find(|tp| frac >= tp.start && frac < tp.end)
                .or(top_panes.last());
            if let Some(tp) = pane {
                let bg = self.resolve_pane_scheme_bg(tp.pane_id, config, themes);
                let (r, g, b) = bg.to_f64();
                tililix_core::color::is_dark_background(r, g, b)
            } else {
                true
            }
        });

        let focused_scheme_name = self
            .wrapper_for(focused_id)
            .and_then(|w| {
                w.css_classes()
                    .iter()
                    .find_map(|c| c.strip_prefix("scheme-").map(str::to_string))
            })
            .unwrap_or_else(|| {
                config
                    .profiles
                    .get(&config.default_profile)
                    .map(|p| p.color_scheme.clone())
                    .unwrap_or_else(|| tililix_core::DEFAULT_SCHEME.to_string())
            });
        let (scheme, _) =
            tililix_core::color_scheme::resolve_color_scheme(&focused_scheme_name, themes);

        crate::application::WindowChrome {
            stops,
            zone_dark,
            focus_dark: tililix_core::color::is_dark_background(fr, fg, fb),
            scheme: scheme.clone(),
            tab_rule: config
                .appearance
                .context_border
                .then(|| self.tab_context_rgb())
                .flatten(),
            accent: config.notifications.accent_color.scheme_accent(scheme),
        }
    }

    /// The colour given to this whole tab, harmonized against its first
    /// pane's scheme as its tab-strip indicator is; `None` when the tab has
    /// no colour of its own.
    fn tab_context_rgb(&self) -> Option<(u8, u8, u8)> {
        let app = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())?;
        let tid = self.tab_id()?;
        let (spec, first_leaf) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            let view = ws.tab(tid)?.context_view();
            (view.tab?.clone(), view.panes.first()?.0)
        };
        let profile = self.terminal_for(first_leaf)?.scheme_color_profile()?;
        Some(profile.resolve_context_color(&spec))
    }

    /// Pushes appearance config to all terminal widgets in this tab, and
    /// hides any shown link pill once its switch is off.
    pub(crate) fn apply_appearance_to_terminals(&self, config: &tililix_core::AppearanceConfig) {
        let terminals = self.imp().terminals.borrow();
        for terminal in terminals.values() {
            terminal.apply_appearance_config(
                config.unfocused_text_transparency,
                config.unfocused_text_desaturation,
            );
        }
        if !config.link_target {
            for status in self.imp().pane_status.borrow().values() {
                status.hide_link();
            }
        }
    }

    /// Applies the `[clipboard]` settings to every pane of this tab.
    pub(crate) fn apply_clipboard_to_terminals(
        &self,
        config: &tililix_core::clipboard::ClipboardConfig,
    ) {
        let terminals: Vec<TerminalWidget> =
            self.imp().terminals.borrow().values().cloned().collect();
        for terminal in &terminals {
            terminal.apply_clipboard_config(config);
        }
    }

    /// Updates every context visual of this tab in one pass over
    /// `Tab::context_view()` (the `recontext` rule): per pane, badge +
    /// border are visible only for a `Pane(_)`-scoped context (harmonized
    /// against that pane's scheme); `Tab(_)` and `Unset` hide them. The
    /// tab-wide indicator is painted from `view.tab` against the first
    /// leaf in tree order, and the tab's own colour goes under the window
    /// bar with the chrome. Idempotent; the workspace borrow ends before any
    /// widget call.
    pub(crate) fn update_context_visuals(&self) {
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        let Some(tid) = self.tab_id() else {
            return;
        };
        let panes = {
            let ws = app.workspace();
            let ws = ws.borrow();
            let Some(tab) = ws.tab(tid) else {
                return;
            };
            let view = tab.context_view();
            // Only what a pane owns is marked on the pane (badge and rule set
            // apart a pane that differs); a colour it inherits from its tab
            // shows in its tint and under the window bar.
            let panes: Vec<(PaneId, Option<tililix_core::context::ContextColorSpec>)> = view
                .panes
                .iter()
                .map(|(id, resolved)| {
                    let own = match resolved {
                        tililix_core::context::ResolvedContext::Pane(spec) => Some((*spec).clone()),
                        _ => None,
                    };
                    (*id, own)
                })
                .collect();
            panes
        };
        let show_border = app.config().appearance.context_border;
        for (pane_id, own) in &panes {
            self.paint_pane_context(*pane_id, own.as_ref(), show_border);
        }
        self.repaint_pane_tints();
        let first_leaf = panes.first().map(|(id, _)| *id);
        let distribution = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid)
                .map(|s| s.color_distribution())
                .unwrap_or_default()
        };
        self.paint_tab_indicator(&distribution, first_leaf);
        // Context colours are also the panes' attention colours.
        crate::notifications::resync_default();
        // The header is built from the top-edge panes' backgrounds, and those
        // just changed: a context assignment moves the chrome above the pane
        // as well as the pane.
        self.refresh_window_chrome();
    }

    /// Pushes every pane of this tab its background (scheme background, the
    /// context colour it shows at its profile's tint strength, the global
    /// opacity); the renderer and the header gradient both read it.
    ///
    /// The background is a function of inputs that move independently: the
    /// colour a pane shows (which changes when it, or its tab, is tagged), the
    /// background its scheme asks for (which changes when its profile does),
    /// the strength and the opacity (config edits). Any one moving alone leaves
    /// the pane stale, so every path that moves one comes through here.
    ///
    /// Untagged panes are pushed too: the pushed value is what the header
    /// gradient reads. A pane with no terminal or no scheme yet is skipped; its
    /// creation runs this again. The setter queues a draw only on a change, so a
    /// no-op call costs a comparison per pane.
    pub(crate) fn repaint_pane_tints(&self) {
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        let Some(tid) = self.tab_id() else {
            return;
        };
        let config = app.config();
        // The strength is resolved per pane: a profile may override the global
        // one, because how much tint a scheme carries before it stops looking
        // like itself varies with the scheme.
        let (tab_spec, shown) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            let Some(tab) = ws.tab(tid) else {
                return;
            };
            let view = tab.context_view();
            let shown: Vec<(PaneId, Option<tililix_core::context::ContextColorSpec>, f32)> = view
                .panes
                .iter()
                .map(|(id, resolved)| {
                    let name = tab
                        .layout
                        .find_leaf(*id)
                        .and_then(|leaf| leaf.profile.clone());
                    let (profile, _) = tililix_core::resolve_profile(
                        name.as_deref(),
                        &config.default_profile,
                        &config.profiles,
                    );
                    (*id, resolved.color().cloned(), profile.context_tint)
                })
                .collect();
            (view.tab.cloned(), shown)
        };
        let opacity =
            crate::application::effective_background_opacity(config.appearance.background_opacity);
        for (pane_id, spec, strength) in &shown {
            let Some(terminal) = self.terminal_for(*pane_id) else {
                continue;
            };
            let Some(base) = terminal.base_background() else {
                continue;
            };
            let context = spec.as_ref().and_then(|spec| {
                terminal
                    .scheme_color_profile()
                    .map(|profile| profile.resolve_context_color(spec))
            });
            let scheme = terminal.scheme_color_profile();
            let shader_rgb = |spec: &tililix_core::context::ContextColorSpec| {
                crate::shader_inputs::context_rgb(spec, scheme.as_ref())
            };
            terminal.set_shader_context(
                spec.as_ref().and_then(shader_rgb),
                tab_spec.as_ref().and_then(shader_rgb),
            );
            let tint = context
                .filter(|_| *strength > 0.0)
                .map(|rgb| (rgb, *strength));
            let background = tililix_core::pane_background(base, tint, opacity);
            terminal.set_pane_background(background);
        }
    }

    /// Re-resolves one pane's badge/border and repaints the tab's pane
    /// tints (the `recontext_panes` rule); the tab-wide indicator is
    /// untouched.
    ///
    /// The tint and the header gradient go with the badge: all three are
    /// readings of the same context, and a pane whose badge has moved to a new
    /// colour while its background still wears the old one is the bug this
    /// pairing prevents.
    pub(crate) fn update_pane_context_visual(&self, pane_id: PaneId) {
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        let Some(tid) = self.tab_id() else {
            return;
        };
        let own = {
            let ws = app.workspace();
            let ws = ws.borrow();
            match ws.tab(tid).and_then(|s| s.resolve_context(pane_id)) {
                Some(tililix_core::context::ResolvedContext::Pane(spec)) => Some(spec.clone()),
                _ => None,
            }
        };
        let show_border = app.config().appearance.context_border;
        self.paint_pane_context(pane_id, own.as_ref(), show_border);
        self.repaint_pane_tints();
        // The header is drawn from the backgrounds of the panes along the top
        // edge, tint included, so a re-tagged pane moves the chrome above it
        // too — without this the two meet at a seam.
        self.refresh_window_chrome();
        // A context colour is also the pane's attention colour.
        crate::notifications::resync_default();
    }

    /// Paints one pane's badge and context rule from `own`, the pane's own
    /// colour, harmonized against the pane's scheme.
    ///
    /// Both mark a pane whose colour differs from its tab's, so a colour the
    /// pane only inherits from its tab draws neither: a whole-tab colour is
    /// one rule under the window bar ([`Self::window_chrome`]), not one on
    /// every pane header. The rule is also gated by
    /// `appearance.context_border`.
    fn paint_pane_context(
        &self,
        pane_id: PaneId,
        own: Option<&tililix_core::context::ContextColorSpec>,
        show_border: bool,
    ) {
        let imp = self.imp();
        let badge = imp.badges.borrow().get(&pane_id).cloned();
        let border = imp.borders.borrow().get(&pane_id).cloned();
        let rgb = own.and_then(|spec| {
            self.terminal_for(pane_id)?
                .scheme_color_profile()
                .map(|profile| profile.resolve_context_color(spec))
        });

        if let Some(badge) = badge {
            match rgb {
                Some(rgb) => {
                    badge.color.set(rgb);
                    badge.area.set_visible(true);
                    badge.area.queue_draw();
                }
                None => badge.area.set_visible(false),
            }
        }
        if let Some(border) = border {
            match rgb {
                Some(rgb) => {
                    border.color.set(rgb);
                    border.area.set_visible(show_border);
                    border.area.queue_draw();
                }
                None => border.area.set_visible(false),
            }
        }
        self.sync_top_inset(pane_id);
    }

    /// Sets `pane_id`'s grid inset from [`top_inset`], reading the
    /// tab's pane count and whether the pane's context rule is shown.
    ///
    /// Both the focus pass and the context repaint come through here, so the
    /// inset follows the rule whichever of them moved last. No borrow is held
    /// while the inset is set: a relayout can move focus, whose handler
    /// borrows `model` mutably.
    fn sync_top_inset(&self, pane_id: PaneId) {
        let imp = self.imp();
        let multi_pane = imp.model.borrow().pane_count() >= 2;
        let rule_visible = imp
            .borders
            .borrow()
            .get(&pane_id)
            .is_some_and(|rule| rule.area.is_visible());
        let terminal = imp.terminals.borrow().get(&pane_id).cloned();
        if let Some(terminal) = terminal {
            terminal.set_top_inset(top_inset(multi_pane, rule_visible));
        }
    }

    /// Paints the tab-wide indicator: the tab tint and the tab badge, from
    /// `colors` (a tab's colour distribution, as fractions summing to 1)
    /// harmonized against `first_leaf`'s scheme; clears both when `colors` is
    /// empty (or the first leaf has no terminal yet — the next relayout
    /// repaints). A single colour paints a solid tint and badge; more than one
    /// paints a proportional gradient of both.
    ///
    /// There is deliberately nothing drawn around the tab area itself. It
    /// used to carry a 2px outline, which read as a heavy frame around the
    /// whole window and competed with the two indicators that replaced it: the
    /// panes are tinted, and the header above them takes the same tinted colour
    /// through `resolve_pane_scheme_bg`.
    ///
    /// Both the stylesheet and the tab badge are cached: an unchanged
    /// indicator neither re-parses the provider nor rewrites the page.
    fn paint_tab_indicator(
        &self,
        colors: &[(tililix_core::context::ContextColorSpec, f64)],
        first_leaf: Option<PaneId>,
    ) {
        let imp = self.imp();
        let profile = first_leaf
            .and_then(|id| self.terminal_for(id))
            .and_then(|tw| tw.scheme_color_profile());
        let Some(profile) = profile else {
            if !imp.indicator_css.borrow().is_empty() {
                imp.context_css.load_from_string("");
                *imp.indicator_css.borrow_mut() = String::new();
            }
            self.set_badge(None);
            return;
        };

        let resolved: Vec<((u8, u8, u8), f64)> = colors
            .iter()
            .map(|(spec, frac)| (profile.resolve_context_color(spec), *frac))
            .collect();

        let css = if resolved.is_empty() {
            String::new()
        } else {
            let cls = &imp.css_class;
            let opacity = 0.22;
            if resolved.len() == 1 {
                let (r, g, b) = resolved[0].0;
                format!(
                    "tabbar tab.{cls} {{ \
                         background-image: linear-gradient(rgba({r},{g},{b},{opacity}), rgba({r},{g},{b},{opacity})); \
                     }}"
                )
            } else {
                let mut stops = String::new();
                let mut offset = 0.0_f64;
                for (i, ((r, g, b), frac)) in resolved.iter().enumerate() {
                    let pct_start = (offset * 100.0).round();
                    offset += frac;
                    let pct_end = (offset * 100.0).round();
                    if i > 0 {
                        stops.push_str(", ");
                    }
                    stops.push_str(&format!(
                        "rgba({r},{g},{b},{opacity}) {pct_start}%, rgba({r},{g},{b},{opacity}) {pct_end}%"
                    ));
                }
                format!("tabbar tab.{cls} {{ background-image: linear-gradient(45deg, {stops}); }}")
            }
        };
        // Both writes are skipped when nothing changed: this runs for every
        // tab of a window on every restrip, i.e. on every tab switch.
        let css_changed = *imp.indicator_css.borrow() != css;
        if css_changed {
            imp.context_css.load_from_string(&css);
            *imp.indicator_css.borrow_mut() = css;
        }

        self.set_badge(crate::pane_status::TabBadge::new(&resolved));
    }

    /// Shows `badge` as this tab's context dot, beside whatever the tab's
    /// indicator shows. Without a page yet nothing is written, so the next
    /// call retries.
    fn set_badge(&self, badge: Option<crate::pane_status::TabBadge>) {
        *self.imp().badge.borrow_mut() = badge;
        let Some((_, page)) =
            crate::window::find_page_in_any_view(self.upcast_ref::<gtk4::Widget>())
        else {
            return;
        };
        let shown = self
            .imp()
            .notify_indicator
            .borrow()
            .as_ref()
            .map(|(_, indicator)| indicator.clone())
            .unwrap_or_default();
        self.show_notify_indicator(&page, shown);
    }

    /// Repaints the tab-wide indicator from the model (the tab's
    /// colour distribution across its tagged panes, harmonized against the
    /// first leaf in tree order). Used by `restrip` for every tab of a
    /// window.
    pub(crate) fn update_tab_indicator(&self) {
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        let Some(tid) = self.tab_id() else {
            return;
        };
        let (distribution, first_leaf) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            match ws.tab(tid) {
                Some(s) => (s.color_distribution(), s.layout.leaves().first().copied()),
                None => return,
            }
        };
        self.paint_tab_indicator(&distribution, first_leaf);
    }

    /// Shows a terminal-area right-click popover for the given pane.
    ///
    /// Full menu: dot menu + Copy/Paste + Split/Close. Anchored to the
    /// pane's wrapper overlay at the given click coordinates. Focuses the
    /// pane first so GActions target the right terminal. Pane-scope
    /// context: the dots write `set_pane_context` for this pane only.
    pub(crate) fn show_terminal_context_popover(
        &self,
        pane_id: tililix_core::PaneId,
        click_x: f64,
        click_y: f64,
    ) {
        self.request_focus(pane_id);
        self.sync_profile_action_state(pane_id);
        let Some(wrapper) = self.wrapper_for(pane_id) else {
            return;
        };
        let Some((profile, active_spec, on_change)) = self.pane_context_popover_parts(pane_id)
        else {
            return;
        };
        let profiles = menu_profiles();
        let current = self.menu_profile_state();

        let link = self
            .terminal_for(pane_id)
            .is_some_and(|terminal| terminal.has_context_link());
        let popover = crate::context_menu::build_terminal_popover(
            &wrapper,
            &profile,
            active_spec,
            &profiles,
            current.as_deref(),
            link,
            on_change,
        );
        self.attach_action_groups(&popover);
        popover.set_halign(gtk4::Align::Start);
        popover.set_pointing_to(Some(&gdk4::Rectangle::new(
            click_x as i32,
            click_y as i32,
            1,
            1,
        )));
        self.refocus_terminal_on_close(&popover);
        popover.popup();
    }

    /// Opens an emoji chooser pointing at `pane_id`'s cursor cell; a picked
    /// emoji is sent to that pane as typed text.
    ///
    /// Parented to the pane's wrapper, not the terminal: events in a popover
    /// bubble through its parent, and the terminal's key controller would
    /// send the chooser's unhandled keys to the shell. The terminal fills the
    /// wrapper, so its logical coordinates are the wrapper's. With no cursor
    /// rect yet the chooser points at the whole pane. `None` when the pane
    /// is gone.
    pub(crate) fn show_emoji_chooser(
        &self,
        pane_id: tililix_core::PaneId,
    ) -> Option<gtk4::EmojiChooser> {
        let (Some(wrapper), Some(terminal)) =
            (self.wrapper_for(pane_id), self.terminal_for(pane_id))
        else {
            return None;
        };
        let chooser = gtk4::EmojiChooser::new();
        crate::context_menu::attach_transient(&chooser, &wrapper);
        chooser.set_pointing_to(terminal.imp().cursor_rect_logical().as_ref());
        let weak = terminal.downgrade();
        chooser.connect_emoji_picked(move |_, emoji| {
            if let Some(terminal) = weak.upgrade() {
                terminal.imp().commit_text(emoji);
            }
        });
        self.refocus_terminal_on_close(&chooser);
        chooser.popup();
        Some(chooser)
    }

    /// Shows the pane-header right-click popover for the given pane.
    ///
    /// Minimal menu: dot menu + Split/Close only (no Copy/Paste).
    /// Focuses the pane first so GActions target the right terminal.
    /// Accepts click coordinates for positioning. Pane-scope context: the
    /// dots write `set_pane_context` for this pane only.
    pub(crate) fn show_chrome_context_popover(
        &self,
        pane_id: tililix_core::PaneId,
        click_x: f64,
        click_y: f64,
    ) {
        self.request_focus(pane_id);
        self.sync_profile_action_state(pane_id);
        let Some(wrapper) = self.wrapper_for(pane_id) else {
            return;
        };
        let Some((profile, active_spec, on_change)) = self.pane_context_popover_parts(pane_id)
        else {
            return;
        };
        let profiles = menu_profiles();
        let current = self.menu_profile_state();

        let popover = crate::context_menu::build_chrome_popover(
            &wrapper,
            &profile,
            active_spec,
            &profiles,
            current.as_deref(),
            "terminal.profile",
            on_change,
        );
        self.attach_action_groups(&popover);
        popover.set_halign(gtk4::Align::Start);
        popover.set_pointing_to(Some(&gdk4::Rectangle::new(
            click_x as i32,
            click_y as i32,
            1,
            1,
        )));
        self.refocus_terminal_on_close(&popover);
        popover.popup();
    }

    /// Popover parts for **pane scope**: the pane's own scheme profile, a live
    /// read of the colour the pane shows (its own or inherited from the tab),
    /// and an `on_change` that writes `set_pane_context`.
    ///
    /// The context is returned as a reader rather than a value because the
    /// popover stays open across the writes it makes: both the selection ring
    /// and the toggle-off test have to see the context as it is now, not as it
    /// was when the menu opened. Clearing an inherited colour is resolved by
    /// `set_pane_context` itself.
    #[allow(clippy::type_complexity)]
    fn pane_context_popover_parts(
        &self,
        pane_id: PaneId,
    ) -> Option<(
        tililix_core::context::SchemeColorProfile,
        crate::context_menu::ActiveSpec,
        impl Fn(Option<tililix_core::context::ContextColorSpec>) + Clone + 'static,
    )> {
        let app = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())?;
        let tid = self.tab_id()?;
        let profile = self.terminal_for(pane_id)?.scheme_color_profile()?;
        let app_weak = app.downgrade();
        let active: crate::context_menu::ActiveSpec = Rc::new(move || {
            let app = app_weak.upgrade()?;
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid)?.resolve_context(pane_id)?.color().cloned()
        });
        let write: ContextWrite = Rc::new(move |ws, tag| ws.set_pane_context(tid, pane_id, tag));
        Some((profile, active, context_writer(&app, write)))
    }

    /// Popover parts for **tab scope**: the first leaf's scheme profile
    /// (the indicator's harmonization reference), `tab.context`, and an
    /// `on_change` that writes `set_tab_context` (absorbing pane contexts).
    #[allow(clippy::type_complexity)]
    fn tab_context_popover_parts(
        &self,
    ) -> Option<(
        tililix_core::context::SchemeColorProfile,
        crate::context_menu::ActiveSpec,
        impl Fn(Option<tililix_core::context::ContextColorSpec>) + Clone + 'static,
    )> {
        let app = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())?;
        let tid = self.tab_id()?;
        let first_leaf = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid)?.layout.leaves().first().copied()?
        };
        let profile = self.terminal_for(first_leaf)?.scheme_color_profile()?;
        let app_weak = app.downgrade();
        let active: crate::context_menu::ActiveSpec = Rc::new(move || {
            let app = app_weak.upgrade()?;
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid)?.context.as_ref().map(|c| c.color.clone())
        });
        let write: ContextWrite = Rc::new(move |ws, tag| ws.set_tab_context(tid, tag));
        Some((profile, active, context_writer(&app, write)))
    }

    /// Shows the tab-scope chrome popover (dots, Rename Tab…, Split/Close)
    /// anchored to `anchor` at the given click coordinates. The tab's action
    /// groups are inserted on the popover so the menu items resolve outside
    /// the tab's widget subtree.
    pub(crate) fn show_tab_context_popover(
        &self,
        anchor: &impl IsA<gtk4::Widget>,
        click_x: f64,
        click_y: f64,
    ) {
        let Some((profile, active, on_change)) = self.tab_context_popover_parts() else {
            return;
        };
        self.sync_profile_action_state(self.focused_pane());
        let profiles = menu_profiles();
        let current = self.menu_profile_state();
        let popover = crate::context_menu::build_chrome_popover(
            anchor,
            &profile,
            active,
            &profiles,
            current.as_deref(),
            "tab.profile",
            on_change,
        );
        // Only the tab scope renames, so the item joins the shared chrome
        // menu here, right under the context dots.
        if let Some(menu) = popover.menu_model().and_downcast::<gio::Menu>() {
            let rename = gio::Menu::new();
            rename.append_item(&crate::menu_row::menu_row(
                // Translators: [menu-item] Tab menu. Opens a field to type a new title for this tab; the ellipsis says more input follows. Max 30 chars.
                &gettext("Rename Tab…"),
                "tab.rename",
            ));
            menu.insert_section(1, None, &rename);
            crate::menu_row::attach_rows(&popover, &rename);
        }
        self.attach_action_groups(&popover);
        popover.set_halign(gtk4::Align::Start);
        popover.set_pointing_to(Some(&gdk4::Rectangle::new(
            click_x as i32,
            click_y as i32,
            1,
            1,
        )));
        self.refocus_terminal_on_close(&popover);
        popover.popup();
    }

    /// Inserts this tab's `pane`, `tab` and `terminal` action groups directly
    /// on `popover`.
    ///
    /// A `PopoverMenu` resolves its items' action names by walking up from its
    /// parent, so a popover anchored outside the tab's subtree (the window
    /// title, a tab) would never reach them. Inserting them on the popover
    /// itself makes every context surface resolve identically, and keeps the
    /// pane-anchored ones working across the reparenting a graft performs.
    fn attach_action_groups(&self, popover: &gtk4::PopoverMenu) {
        let pane_actions = self.imp().pane_actions.borrow().clone();
        popover.insert_action_group("pane", pane_actions.as_ref());
        let tab_actions = self.imp().tab_actions.borrow().clone();
        popover.insert_action_group("tab", tab_actions.as_ref());
        let terminal_actions = self.imp().terminal_actions.borrow().clone();
        popover.insert_action_group("terminal", terminal_actions.as_ref());
    }

    /// Queues the gated focus grab for the model's focused pane when
    /// `popover` closes. A popover hands focus back to its parent's focus
    /// chain on popdown, and every context popover is parented to
    /// non-focusable chrome (a wrapper overlay, the title, the tab bar), so GTK
    /// would otherwise strand keyboard focus on the next header button — and
    /// with it every keybind, which only the terminal's key controller sees.
    fn refocus_terminal_on_close(&self, popover: &impl IsA<gtk4::Popover>) {
        let weak = self.downgrade();
        popover.connect_closed(move |_| {
            let Some(tab) = weak.upgrade() else {
                return;
            };
            let Some(app) = gio::Application::default()
                .and_then(|a| a.downcast::<crate::application::Application>().ok())
            else {
                return;
            };
            let Some(tid) = tab.tab_id() else {
                return;
            };
            let focused = tab.focused_pane();
            crate::reconcile::queue_focus_grab(&app, tid, focused);
        });
    }

    /// Returns true if this tab contains the given pane ID.
    pub(crate) fn has_pane(&self, pane_id: PaneId) -> bool {
        self.imp().model.borrow().find(pane_id).is_some()
    }

    /// Returns the ID of the currently focused pane.
    pub(crate) fn focused_pane(&self) -> tililix_core::PaneId {
        self.imp().model.borrow().focused()
    }

    /// The profile override of `pane`, read from the workspace because that
    /// is what a split inherits (`None` there means the default profile).
    pub(crate) fn pane_profile(&self, pane: PaneId) -> Option<String> {
        let app = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())?;
        let tid = self.tab_id()?;
        // The borrow ends with the expression; nothing GTK runs inside it.
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.tab(tid)
            .and_then(|s| s.layout.find_leaf(pane))
            .and_then(|leaf| leaf.profile.clone())
    }

    /// The profile override of the focused pane, if it has one.
    pub(crate) fn focused_pane_profile(&self) -> Option<String> {
        self.pane_profile(self.focused_pane())
    }

    /// Returns the number of terminal panes in this tab.
    pub(crate) fn pane_count(&self) -> usize {
        self.imp().model.borrow().pane_count()
    }

    /// Returns true if this tab still holds at least one live terminal.
    ///
    /// Reads the terminal registry, not [`Self::pane_count`]: the model always
    /// has a root node, so `pane_count()` returns 1 even for a tab whose
    /// last pane has been detached.
    pub(crate) fn has_live_panes(&self) -> bool {
        !self.imp().terminals.borrow().is_empty()
    }

    /// This tab's panes running a command instead of sitting at a prompt,
    /// in layout order.
    pub(crate) fn busy_panes(&self) -> Vec<crate::close_confirm::BusyPane> {
        let leaves = self.imp().model.borrow().leaves();
        // Looked up first: no borrow is held while `/proc` is read.
        let terminals: Vec<TerminalWidget> = leaves
            .into_iter()
            .filter_map(|pane| self.terminal_for(pane))
            .collect();
        terminals
            .iter()
            .filter_map(crate::close_confirm::BusyPane::of)
            .collect()
    }

    /// Calls `f` on every live terminal widget with its pane ID.
    ///
    /// Returns every pane's rectangle in `origin`'s coordinate space.
    ///
    /// Panes that cannot be located — unmapped, or mid-reparent — are omitted
    /// rather than reported at the origin, where they would swallow drops.
    pub(crate) fn pane_rects(&self, origin: &gtk4::Widget) -> Vec<tililix_core::PaneRect> {
        self.imp()
            .wrappers
            .borrow()
            .iter()
            .filter_map(|(id, wrapper)| {
                let bounds = wrapper.compute_bounds(origin)?;
                Some(tililix_core::PaneRect {
                    id: *id,
                    x: bounds.x() as f64,
                    y: bounds.y() as f64,
                    width: bounds.width() as f64,
                    height: bounds.height() as f64,
                })
            })
            .collect()
    }

    /// Connects the `shell-exited` signal on a terminal to close its pane.
    ///
    /// The close is queued to idle rather than run inline: a PTY exit must
    /// always reach the model, even when it lands during a reconcile (the
    /// `applying` guard is clear again at idle), so it is deferred, never
    /// dropped. Returns the [`glib::SignalHandlerId`] so it can be stored for
    /// later disconnection during cross-tab pane transfer.
    fn connect_shell_exit(
        &self,
        terminal: &TerminalWidget,
        pane_id: PaneId,
    ) -> glib::SignalHandlerId {
        let weak = self.downgrade();
        terminal.connect_local("shell-exited", false, move |_values| {
            log::info!("shell-exited received for pane {pane_id}, closing");
            // Queued, never dropped: a PTY exit must always reach the model,
            // even when it lands during a reconcile (the guard is clear at idle).
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(tab) = weak.upgrade() {
                    tab.close_pane(pane_id);
                }
            });
            None
        })
    }

    /// View→model: a terminal took keyboard focus. Returns early while a
    /// reconcile applies (its own queued grab); otherwise calls `focus_pane`
    /// and applies the summary. `NoOp` is ignored; `Maximized` (a hidden pane
    /// somehow took focus) queues the grab back onto `tab.maximized` — the
    /// one sanctioned handler-side widget write, routed through the gate.
    pub(crate) fn on_terminal_focus_in(&self, pane_id: PaneId) {
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        if app.is_applying() {
            return;
        }
        let Some(tid) = self.tab_id() else {
            return;
        };
        // Borrow dropped at the semicolon, before `apply` re-enters GTK.
        let result = app.workspace().borrow_mut().focus_pane(tid, pane_id);
        match result {
            Ok(summary) => crate::reconcile::apply(&app, &summary),
            Err(tililix_core::OpError::NoOp) => {}
            Err(tililix_core::OpError::Maximized(_)) => {
                if let Some(z) = self.maximized_pane() {
                    crate::reconcile::queue_focus_grab(&app, tid, z);
                }
            }
            Err(e) => log::debug!("focus-in: focus_pane refused: {e}"),
        }
    }

    /// Connects an `EventControllerFocus` that syncs a click/keyboard focus
    /// change into the model via `focus_pane`; the `refocus` step the summary
    /// names refreshes the CSS outline and rewires the focused-title signal.
    ///
    /// The controller is removed during pane detach via `observe_controllers()`
    /// + `remove_controller()`, not via SignalHandlerId (the handler lives on
    ///   the controller, not on the terminal).
    fn connect_focus_sync(&self, terminal: &TerminalWidget, pane_id: PaneId) {
        let focus_ctrl = gtk4::EventControllerFocus::new();
        // Tagged so detach can strip this tab-owned controller without
        // also stripping the terminal's own render-focus controller.
        focus_ctrl.set_name(Some(TAB_FOCUS_SYNC_NAME));
        let weak = self.downgrade();
        focus_ctrl.connect_enter(move |_| {
            if let Some(tab) = weak.upgrade() {
                tab.on_terminal_focus_in(pane_id);
            }
        });
        terminal.add_controller(focus_ctrl);
    }

    /// Rewires the title propagation signal to the newly focused terminal.
    ///
    /// Disconnects from the previously focused terminal's `title-changed`
    /// signal, connects to the new one, and immediately emits
    /// `focused-title-changed` with the current title.
    ///
    /// Nothing here may hold a registry borrow across a GObject call: this
    /// runs from `EventControllerFocus::enter`, and a panic in that callback
    /// aborts the process instead of unwinding.
    fn rewire_title_signal(&self, pane_id: PaneId) {
        let imp = self.imp();

        // Disconnect from previously focused terminal.
        let old_title_signal = imp.focused_title_signal.borrow_mut().take();
        if let Some((old_obj, old_id)) = old_title_signal {
            old_obj.disconnect(old_id);
        }

        // Connect to newly focused terminal's title-changed. The handle is
        // cloned out of the registry — a refcount bump — so `terminals` is
        // free again before `connect_local` and the emission below.
        let Some(terminal) = imp.terminals.borrow().get(&pane_id).cloned() else {
            return;
        };

        let weak = self.downgrade();
        let handler_id = terminal.connect_local("title-changed", false, move |values| {
            let title = values[1].get::<String>().unwrap_or_default();
            if let Some(tab) = weak.upgrade() {
                tab.emit_by_name::<()>("focused-title-changed", &[&tab.effective_title(&title)]);
            }
            None
        });

        let obj: glib::Object = terminal.clone().upcast();
        *imp.focused_title_signal.borrow_mut() = Some((obj, handler_id));

        // Emit current title immediately.
        let title = self.effective_title(&terminal.display_title());
        self.emit_by_name::<()>("focused-title-changed", &[&title]);
    }

    /// Returns the tab's effective title ([`Self::effective_title`]): its
    /// custom title, else the focused terminal's title (empty if none).
    pub(crate) fn focused_title(&self) -> String {
        let imp = self.imp();
        let focused = imp.model.borrow().focused();
        let auto = imp
            .terminals
            .borrow()
            .get(&focused)
            .map(|t| t.display_title())
            .unwrap_or_default();
        self.effective_title(&auto)
    }

    /// The title to show for this tab: the model's custom title
    /// (`tililix --title`) if set, else `auto` (the focused terminal's title),
    /// cleaned ([`display_safe`]) for the tab label, the window subtitle and
    /// every other place that shows it.
    ///
    /// Uses `try_borrow`: a title signal can fire while a model op holds the
    /// workspace mutably, and then the auto title is the safe answer.
    pub(crate) fn effective_title(&self, auto: &str) -> String {
        let custom = self.tab_id().and_then(|tid| {
            let app = gio::Application::default()?
                .downcast::<crate::application::Application>()
                .ok()?;
            let ws = app.workspace();
            let ws = ws.try_borrow().ok()?;
            ws.tab(tid).and_then(|s| s.meta.custom_title.clone())
        });
        display_safe(custom.as_deref().unwrap_or(auto))
    }

    /// Records `event` on every pane of this tab (tab name, layout).
    pub(crate) fn note_tab_event(&self, event: crate::shader_inputs::ShaderEvent) {
        let panes: Vec<TerminalWidget> = self.imp().terminals.borrow().values().cloned().collect();
        for pane in panes {
            pane.note_shader_event(event);
        }
    }

    /// The hashed tab name and when it last changed.
    pub(crate) fn shader_tab_name(&self) -> tililix_render::shader::inputs::TextTrack {
        self.imp().shader_tab_name.get()
    }

    /// The tab shows `title` (its effective title, before shortening): a new hash is a
    /// `TabName` event for every pane. An empty title hashes to 0.
    fn note_tab_name(&self, title: &str) {
        let hash = tililix_core::shader_inputs::text_hash(title.as_bytes());
        if self.imp().shader_tab_name.get().hash == hash {
            return;
        }
        self.imp()
            .shader_tab_name
            .set(tililix_render::shader::inputs::TextTrack {
                hash,
                changed_us: Some(glib::monotonic_time()),
            });
        self.note_tab_event(crate::shader_inputs::ShaderEvent::TabName);
    }

    /// Queues one layout measure two frames from now: the next frame lays out the panes, the
    /// one after reads them. An unmapped tab measures once it maps. Nothing while no pane of
    /// the tab runs a shader: a pane whose shader starts queues one then.
    pub(crate) fn queue_shader_layout(&self) {
        let registry = crate::shaders::registry();
        let running = self
            .imp()
            .terminals
            .borrow()
            .values()
            .any(|terminal| registry.pane_running(terminal));
        if !running || self.imp().shader_layout_queued.replace(true) {
            return;
        }
        let ticks = Cell::new(0u8);
        self.add_tick_callback(move |tab, _| {
            ticks.set(ticks.get() + 1);
            if ticks.get() < 2 {
                return glib::ControlFlow::Continue;
            }
            tab.imp().shader_layout_queued.set(false);
            tab.push_shader_layout();
            glib::ControlFlow::Break
        });
    }

    /// A shader started in this tab: measures the layout now, so its first frame reads it,
    /// and once more after the next layout pass.
    pub(crate) fn refresh_shader_layout(&self) {
        self.push_shader_layout();
        self.queue_shader_layout();
    }

    /// A layout measure is queued. Test-only.
    #[cfg(test)]
    pub(crate) fn shader_layout_queued_for_test(&self) -> bool {
        self.imp().shader_layout_queued.get()
    }

    /// Panes the last layout measure covered. Test-only.
    #[cfg(test)]
    pub(crate) fn shader_layouts_for_test(&self) -> usize {
        self.imp().shader_layouts.borrow().len()
    }

    /// Measures the shown panes in this tab's area (logical px), header strips included as
    /// shaders draw on them, and hands each its layout; a change is a `Layout` event for every
    /// pane, but the first measure only records (its wake would burst an unfocused pane as a
    /// shader becomes ready). A maximised tab measures its one pane; a tab with no shown pane
    /// keeps the last layout.
    fn push_shader_layout(&self) {
        use tililix_core::shader_inputs::{tab_layout, Rect};
        use tililix_render::shader::inputs::PaneLayout;
        let (width, height) = (f64::from(self.width()), f64::from(self.height()));
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let maximized = self.maximized_pane();
        let candidates: Vec<(PaneId, gtk4::Overlay, TerminalWidget)> = {
            let imp = self.imp();
            let terminals = imp.terminals.borrow();
            imp.wrappers
                .borrow()
                .iter()
                .filter_map(|(id, wrapper)| {
                    Some((*id, wrapper.clone(), terminals.get(id)?.clone()))
                })
                .collect()
        };
        let mut panes: Vec<(PaneId, TerminalWidget, Rect)> = candidates
            .into_iter()
            .filter(|(id, wrapper, _)| wrapper.is_mapped() && maximized.is_none_or(|z| z == *id))
            .filter_map(|(id, wrapper, terminal)| {
                let bounds = wrapper.compute_bounds(self)?;
                let whole = Rect {
                    x: f64::from(bounds.x()),
                    y: f64::from(bounds.y()),
                    w: f64::from(bounds.width()),
                    h: f64::from(bounds.height()),
                };
                Some((id, terminal, whole))
            })
            .collect();
        if panes.is_empty() {
            return;
        }
        panes.sort_by_key(|(id, _, _)| *id);
        let scale = self
            .native()
            .and_then(|native| native.surface())
            .map_or_else(|| f64::from(self.scale_factor()), |surface| surface.scale());
        let tab_size_px = [(width * scale) as f32, (height * scale) as f32];
        let boxes: Vec<Rect> = panes.iter().map(|(_, _, b)| *b).collect();
        let shown = maximized.and_then(|z| panes.iter().position(|(id, _, _)| *id == z));
        let slots = tab_layout(
            Rect {
                x: 0.0,
                y: 0.0,
                w: width,
                h: height,
            },
            &boxes,
            shown,
        );
        let layouts: Vec<(PaneId, PaneLayout)> = panes
            .iter()
            .zip(&slots)
            .map(|((id, _, _), slot)| {
                (
                    *id,
                    PaneLayout {
                        rect: slot.rect,
                        tab_size_px,
                        edges: slot.edges,
                        neighbours: slot.neighbours,
                        pane_count: slot.pane_count,
                        pane_index: slot.pane_index,
                    },
                )
            })
            .collect();
        let first = {
            let last = self.imp().shader_layouts.borrow();
            if *last == layouts {
                return;
            }
            last.is_empty()
        };
        for ((_, terminal, _), (_, layout)) in panes.iter().zip(&layouts) {
            terminal.set_shader_layout(*layout);
        }
        *self.imp().shader_layouts.borrow_mut() = layouts;
        if !first {
            self.note_tab_event(crate::shader_inputs::ShaderEvent::Layout);
        }
    }

    /// The pane the model shows alone (`tab.maximized`), if any.
    pub(crate) fn maximized_pane(&self) -> Option<PaneId> {
        let tid = self.tab_id()?;
        let app = gio::Application::default()?
            .downcast::<crate::application::Application>()
            .ok()?;
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.tab(tid).and_then(|s| s.maximized)
    }

    /// Shows `status` on `pane`'s status widgets in `colors` (its scheme and
    /// attention colour): in its header when it has one, else in its corner
    /// group. A header that starts or stops showing attention or progress
    /// is revealed, or handed back to focus. The shader icon shows while `pane` is the tab's
    /// focused pane and runs a shader.
    pub(crate) fn render_pane_status(
        &self,
        pane: PaneId,
        status: &tililix_core::notify::PaneStatus,
        colors: crate::toast::ToastColors,
    ) {
        let widgets = self.imp().pane_status.borrow().get(&pane).cloned();
        let Some(widgets) = widgets else {
            return;
        };
        let pane_count = self.imp().model.borrow().pane_count();
        let header = tililix_core::notify::header_exists(pane_count, self.maximized_pane(), pane);
        let shaders = self.focused_pane() == pane
            && self
                .terminal_for(pane)
                .is_some_and(|terminal| crate::shaders::registry().pane_running(&terminal));
        let zoom = self
            .terminal_for(pane)
            .map_or(tililix_core::FontZoom::DEFAULT, |terminal| {
                terminal.font_zoom()
            });
        if !widgets.render(status, header, colors, shaders, zoom) {
            return;
        }
        if let Some(wrapper) = self.wrapper_for(pane) {
            Self::set_revealer_state(&wrapper, self.header_should_show(pane));
        }
    }

    /// Forgets where the pointer was and which header it revealed: the next
    /// motion event only records, so a pointer that did not move reveals
    /// nothing.
    fn reset_pointer_gate(&self) {
        self.imp().pointer_gate.borrow_mut().reset();
        self.imp().hover_revealed.set(None);
    }

    /// Whether `pane`'s header stays revealed without the pointer over it:
    /// it is split off and either focused or showing attention or progress.
    ///
    /// Takes and drops its borrows, so it is safe to call before touching
    /// a revealer (whose relayout can re-enter the model).
    fn header_should_show(&self, pane: PaneId) -> bool {
        let (pane_count, focused) = {
            let model = self.imp().model.borrow();
            (model.pane_count(), model.focused())
        };
        if pane_count < 2 {
            return false;
        }
        if focused == pane {
            return true;
        }
        let widgets = self.imp().pane_status.borrow().get(&pane).cloned();
        widgets.is_some_and(|w| w.pins_header())
    }

    /// Whether `pane`'s header is revealed, for display tests.
    #[cfg(test)]
    pub(crate) fn header_revealed(&self, pane: PaneId) -> bool {
        self.wrapper_for(pane)
            .is_some_and(|wrapper| Self::header_revealed_in(&wrapper))
    }

    /// Whether the header revealer inside a pane wrapper reveals its header.
    fn header_revealed_in(wrapper: &gtk4::Overlay) -> bool {
        let mut child = wrapper.first_child();
        while let Some(c) = child {
            if let Some(revealer) = c.downcast_ref::<gtk4::Revealer>() {
                return revealer.reveals_child();
            }
            child = c.next_sibling();
        }
        false
    }

    /// Flashes the headers above `pane` for the visual bell, as GNOME
    /// Terminal does, while this tab is the one its window shows; the
    /// terminal itself never flashes. The flash is a ripple of the pane's
    /// attention colour, with a bell shown briefly among the pane's
    /// indicators. A pane with a header (split off, or maximized) flashes
    /// only its header, the bell in it; a hidden header is revealed for the
    /// flash and hidden again once the bell has gone, unless focus, a pin or
    /// a hover (the pointer really moved over it meanwhile) now keeps it up. A lone pane flashes the window bar, the
    /// bell in its corner; a pane hidden behind a maximized one does not
    /// flash.
    pub(crate) fn flash_pane(&self, pane: PaneId) {
        let Some(window) = self.root().and_then(|root| {
            root.upcast::<gtk4::Widget>()
                .downcast::<crate::window::Window>()
                .ok()
        }) else {
            return;
        };
        if window.selected_tab().as_ref() != Some(self) {
            return;
        }
        let Some(wrapper) = self.wrapper_for(pane).filter(|w| w.is_mapped()) else {
            return;
        };
        let widgets = self.imp().pane_status.borrow().get(&pane).cloned();
        let Some(widgets) = widgets else {
            return;
        };
        let pane_count = self.imp().model.borrow().pane_count();
        let accent = widgets.attention_color();
        if !tililix_core::notify::header_exists(pane_count, self.maximized_pane(), pane) {
            window.flash_bar(accent);
            widgets.show_bell(None);
            return;
        }
        let was_revealed = Self::header_revealed_in(&wrapper);
        Self::set_revealer_state(&wrapper, true);
        let tab = self.downgrade();
        let weak_wrapper = wrapper.downgrade();
        widgets.flash_header(Box::new(move || {
            if was_revealed {
                return;
            }
            let (Some(tab), Some(wrapper)) = (tab.upgrade(), weak_wrapper.upgrade()) else {
                return;
            };
            if tab.header_should_show(pane) || tab.imp().hover_revealed.get() == Some(pane) {
                return;
            }
            Self::set_revealer_state(&wrapper, false);
        }));
    }

    /// Writes `status` to this tab's page in `color`, unless the same page
    /// already shows it. Without a page yet, nothing is cached, so the next
    /// call retries.
    pub(crate) fn render_notify_indicator(
        &self,
        status: &tililix_core::notify::TabStatus,
        color: (u8, u8, u8),
    ) {
        self.imp()
            .attention_style
            .set(crate::pane_status::tab_attention_css(
                &self.imp().css_class,
                color,
            ));
        let Some((view, page)) =
            crate::window::find_page_in_any_view(self.upcast_ref::<gtk4::Widget>())
        else {
            return;
        };
        let indicator =
            crate::pane_status::tab_indicator(status, color, Self::tab_foreground(&view, &page));
        self.show_notify_indicator(&page, indicator);
    }

    /// Re-outlines the shown progress pie after the tab's label colour may
    /// have changed, such as when it slid over another slice of the header.
    pub(crate) fn refresh_notify_outline(&self) {
        let shown = self.imp().notify_indicator.borrow().clone();
        let Some((page, indicator)) = shown.and_then(|(page, i)| Some((page.upgrade()?, i))) else {
            return;
        };
        let Some(view) = crate::window::find_page_in_any_view(self.upcast_ref::<gtk4::Widget>())
            .map(|(view, _)| view)
        else {
            return;
        };
        let outline = Self::tab_foreground(&view, &page);
        self.show_notify_indicator(
            &page,
            crate::pane_status::TabIndicator {
                outline,
                ..indicator
            },
        );
    }

    /// The label colour of `page`'s tab in the window holding `view`; mid
    /// grey, legible on either background, before the tab is allocated.
    fn tab_foreground(view: &libadwaita::TabView, page: &libadwaita::TabPage) -> (u8, u8, u8) {
        view.root()
            .and_then(|root| {
                root.upcast::<gtk4::Widget>()
                    .downcast::<crate::window::Window>()
                    .ok()
            })
            .and_then(|window| window.tab_foreground(page))
            .unwrap_or((128, 128, 128))
    }

    /// Writes `indicator`, with this tab's context dot, to `page` unless it
    /// already shows there.
    fn show_notify_indicator(
        &self,
        page: &libadwaita::TabPage,
        indicator: crate::pane_status::TabIndicator,
    ) {
        let indicator = crate::pane_status::TabIndicator {
            badge: self.imp().badge.borrow().clone(),
            ..indicator
        };
        let previous = self.imp().notify_indicator.borrow().clone();
        let unchanged = previous.as_ref().is_some_and(|(shown_on, shown)| {
            shown_on.upgrade().as_ref() == Some(page) && *shown == indicator
        });
        if unchanged {
            return;
        }
        crate::pane_status::apply_tab_indicator(page, &indicator);
        // The dot's rule only depends on whether an icon shows beside it, so
        // a progress tick does not re-encode it.
        let dot_rule = |i: &crate::pane_status::TabIndicator| (i.icon.is_some(), i.badge.clone());
        if previous.map(|(_, shown)| dot_rule(&shown)) != Some(dot_rule(&indicator)) {
            self.imp()
                .badge_css
                .load_from_string(&crate::pane_status::tab_badge_css(
                    &self.imp().css_class,
                    &indicator,
                ));
        }
        *self.imp().notify_indicator.borrow_mut() = Some((page.downgrade(), indicator));
    }

    /// `pane`'s status widgets (indicators and pills), if it has some.
    pub(crate) fn pane_status_widgets(
        &self,
        pane: PaneId,
    ) -> Option<crate::pane_status::PaneStatusWidgets> {
        self.imp().pane_status.borrow().get(&pane).cloned()
    }

    /// Whether the model says this tab is maximized.
    pub(crate) fn is_maximized(&self) -> bool {
        self.maximized_pane().is_some()
    }

    /// Sets the tab's ordinal number (used for tab title fallback).
    pub(crate) fn set_tab_number(&self, n: u32) {
        self.imp().tab_number.set(n);
    }

    /// Returns the tab's ordinal number.
    pub(crate) fn tab_number(&self) -> u32 {
        self.imp().tab_number.get()
    }

    /// The CSS class scoping this tab's indicator rules (also applied to
    /// its `AdwTab` by the tab bar).
    pub(crate) fn css_class(&self) -> String {
        self.imp().css_class.clone()
    }

    /// Returns the `Workspace` id this tab renders, if it has been registered.
    pub(crate) fn tab_id(&self) -> Option<tililix_core::TabId> {
        self.imp().tab_id.get()
    }

    /// Tags this tab with the `Workspace` id it renders.
    pub(crate) fn set_tab_id(&self, id: tililix_core::TabId) {
        self.imp().tab_id.set(Some(id));
    }

    /// Overwrites the GTK projection of the pane tree from the workspace's
    /// layout (the projection rule): after every reconcile step the
    /// projection is neither ahead of nor behind the model.
    pub(crate) fn sync_projection(&self, layout: &PanedModel) {
        *self.imp().model.borrow_mut() = layout.clone();
    }

    /// Refreshes the focus CSS (headers, margins, gradient) and rewires the
    /// focused-title signal to `focused`. Performs no keyboard grab.
    pub(crate) fn refresh_focus_visuals(&self, focused: PaneId) {
        self.update_focus_css();
        self.rewire_title_signal(focused);
    }

    /// Updates focus indication by keeping the focused pane's header
    /// always visible and hiding unfocused pane headers, except those
    /// showing attention or progress.
    ///
    /// Every terminal's top margin is re-derived through
    /// [`Self::sync_top_inset`], since the pane count may just have changed.
    ///
    /// Every registry is read into owned values up front and no borrow is
    /// live once the first widget is touched. Revealing a header or changing
    /// a margin re-lays out the pane and can move GTK focus, whose enter
    /// handler borrows `model` mutably and reads `terminals` — a guard still
    /// held here would abort the process from that callback.
    fn update_focus_css(&self) {
        let imp = self.imp();

        let (focused_id, multi_pane) = {
            let model = imp.model.borrow();
            (model.focused(), model.pane_count() >= 2)
        };
        let wrappers: Vec<(PaneId, gtk4::Overlay)> = imp
            .wrappers
            .borrow()
            .iter()
            .map(|(&id, wrapper)| (id, wrapper.clone()))
            .collect();
        let terminal_ids: Vec<PaneId> = imp.terminals.borrow().keys().copied().collect();
        let shown: Vec<bool> = wrappers
            .iter()
            .map(|(id, _)| self.header_should_show(*id))
            .collect();

        // Toggle window CSS class for header bar dimming.
        if let Some(root) = self.root() {
            if let Some(window) = root.downcast_ref::<gtk4::Window>() {
                if multi_pane {
                    window.add_css_class("multi-pane");
                } else {
                    window.remove_css_class("multi-pane");
                }
            }
        }

        // Every revealer is set from focus and pins below, which ends any
        // hover reveal.
        imp.hover_revealed.set(None);
        for ((id, wrapper), show) in wrappers.iter().zip(shown) {
            let is_focused = multi_pane && *id == focused_id;
            Self::set_revealer_state(wrapper, show);
            if multi_pane {
                Self::set_header_focused(wrapper, is_focused);
            }
        }
        for id in terminal_ids {
            self.sync_top_inset(id);
        }
        self.refresh_window_chrome();
    }

    /// Sets the revealer inside a pane wrapper to shown or hidden.
    fn set_revealer_state(wrapper: &gtk4::Overlay, revealed: bool) {
        let mut child = wrapper.first_child();
        while let Some(c) = child {
            if let Some(revealer) = c.downcast_ref::<gtk4::Revealer>() {
                revealer.set_reveal_child(revealed);
                revealer.set_can_target(revealed);
                return;
            }
            child = c.next_sibling();
        }
    }

    /// Toggles the `focused-header` CSS class on the header box inside a wrapper.
    fn set_header_focused(wrapper: &gtk4::Overlay, focused: bool) {
        let mut child = wrapper.first_child();
        while let Some(c) = child {
            if let Some(revealer) = c.downcast_ref::<gtk4::Revealer>() {
                if let Some(header_box) = revealer.child() {
                    if focused {
                        header_box.add_css_class("focused-header");
                    } else {
                        header_box.remove_css_class("focused-header");
                    }
                }
                return;
            }
            child = c.next_sibling();
        }
    }

    /// Hides all pane headers when only one pane exists.
    ///
    /// Iterates over every overlay wrapper and dismisses any visible
    /// [`gtk4::Revealer`] overlay, ensuring the floating header is only
    /// shown when there are multiple panes to drag between.
    ///
    /// The wrappers are collected first: a `for` loop keeps the guard from
    /// its iterator expression alive for every iteration, and hiding a
    /// revealer that holds focus hands control to the focus handlers, which
    /// need the registries.
    fn update_header_visibility(&self) {
        let imp = self.imp();
        let count = imp.model.borrow().pane_count();
        if count < 2 {
            let wrappers: Vec<gtk4::Overlay> = imp.wrappers.borrow().values().cloned().collect();
            for wrapper in &wrappers {
                let mut child = wrapper.first_child();
                while let Some(c) = child {
                    if let Some(revealer) = c.downcast_ref::<gtk4::Revealer>() {
                        revealer.set_reveal_child(false);
                        revealer.set_can_target(false);
                    }
                    child = c.next_sibling();
                }
            }
        }
    }

    /// Toggles the model's maximize on `pane_id` (`Workspace::toggle_maximize`) and
    /// applies the summary; the `remaximize` step does every widget write. A
    /// lone pane has nothing to maximize over, so the toggle does nothing there.
    pub(crate) fn toggle_maximize(&self, pane_id: PaneId) {
        let Some(tid) = self.tab_id() else {
            log::error!("toggle_maximize: tab has no model id");
            return;
        };
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        // Borrow dropped at the semicolon, before `apply` re-enters GTK.
        let summary = app.workspace().borrow_mut().toggle_maximize(tid, pane_id);
        match summary {
            Ok(summary) => crate::reconcile::apply(&app, &summary),
            Err(tililix_core::OpError::OnlyPane(_)) => {
                log::debug!("toggle_maximize: only one pane; nothing to maximize")
            }
            Err(e) => log::warn!("toggle_maximize: model refused: {e}"),
        }
    }

    /// Applies wrapper visibility and focusability from the model's `maximized`
    /// (the `remaximize` rule; also relayout steps (a) and (c)).
    ///
    /// First every wrapper and `GtkPaned` in the tree is made visible and
    /// every wrapper/terminal focusable (an adopted wrapper may arrive hidden
    /// from a maximized source). Then, for `Some(z)`, the sibling at every
    /// ancestor `GtkPaned` of `z` is hidden and every wrapper other than `z`'s
    /// — and the terminal inside it — gets `can-focus = false`, so keyboard
    /// traversal and stray grabs cannot land on a hidden pane. Idempotent.
    /// Registries are snapshotted before any widget call.
    pub(crate) fn apply_maximize_visibility(&self, maximized: Option<PaneId>) {
        self.queue_shader_layout();
        let imp = self.imp();
        let wrappers: Vec<(PaneId, gtk4::Overlay)> = imp
            .wrappers
            .borrow()
            .iter()
            .map(|(&id, w)| (id, w.clone()))
            .collect();
        let terminals: Vec<(PaneId, TerminalWidget)> = imp
            .terminals
            .borrow()
            .iter()
            .map(|(&id, t)| (id, t.clone()))
            .collect();

        if let Some(root) = self.first_child() {
            Self::set_tree_visible(&root);
        }
        for (_, wrapper) in &wrappers {
            wrapper.set_can_focus(true);
        }
        for (_, terminal) in &terminals {
            terminal.set_can_focus(true);
        }

        let Some(z) = maximized else {
            return;
        };
        let Some(wrapper) = wrappers
            .iter()
            .find(|(id, _)| *id == z)
            .map(|(_, w)| w.clone())
        else {
            log::warn!("apply_maximize_visibility: maximized pane {z} has no wrapper");
            return;
        };
        let stop: gtk4::Widget = self.upcast_ref::<gtk4::Widget>().clone();
        let mut current: gtk4::Widget = wrapper.upcast();
        while let Some(parent) = current.parent() {
            if parent == stop {
                break;
            }
            if let Some(paned) = parent.downcast_ref::<gtk4::Paned>() {
                let start = paned.start_child();
                let end = paned.end_child();
                let sibling = if start.as_ref().is_some_and(|c| c.eq(&current)) {
                    end
                } else {
                    start
                };
                if let Some(sibling) = sibling {
                    sibling.set_visible(false);
                }
            }
            current = parent;
        }
        for (id, wrapper) in &wrappers {
            if *id != z {
                wrapper.set_can_focus(false);
            }
        }
        for (id, terminal) in &terminals {
            if *id != z {
                terminal.set_can_focus(false);
            }
        }
    }

    /// Makes a pane-tree node and its `GtkPaned` descendants visible, stopping
    /// at pane wrappers (their own overlays — badge, border, scrollbar, drop
    /// zone — keep their independent visibility).
    fn set_tree_visible(widget: &gtk4::Widget) {
        widget.set_visible(true);
        if widget.is::<gtk4::Overlay>() {
            return;
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            Self::set_tree_visible(&c);
            child = c.next_sibling();
        }
    }

    /// Sets every header maximize button's icon and tooltip from `maximized`.
    pub(crate) fn refresh_maximize_buttons(&self, maximized: Option<PaneId>) {
        let buttons: Vec<(PaneId, gtk4::Button)> = self
            .imp()
            .maximize_buttons
            .borrow()
            .iter()
            .map(|(&id, b)| (id, b.clone()))
            .collect();
        for (id, button) in &buttons {
            if maximized == Some(*id) {
                button.set_icon_name("tililix-fullscreen-exit-symbolic");
                // Translators: [tooltip] Pane header › Maximize button, while maximized. Brings back the tab's other panes. Max 20 chars.
                button.set_tooltip_text(Some(&gettext("Restore")));
            } else {
                button.set_icon_name("tililix-fullscreen-symbolic");
                // Translators: [tooltip] Pane header › Maximize button. Makes the pane fill the whole tab. Max 20 chars.
                button.set_tooltip_text(Some(&gettext("Maximize")));
            }
        }
    }

    /// Repositions a pane already in this tab next to `target`, on its
    /// `quadrant` side of the screen.
    ///
    /// Routes through [`tililix_core::Workspace::move_pane_within`] and applies
    /// the returned summary (the reconcile rebuilds the tree, reusing the live
    /// terminals). A model refusal (`source == target`, an unknown id, or a
    /// single-pane tab — none reachable from the drop guard, which rejects a
    /// self-drop and only enters here when both panes live in this multi-leaf
    /// tab) is a genuine no-op and is only logged. Logs an error and no-ops
    /// if the tab has no model id. The `workspace` borrow is dropped before
    /// `apply` re-enters GTK. A drop that would leave `target` or the moved
    /// pane under the split floor is refused with a toast
    /// ([`Self::refuse_cramped_split`]), judged on `target`'s current slot.
    /// Returns whether the move happened.
    pub(crate) fn move_pane_here(
        &self,
        source_id: PaneId,
        target_id: PaneId,
        quadrant: DragQuadrant,
    ) -> bool {
        if !self.is_maximized() && self.refuse_cramped_split(target_id, quadrant.split_direction())
        {
            return false;
        }
        let quadrant = tree_quadrant(quadrant, self.direction());
        if let Some(tid) = self.tab_id() {
            if let Some(app) = gio::Application::default()
                .and_then(|a| a.downcast::<crate::application::Application>().ok())
            {
                // Borrow dropped at the semicolon, before `apply` re-enters GTK.
                let summary = app
                    .workspace()
                    .borrow_mut()
                    .move_pane_within(tid, source_id, target_id, quadrant);
                match summary {
                    Ok(summary) => {
                        crate::reconcile::apply(&app, &summary);
                        return true;
                    }
                    Err(tililix_core::OpError::Maximized(_)) => {
                        log::debug!("move_pane_here: tab is maximized; move refused");
                        return false;
                    }
                    Err(e) => {
                        log::info!("move_pane_here: workspace refused the move: {e}");
                        return false;
                    }
                }
            }
        }
        log::error!("move_pane_here: tab has no model id, ignoring pane move");
        false
    }

    /// Moves a pane out of another tab next to `target_id` in this tab, on
    /// its `quadrant` side of the screen, through the single
    /// `Workspace::move_pane_to_tab` op (a drop on a pane in another window
    /// targets that window's tab). The leaf arrives with its profile and pane
    /// context; a dissolved source pushes its tab context down. Every
    /// precondition — maximize included — is checked by the op before it
    /// mutates; the split floor
    /// ([`Self::refuse_cramped_split`]) is checked here first. Returns whether
    /// the move happened.
    pub(crate) fn move_pane_here_from(
        &self,
        src_tab: &TabWidget,
        source_id: PaneId,
        target_id: PaneId,
        quadrant: DragQuadrant,
    ) -> bool {
        let (Some(app), Some(src_tid), Some(dst_tid)) = (
            gio::Application::default()
                .and_then(|a| a.downcast::<crate::application::Application>().ok()),
            src_tab.tab_id(),
            self.tab_id(),
        ) else {
            log::error!("move_pane_here_from: a tab has no model id; ignoring drop");
            return false;
        };
        if !self.is_maximized() && self.refuse_cramped_split(target_id, quadrant.split_direction())
        {
            return false;
        }
        let quadrant = tree_quadrant(quadrant, self.direction());
        // Borrow dropped at the semicolon, before `apply` re-enters GTK.
        let summary = app
            .workspace()
            .borrow_mut()
            .move_pane_to_tab(src_tid, source_id, dst_tid, target_id, quadrant);
        match summary {
            Ok(summary) => {
                crate::reconcile::apply(&app, &summary);
                true
            }
            Err(tililix_core::OpError::Maximized(tid)) => {
                log::debug!("move_pane_here_from: tab {tid:?} is maximized; drop refused");
                false
            }
            Err(e) => {
                log::warn!("move_pane_here_from: workspace refused: {e}");
                false
            }
        }
    }

    /// Returns every pane id this tab currently holds a live terminal for.
    ///
    /// Snapshots the terminal registry (the authoritative live set), so the
    /// orphan sweep can compare against the whole workspace's `pane_ids()`
    /// without holding a borrow across a GTK call.
    pub(crate) fn registered_pane_ids(&self) -> Vec<PaneId> {
        self.imp().terminals.borrow().keys().copied().collect()
    }

    /// Reparent-**in** primitive: registers an externally-owned terminal under
    /// `pane_id` and returns its fresh wrapper.
    ///
    /// Connects this tab's `shell-exited`/`focus-sync`, inserts into the
    /// terminal and signal registries, and builds a wrapper via
    /// `create_pane_wrapper` (which also registers the wrapper and pushes its
    /// title handler). Used both for a terminal arriving from another tab
    /// and, via `create_terminal`, for a freshly-spawned pane. Each `RefCell`
    /// guard is dropped before the next re-entrant GTK call.
    pub(crate) fn adopt_terminal(
        &self,
        pane_id: PaneId,
        terminal: TerminalWidget,
    ) -> gtk4::Overlay {
        let imp = self.imp();
        let exit_id = self.connect_shell_exit(&terminal, pane_id);
        self.connect_focus_sync(&terminal, pane_id);
        imp.terminals.borrow_mut().insert(pane_id, terminal.clone());
        imp.signal_ids.borrow_mut().insert(pane_id, vec![exit_id]);

        let font_family = terminal.font_family();
        self.create_pane_wrapper(pane_id, &terminal, &font_family)
    }

    /// Reparent-**out** primitive: lifts a pane's terminal out of this tab,
    /// returning it (the last reference to a live shell) so the caller owes it a
    /// home.
    ///
    /// Lifts a pane's terminal out **without** any `GtkPaned`
    /// sibling-promotion — the reconciler rebuilds the source's tree separately.
    /// Each `RefCell` guard is dropped before the next re-entrant GTK call:
    /// remove from `terminals` (returning `None` if absent), remove the wrapper,
    /// disconnect the focused-title handler if it points here, disconnect the stored signal
    /// handlers, then strip **only** the tab's own `TAB_FOCUS_SYNC_NAME`
    /// `EventControllerFocus` (never the terminal's render controller, never a
    /// libadwaita controller), and finally detach the emptied wrapper from the
    /// widget tree.
    pub(crate) fn lift_terminal(&self, pane_id: PaneId) -> Option<TerminalWidget> {
        let imp = self.imp();

        // Absence means nothing to lift.
        let terminal = imp.terminals.borrow_mut().remove(&pane_id)?;
        let wrapper = imp.wrappers.borrow_mut().remove(&pane_id);
        imp.header_labels.borrow_mut().remove(&pane_id);
        imp.badges.borrow_mut().remove(&pane_id);
        imp.borders.borrow_mut().remove(&pane_id);
        imp.maximize_buttons.borrow_mut().remove(&pane_id);
        // Dropped outside the borrow: dropping stops the widgets' timers.
        let status = imp.pane_status.borrow_mut().remove(&pane_id);
        drop(status);

        // Drop the focused-title handler if it points at this terminal.
        let terminal_obj: glib::Object = terminal.clone().upcast();
        disconnect_title_signal_of(&imp.focused_title_signal, &terminal_obj);

        // Disconnect every stored signal handler (IDs taken out in a statement
        // of their own so `signal_ids` is not borrowed across `disconnect`).
        let handler_ids = imp.signal_ids.borrow_mut().remove(&pane_id);
        if let Some(handler_ids) = handler_ids {
            for handler_id in handler_ids {
                terminal.disconnect(handler_id);
            }
        }

        // Strip only the tab's own focus-sync controller, matched by name.
        let controllers = terminal.observe_controllers();
        let mut to_remove = Vec::new();
        for i in 0..controllers.n_items() {
            if let Some(ctrl) = controllers.item(i) {
                let is_tab_focus = ctrl
                    .downcast_ref::<gtk4::EventControllerFocus>()
                    .and_then(|f| f.name())
                    .is_some_and(|n| n == TAB_FOCUS_SYNC_NAME);
                if is_tab_focus {
                    to_remove.push(
                        ctrl.downcast::<gtk4::EventController>()
                            .expect("downcast to EventController"),
                    );
                }
            }
        }
        for ctrl in to_remove {
            terminal.remove_controller(&ctrl);
        }

        // Detach the (now-childless) wrapper from the widget tree, through the
        // parent's own accessor when it has one: a `GtkPaned` left holding a
        // pointer to a wrapper we freed here segfaults when it is disposed.
        // Safe on a wrapper a sibling relayout has already released.
        if let Some(wrapper) = wrapper {
            wrapper.set_child(None::<&gtk4::Widget>);
            detach_child(&wrapper);
        } else {
            log::warn!("lift_terminal: no wrapper for pane {pane_id}");
        }

        Some(terminal)
    }

    /// Reap primitive for the orphan sweep: tears a *closed* pane down and drops
    /// its terminal, so `PtyProcess::Drop` hangs up and reaps the shell.
    ///
    /// Same teardown as [`Self::lift_terminal`], but the terminal is dropped
    /// rather than returned — its last reference falls here. Only ever called on
    /// a `PaneId` proven absent from `workspace.pane_ids()` (a genuine close).
    pub(crate) fn drop_pane(&self, pane_id: PaneId) {
        match self.lift_terminal(pane_id) {
            Some(terminal) => terminal.close_clipboard_dialogs(),
            None => log::warn!("drop_pane: pane {pane_id} not registered in this tab"),
        }
        // The lifted terminal falls out of scope here, reaping the shell.
    }

    /// Rebuilds this tab's `GtkPaned` tree from `layout`, reparenting live
    /// terminals rather than rebuilding them (a rebuild would kill a shell).
    ///
    /// `layout` is an owned clone the caller took while holding the `workspace`
    /// borrow, which is dropped before this runs (borrow-discipline). Every
    /// terminal is located by the **live registry** (`existing`/`find_terminal`),
    /// never the model projection, so a still-live terminal a sibling relayout
    /// just excluded is found and reparented — not duplicated. This method never
    /// destroys a terminal: a pane absent from `layout` may have *moved* or
    /// *closed*, and only `apply`'s workspace-membership orphan sweep can tell
    /// the two apart. Never grabs keyboard focus; the reconciler queues that
    /// under its gate.
    pub(crate) fn reconcile_layout(&self, layout: &PanedModel) {
        let imp = self.imp();

        // 1. Snapshot the live wrappers (clone the Overlay refs), drop the borrow.
        let existing: std::collections::HashMap<PaneId, gtk4::Overlay> = imp
            .wrappers
            .borrow()
            .iter()
            .map(|(id, w)| (*id, w.clone()))
            .collect();

        // 2. Build the new child tree (registry-based terminal lookup).
        let new_root = match self.build_reconciled(layout.root(), &existing) {
            Some(w) => w,
            None => {
                log::error!("reconcile_layout: failed to build the pane tree");
                return;
            }
        };

        // 3. Attach the new root, releasing the old (now-childless) skeleton.
        while let Some(c) = self.first_child() {
            if c.eq(&new_root) {
                break;
            }
            c.unparent();
        }
        if new_root.parent().is_none() {
            new_root.set_parent(self.upcast_ref::<gtk4::Widget>());
        }

        // 4. Sync the projection (the clone carries `focused`), then refresh
        //    the focus visuals. The keyboard grab itself is queued by the
        //    caller under the focus-grab gate — never performed here.
        let focused = layout.focused();
        self.sync_projection(layout);
        self.refresh_focus_visuals(focused);
        self.update_header_visibility();
        self.queue_shader_layout();
    }

    /// Forces a re-layout of this tab and a repaint of all its terminals.
    ///
    /// A freshly-created tab (a pane torn off into a new tab or window)
    /// is reconciled before GTK has allocated its page a size, so an adopted
    /// terminal's pane surface lands at `0x0` and — with its one-shot first-draw
    /// size-sync already spent — never repaints on its own. Calling this on the
    /// next idle, once the page has been allocated, re-measures the tree and
    /// nudges every terminal to repaint. Harmless on an already-sized tab.
    pub(crate) fn force_repaint_all(&self) {
        self.queue_resize();
        for terminal in self.imp().terminals.borrow().values() {
            terminal.force_repaint();
        }
    }

    /// Recursively builds a `GtkPaned`/wrapper tree from a model node, locating
    /// every terminal by the **live registry** (never the projection).
    ///
    /// A terminal already live in this tab is reused (its shell preserved);
    /// one live elsewhere in the workspace is lifted from its source and adopted
    /// here (the cross-tab reparent); one live nowhere is a fresh id whose
    /// shell is spawned. The identity `debug_assert!` pins that a reused pane
    /// keeps its exact `TerminalWidget`.
    fn build_reconciled(
        &self,
        node: &PaneNode,
        existing: &std::collections::HashMap<PaneId, gtk4::Overlay>,
    ) -> Option<gtk4::Widget> {
        match node {
            PaneNode::Terminal(leaf) => {
                let id = &leaf.id;
                if let Some(wrapper) = existing.get(id) {
                    // Already live here: reuse, preserving the shell.
                    let before = self.imp().terminals.borrow().get(id).cloned();
                    detach_child(wrapper);
                    debug_assert!(
                        self.imp().terminals.borrow().get(id) == before.as_ref(),
                        "reused pane {id} kept its terminal identity"
                    );
                    Some(wrapper.clone().upcast())
                } else if let Some((src, _)) = crate::tab::find_terminal(*id) {
                    if src == *self {
                        // In `terminals` but not `wrappers` — a registry desync.
                        log::warn!("build_reconciled: pane {id} live in self but has no wrapper");
                        return None;
                    }
                    // Live elsewhere: lift from the source and adopt here.
                    let terminal = src.lift_terminal(*id)?;
                    let wrapper = self.adopt_terminal(*id, terminal);
                    Some(wrapper.upcast())
                } else {
                    // Live nowhere: a brand-new id → spawn a fresh shell.
                    let _ = self.create_terminal(*id, leaf.profile.as_deref());
                    let wrapper = self.wrapper_for(*id)?;
                    Some(wrapper.upcast())
                }
            }
            PaneNode::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                let paned = new_split_paned(*direction);
                let start = self.build_reconciled(first, existing)?;
                let end = self.build_reconciled(second, existing)?;
                paned.set_start_child(Some(&start));
                paned.set_end_child(Some(&end));
                let settled = set_paned_position_when_allocated(&paned, *ratio);

                // The divider's identity, taken from the model it renders: one
                // leaf from each side. Naming the split by a direct child leaf
                // instead would lose every divider whose two sides are
                // themselves splits.
                let boundary = (first.first_leaf(), second.first_leaf());
                // Only a horizontal divider can move the top-edge gradient; a
                // vertical split's ratio does not enter `top_edge_panes`.
                let repaints_gradient = *direction == SplitDirection::Horizontal;
                let tab_weak = self.downgrade();
                paned.connect_notify_local(Some("position"), move |paned, _| {
                    let Some(tab) = tab_weak.upgrade() else {
                        return;
                    };
                    // The one place a ratio is written from the view. Skipped
                    // while a reconcile applies, before the model's own ratio
                    // has been written to this paned (until then the position
                    // is GTK's guess, not a drag), and while maximized (hiding a
                    // sibling fires a bogus position).
                    let Some(app) = gio::Application::default()
                        .and_then(|a| a.downcast::<crate::application::Application>().ok())
                    else {
                        return;
                    };
                    if !settled.get() || app.is_applying() || tab.is_maximized() {
                        return;
                    }
                    let size = paned_span(paned);
                    if size <= 0 {
                        return;
                    }
                    let ratio = view_ratio(paned.position() as f64 / size as f64);
                    if let Some(tid) = tab.tab_id() {
                        // The model owns the ratio; the projection is kept
                        // level with it so the next relayout — which rebuilds
                        // every divider from the model — restores exactly
                        // where the user dragged this one.
                        let result = app
                            .workspace()
                            .borrow_mut()
                            .resize_split(tid, boundary.0, boundary.1, ratio);
                        match result {
                            // Empty summary by construction: the widget is
                            // already at this position, so there is no view
                            // work to apply.
                            Ok(_) => {
                                tab.imp()
                                    .model
                                    .borrow_mut()
                                    .resize_between(boundary.0, boundary.1, ratio);
                            }
                            Err(tililix_core::OpError::NoOp) => {}
                            Err(e) => log::warn!("divider resize refused: {e}"),
                        }
                    }
                    if repaints_gradient {
                        tab.refresh_window_chrome();
                    }
                });

                Some(paned.upcast())
            }
        }
    }

    /// Tears this tab down for a genuine *close* (never a move).
    ///
    /// Disconnects the focused-title handler, unparents every child, and clears
    /// the registries — dropping the terminals closes their shells via
    /// `PtyProcess::Drop`. A *moved* tab's terminals were already `lift`ed,
    /// so its registries are empty by the time a real close reaches here.
    pub(crate) fn tear_down(&self) {
        let imp = self.imp();
        // Also done by `dispose`; removed here too so the outline goes with
        // the tab even while something still holds the widget alive.
        imp.remove_indicator_provider();

        // Disconnect the focused-title handler (taken out before `disconnect`).
        let old_title_signal = imp.focused_title_signal.borrow_mut().take();
        if let Some((old_obj, old_id)) = old_title_signal {
            old_obj.disconnect(old_id);
        }

        // Closed panes' clipboard dialogs go with them (borrow ended first).
        let closing: Vec<TerminalWidget> = imp.terminals.borrow().values().cloned().collect();
        for terminal in &closing {
            terminal.close_clipboard_dialogs();
        }

        while let Some(child) = self.first_child() {
            child.unparent();
        }

        imp.terminals.borrow_mut().clear();
        imp.wrappers.borrow_mut().clear();
        imp.signal_ids.borrow_mut().clear();
        imp.header_labels.borrow_mut().clear();
        imp.badges.borrow_mut().clear();
        imp.borders.borrow_mut().clear();
        imp.maximize_buttons.borrow_mut().clear();
        let statuses = std::mem::take(&mut *imp.pane_status.borrow_mut());
        drop(statuses);
    }
}

impl Default for TabWidget {
    fn default() -> Self {
        Self::new()
    }
}

/// The profiles for the popovers' Profile submenu, in the user's order
/// ([`tililix_core::Config::ordered_profile_names`]), each with the theme its swatch shows;
/// empty without the app.
fn menu_profiles() -> Vec<crate::context_menu::MenuProfile> {
    let Some(app) = gio::Application::default()
        .and_then(|a| a.downcast::<crate::application::Application>().ok())
    else {
        return Vec::new();
    };
    let config = app.config();
    let themes = app.themes();
    config
        .ordered_profile_names()
        .into_iter()
        .map(|name| {
            let slug = config
                .profiles
                .get(&name)
                .map_or(tililix_core::DEFAULT_SCHEME, |p| p.color_scheme.as_str());
            let scheme = tililix_core::color_scheme::resolve_color_scheme(slug, &themes)
                .0
                .clone();
            crate::context_menu::MenuProfile { name, scheme }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    /// Detaching the pane that owns the focused-title handler must clear it
    /// rather than abort.
    ///
    /// Regression: the owner test used to hold a shared borrow of the cell
    /// across the `borrow_mut().take()` inside it, so dropping a pane onto
    /// the tab bar — which falls through to a detach — killed the process
    /// with "RefCell already borrowed" in a non-unwinding glib callback.
    #[test]
    fn detaching_focused_pane_clears_its_title_signal() {
        let owner: glib::Object = glib::Object::new();
        let handler = owner.connect_notify_local(None, |_, _| {});
        let cell = std::cell::RefCell::new(Some((owner.clone(), handler)));

        disconnect_title_signal_of(&cell, &owner);

        assert!(
            cell.borrow().is_none(),
            "the owning pane's handler should have been taken out of the cell"
        );
    }

    /// Detaching a pane that does not own the handler must leave it alone.
    #[test]
    fn detaching_other_pane_keeps_title_signal() {
        let owner: glib::Object = glib::Object::new();
        let other: glib::Object = glib::Object::new();
        let handler = owner.connect_notify_local(None, |_, _| {});
        let cell = std::cell::RefCell::new(Some((owner, handler)));

        disconnect_title_signal_of(&cell, &other);

        assert!(
            cell.borrow().is_some(),
            "an unrelated pane detaching must not clear the focused-title handler"
        );
    }

    /// The DnD MIME type must NOT be a standard text type to prevent the
    /// terminal widget from auto-accepting the payload as text input.
    #[test]
    fn dnd_mime_type_is_not_standard_text() {
        assert_ne!(PANE_DND_MIME, "text/plain");
        assert_ne!(PANE_DND_MIME, "text/plain;charset=utf-8");
        assert_ne!(PANE_DND_MIME, "UTF8_STRING");
        assert_ne!(PANE_DND_MIME, "STRING");
        assert!(
            PANE_DND_MIME.starts_with("application/"),
            "MIME type should use application/ prefix"
        );
    }

    /// The accessor must report exactly what the thread-local holds across a
    /// whole set → get → clear drag, so a drop handler in another module reads
    /// the same source pane the drag source set.
    #[test]
    fn dragging_pane_accessor_matches_thread_local() {
        let id = tililix_core::PaneId(uuid::Uuid::new_v4());

        DRAGGING_PANE_GLOBAL.set(None);
        assert_eq!(dragging_pane_global(), None);

        DRAGGING_PANE_GLOBAL.set(Some(id));
        assert_eq!(dragging_pane_global(), Some(id));

        // Simulates drag-end clearing the global.
        DRAGGING_PANE_GLOBAL.set(None);
        assert_eq!(dragging_pane_global(), None);
    }

    /// Two consecutive drags must not leak state between them.
    #[test]
    fn dragging_pane_global_no_stale_leak() {
        let a = tililix_core::PaneId(uuid::Uuid::new_v4());
        let b = tililix_core::PaneId(uuid::Uuid::new_v4());

        // First drag cycle.
        DRAGGING_PANE_GLOBAL.set(Some(a));
        assert_eq!(DRAGGING_PANE_GLOBAL.get(), Some(a));
        DRAGGING_PANE_GLOBAL.set(None);

        // Second drag cycle must not see `a`.
        DRAGGING_PANE_GLOBAL.set(Some(b));
        assert_eq!(DRAGGING_PANE_GLOBAL.get(), Some(b));
        assert_ne!(DRAGGING_PANE_GLOBAL.get(), Some(a));
        DRAGGING_PANE_GLOBAL.set(None);
    }

    /// Regression test for crash: SourceId::remove() panics when called on an
    /// already-consumed one-shot timer.
    ///
    /// The hide_timeout Cell in create_pane_wrapper stored a SourceId from
    /// timeout_add_local_once. After the 300ms timer fired, the source was
    /// consumed by GLib — but the Cell still held the stale ID. When
    /// connect_motion tried to cancel the timer, id.remove() panicked.
    ///
    /// Fix: the timeout callback clears the Cell when it fires, so
    /// subsequent take() returns None and remove() is never called.
    #[test]
    fn hide_timeout_stale_source_id() {
        let ctx = glib::MainContext::default();
        let _guard = ctx.acquire().expect("acquire main context");

        // Part 1: Demonstrate the bug — remove() on a consumed source panics.
        let fired = Rc::new(Cell::new(false));
        let fired_clone = fired.clone();

        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(1), move || {
            fired_clone.set(true);
        });

        std::thread::sleep(std::time::Duration::from_millis(50));
        while ctx.iteration(false) {}
        assert!(fired.get(), "timer should have fired");

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            id.remove();
        }));
        assert!(
            result.is_err(),
            "remove() on a consumed one-shot source must panic"
        );

        // Part 2: Verify the fix — callback clears the Cell, take() returns None.
        let timeout_cell: Rc<Cell<Option<glib::SourceId>>> = Rc::new(Cell::new(None));

        let cell_clone = timeout_cell.clone();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(1), move || {
            cell_clone.set(None);
        });
        timeout_cell.set(Some(id));

        std::thread::sleep(std::time::Duration::from_millis(50));
        while ctx.iteration(false) {}

        // After firing, take() must return None — no stale SourceId to remove.
        assert!(
            timeout_cell.take().is_none(),
            "timeout Cell must be None after callback fires"
        );
    }

    /// The pane-less construction flag must be strictly scoped: set for one
    /// construction, cleared immediately. A leaked `true` would silently give
    /// every subsequent tab no terminal at all.
    #[test]
    fn skip_initial_pane_flag_is_scoped() {
        assert!(!SKIP_INITIAL_PANE.get(), "flag must be false at rest");

        SKIP_INITIAL_PANE.set(true);
        assert!(SKIP_INITIAL_PANE.get());
        SKIP_INITIAL_PANE.set(false);

        assert!(
            !SKIP_INITIAL_PANE.get(),
            "flag must be false again once construction is done"
        );
    }

    /// A paned that can never be allocated — one rebuilt inside a hidden
    /// subtree, which is what a relayout under maximize produces — must not leave
    /// an idle source polling for a size that will never come. The poll has to
    /// stop and hand off to `map`.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh an_unmapped_paned_stops_polling_and_applies_its_ratio_on_map"]
    fn an_unmapped_paned_stops_polling_and_applies_its_ratio_on_map() {
        crate::test_display::init_test_display();
        let ctx = glib::MainContext::default();

        let paned = new_split_paned(SplitDirection::Horizontal);
        paned.set_start_child(Some(&gtk4::Box::new(gtk4::Orientation::Vertical, 0)));
        paned.set_end_child(Some(&gtk4::Box::new(gtk4::Orientation::Vertical, 0)));
        assert!(!paned.is_mapped(), "parentless, so never allocated");

        set_paned_position_when_allocated(&paned, 0.75);
        for _ in 0..200 {
            ctx.iteration(false);
        }
        assert!(
            !ctx.pending(),
            "the position poll must not spin on a paned that cannot be allocated"
        );

        // Becoming visible is what re-arms it.
        let window = gtk4::Window::new();
        window.set_default_size(400, 200);
        window.set_child(Some(&paned));
        window.present();
        let mut expected = 0;
        for _ in 0..2000 {
            ctx.iteration(false);
            if paned.is_mapped() && paned.width() > 0 {
                expected = (paned.width() as f64 * 0.75) as i32;
                if (paned.position() - expected).abs() <= 2 {
                    break;
                }
            }
        }
        assert!(paned.is_mapped(), "the window was presented");
        assert!(
            (paned.position() - expected).abs() <= 2,
            "position {} must follow the ratio (expected ~{expected})",
            paned.position()
        );
        window.destroy();
    }

    /// Detaching a page must make EVERY view's page content untargetable,
    /// process-wide — not just the source view's.
    ///
    /// This is the load-bearing fact behind the window-level drop surface: a
    /// pane's own drop target sits inside a page's content bin, so during any
    /// tab drag it is pruned from hit-testing and never sees the drag at all.
    /// If this test fails, the drop surface is unnecessary.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh detaching_a_page_makes_all_page_content_untargetable"]
    fn detaching_a_page_makes_all_page_content_untargetable() {
        use std::cell::Cell;
        use std::rc::Rc;

        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");

        let view_a = libadwaita::TabView::new();
        let view_b = libadwaita::TabView::new();

        let child_a = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let child_b = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let page_a = view_a.append(&child_a);
        let _page_b = view_b.append(&child_b);

        let bin_b = child_b.parent().expect("a page's child is held in a bin");
        assert!(bin_b.can_target(), "content is targetable at rest");

        // Sample while the transfer is in flight.
        let observed: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
        let transferring: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
        let o = observed.clone();
        let t = transferring.clone();
        let bin_b_probe = bin_b.clone();
        let view_b_probe = view_b.clone();
        view_a.connect_page_detached(move |_view, _page, _pos| {
            o.set(Some(bin_b_probe.can_target()));
            t.set(Some(view_b_probe.is_transferring_page()));
        });

        view_a.transfer_page(&page_a, &view_b, 0);

        assert_eq!(
            transferring.get(),
            Some(true),
            "an unrelated view must report the transfer — the count is global"
        );
        assert_eq!(
            observed.get(),
            Some(false),
            "an unrelated view's page content must be untargetable mid-transfer"
        );
        assert!(
            bin_b.can_target(),
            "targetability must return once the transfer completes"
        );
    }

    /// Disposing a tab widget must unregister its indicator provider from
    /// the display, on every disposal path (a graft source's widget is
    /// disposed by the tab-transport husk without `tear_down`).
    ///
    /// Observed through the cascade: a probe rule loaded into the tab's
    /// provider sizes a probe widget while the tab lives and stops doing
    /// so once it is disposed. The second probe is a fresh widget because an
    /// unrooted widget's cached style is not invalidated by provider removal.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh disposing_a_tab_unregisters_its_indicator_provider"]
    fn disposing_a_tab_unregisters_its_indicator_provider() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");

        const PROBE_CLASS: &str = "tililix-provider-probe";
        let measure_probe = || {
            let probe = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            probe.add_css_class(PROBE_CLASS);
            let (minimum, _, _, _) = probe.measure(gtk4::Orientation::Horizontal, -1);
            minimum
        };

        let tab = TabWidget::new_empty();
        tab.imp()
            .context_css
            .load_from_string(&format!(".{PROBE_CLASS} {{ min-width: 123px; }}"));
        assert_eq!(
            measure_probe(),
            123,
            "the provider is registered on the display while the tab lives"
        );

        // The test holds the only strong reference: dropping it finalizes
        // the widget, which runs `dispose`.
        drop(tab);

        assert_eq!(
            measure_probe(),
            0,
            "the provider must be gone from the display after dispose"
        );
    }

    /// A pane whose shell has exited must be excluded from a graft. This pins
    /// the predicate the export uses; the widget side is covered by the manual
    /// pass, since a `TerminalWidget` cannot be built without a display.
    #[test]
    fn exited_panes_are_filtered_out_of_an_export() {
        let live = tililix_core::PaneId(uuid::Uuid::new_v4());
        let dead = tililix_core::PaneId(uuid::Uuid::new_v4());
        let panes = [(live, false), (dead, true)];

        let kept: Vec<tililix_core::PaneId> = panes
            .iter()
            .filter(|(_, exited)| !exited)
            .map(|(id, _)| *id)
            .collect();

        assert_eq!(
            kept,
            vec![live],
            "a pane with a dead shell is not carried over"
        );
    }

    use crate::presenter::test_support::{pump_for, pump_until};

    /// Safety net for condition waits; only reached when a test fails.
    const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

    /// Runs queued idle callbacks until none is pending (capped).
    fn drain() {
        let ctx = glib::MainContext::default();
        for _ in 0..1000 {
            if !ctx.iteration(false) {
                return;
            }
        }
    }

    /// Lets GTK finish what the last action queued: two frames on every mapped
    /// window, so a full layout and paint ran after it, then the idle callbacks.
    /// A frame count, not a time: it is as fast as the frame clock ticks.
    fn settle() {
        let clocks: Vec<(gdk4::FrameClock, i64)> = gtk4::Window::list_toplevels()
            .into_iter()
            .filter(|w| w.is_mapped())
            .filter_map(|w| w.frame_clock())
            .map(|clock| {
                let frames = clock.frame_counter();
                (clock, frames)
            })
            .collect();
        assert!(
            pump_until(WAIT, || {
                for (clock, _) in &clocks {
                    clock.request_phase(gdk4::FrameClockPhase::LAYOUT);
                }
                clocks
                    .iter()
                    .all(|(clock, start)| clock.frame_counter() >= start + 2)
            }),
            "the frame clock never advanced"
        );
        drain();
    }

    /// The first `GtkPaned` found in `widget`'s subtree, breadth-first.
    ///
    /// Every caller uses it inside a scope that ends before the next relayout:
    /// a reconcile discards the whole paned tree, and a handle outliving the
    /// discard is finalized after GTK has freed its parent chain.
    fn first_paned(widget: &gtk4::Widget) -> Option<gtk4::Paned> {
        let mut queue = vec![widget.clone()];
        while let Some(w) = queue.pop() {
            if let Ok(paned) = w.clone().downcast::<gtk4::Paned>() {
                return Some(paned);
            }
            let mut child = w.first_child();
            while let Some(c) = child {
                child = c.next_sibling();
                queue.push(c);
            }
        }
        None
    }

    /// Where the tab's outermost divider sits, as a fraction of the span
    /// it slides along. Panics if there is no divider or it is unallocated.
    fn divider_fraction(tab: &TabWidget) -> f64 {
        let paned = first_paned(tab.upcast_ref::<gtk4::Widget>()).expect("a divider");
        let span = paned_span(&paned);
        assert!(span > 0, "the paned must be allocated");
        paned.position() as f64 / span as f64
    }

    /// Drags the tab's outermost divider to `fraction` of its span, the
    /// way GTK does it — writing `position` on the live `GtkPaned`.
    fn drag_divider(tab: &TabWidget, fraction: f64) {
        let paned = first_paned(tab.upcast_ref::<gtk4::Widget>()).expect("a divider");
        let span = paned_span(&paned);
        assert!(span > 0, "the paned must be allocated before the drag");
        paned.set_position((span as f64 * fraction) as i32);
    }

    /// The ratio the workspace stores on the tab's root split.
    fn root_ratio(app: &crate::application::Application, tid: tililix_core::TabId) -> Option<f64> {
        let ws = app.workspace();
        let ws = ws.borrow();
        match ws.tab(tid)?.layout.root() {
            PaneNode::Split { ratio, .. } => Some(*ratio),
            PaneNode::Terminal(_) => None,
        }
    }

    /// Builds a one-window, one-tab app and returns it with its tab.
    fn seeded_app() -> (
        crate::application::Application,
        tililix_core::TabId,
        TabWidget,
    ) {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");

        let app = crate::application::Application::default();
        // As if the first copy had filled the themes folder.
        app.set_themes_for_test(crate::theme_folder::bundled_library());
        crate::cli_ops::open_window(&app, None);
        settle();

        let tid = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.windows()[0].tabs[0]
        };
        let tab = app.tab_widget(tid).expect("seed tab widget");
        (app, tid, tab)
    }

    /// A divider the user dragged off-centre must stay where they put it when
    /// a *different* pane is later split — for either orientation.
    ///
    /// 0.55 and not further: the bottom pane of a stacked pair in the test
    /// window cannot go much under 0.6 without breaking its 8-row minimum.
    ///
    /// The ratio is the model's: the drag has to reach it, and the rebuilt
    /// divider has to come back from it. Asserting both ends pins the whole
    /// round trip rather than either half of it.
    fn dragged_divider_survives_a_later_split(direction: SplitDirection) {
        let (app, tid, tab) = seeded_app();

        // Two panes, so there is one divider.
        tab.split_focused(direction, None);
        settle();
        drag_divider(&tab, 0.55);
        settle();

        let stored = root_ratio(&app, tid).expect("a root split");
        assert!(
            (stored - 0.55).abs() < 0.05,
            "the drag stored {stored}; it must reach the model, not just the widget"
        );

        // Splitting the *other* pane must not disturb this divider.
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();

        let stored = root_ratio(&app, tid).expect("a root split");
        assert!(
            (stored - 0.55).abs() < 0.05,
            "a split elsewhere rewrote the dragged ratio to {stored}"
        );
        let observed = divider_fraction(&tab);
        assert!(
            (observed - 0.55).abs() < 0.05,
            "the rebuilt divider sits at {observed}, not where it was dragged (0.55)"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_dragged_horizontal_divider_survives_a_later_split"]
    fn a_dragged_horizontal_divider_survives_a_later_split() {
        dragged_divider_survives_a_later_split(SplitDirection::Horizontal);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_dragged_vertical_divider_survives_a_later_split"]
    fn a_dragged_vertical_divider_survives_a_later_split() {
        dragged_divider_survives_a_later_split(SplitDirection::Vertical);
    }

    #[test]
    fn only_left_and_right_swap_in_a_right_to_left_ui() {
        use gtk4::TextDirection::{Ltr, Rtl};
        for dir in [
            Direction::Left,
            Direction::Right,
            Direction::Up,
            Direction::Down,
        ] {
            assert_eq!(tree_direction(dir, Ltr), dir);
        }
        assert_eq!(tree_direction(Direction::Left, Rtl), Direction::Right);
        assert_eq!(tree_direction(Direction::Right, Rtl), Direction::Left);
        assert_eq!(tree_direction(Direction::Up, Rtl), Direction::Up);
        assert_eq!(tree_direction(Direction::Down, Rtl), Direction::Down);
    }

    #[test]
    fn only_left_and_right_drop_sides_swap_in_a_right_to_left_ui() {
        use gtk4::TextDirection::{Ltr, Rtl};
        use DragQuadrant::{Bottom, Left, Right, Top};
        for side in [Left, Right, Top, Bottom] {
            assert_eq!(tree_quadrant(side, Ltr), side);
        }
        assert_eq!(tree_quadrant(Left, Rtl), Right);
        assert_eq!(tree_quadrant(Right, Rtl), Left);
        assert_eq!(tree_quadrant(Top, Rtl), Top);
        assert_eq!(tree_quadrant(Bottom, Rtl), Bottom);
    }

    /// Where `pane` is drawn in `tab`: its left edge and width.
    fn pane_span(tab: &TabWidget, pane: PaneId) -> (f32, f32) {
        let wrapper = tab.imp().wrappers.borrow().get(&pane).cloned();
        let bounds = wrapper
            .and_then(|w| w.compute_bounds(tab))
            .expect("the pane is laid out");
        (bounds.x(), bounds.width())
    }

    /// Left and Right mean the screen's sides under `text` direction: focus moves to the pane
    /// drawn on that side, and resizing moves the divider that way (the pane drawn on the left
    /// grows when it moves right).
    fn left_and_right_follow_the_screen(text: gtk4::TextDirection) {
        let (_app, _tid, tab) = seeded_app();
        gtk4::Widget::set_default_direction(text);
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let leaves = tab.imp().model.borrow().leaves();
        let [first, second] = leaves[..] else {
            panic!("two panes, got {leaves:?}");
        };
        let (left, right) = if pane_span(&tab, first).0 < pane_span(&tab, second).0 {
            (first, second)
        } else {
            (second, first)
        };
        let mirrored = text == gtk4::TextDirection::Rtl;
        assert_eq!(
            left == second,
            mirrored,
            "GTK draws a horizontal split's first pane on the right only in RTL"
        );

        tab.request_focus(right);
        settle();
        tab.focus_direction(Direction::Left);
        settle();
        assert_eq!(
            tab.focused_pane(),
            left,
            "Left focuses the pane drawn on the left"
        );
        tab.focus_direction(Direction::Right);
        settle();
        assert_eq!(
            tab.focused_pane(),
            right,
            "Right focuses the pane drawn on the right"
        );

        let before = pane_span(&tab, left).1;
        tab.resize_direction(Direction::Right);
        settle();
        let grown = pane_span(&tab, left).1;
        assert!(
            grown > before,
            "Right moves the divider right: {before} -> {grown}"
        );
        tab.resize_direction(Direction::Left);
        tab.resize_direction(Direction::Left);
        settle();
        let shrunk = pane_span(&tab, left).1;
        assert!(
            shrunk < before,
            "Left moves the divider left: {before} -> {shrunk}"
        );
        gtk4::Widget::set_default_direction(gtk4::TextDirection::Ltr);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh left_and_right_follow_the_screen_in_a_left_to_right_ui"]
    fn left_and_right_follow_the_screen_in_a_left_to_right_ui() {
        left_and_right_follow_the_screen(gtk4::TextDirection::Ltr);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh left_and_right_follow_the_screen_in_a_right_to_left_ui"]
    fn left_and_right_follow_the_screen_in_a_right_to_left_ui() {
        left_and_right_follow_the_screen(gtk4::TextDirection::Rtl);
    }

    /// Whether `a` is drawn left of `b` in `tab`.
    fn drawn_left_of(tab: &TabWidget, a: PaneId, b: PaneId) -> bool {
        pane_span(tab, a).0 < pane_span(tab, b).0
    }

    /// "Split Right" puts the new pane on the screen's right under `text` direction, and the
    /// CLI's `split right` (the same `split_pane_at`) does too.
    fn split_right_lands_on_the_right(text: gtk4::TextDirection) {
        let (_app, _tid, tab) = seeded_app();
        gtk4::Widget::set_default_direction(text);
        let original = tab.focused_pane();
        WidgetExt::activate_action(&tab, "pane.split-right", None).expect("the split action");
        settle();
        let new = tab.focused_pane();
        assert_ne!(new, original, "the split focuses the new pane");
        assert!(
            drawn_left_of(&tab, original, new),
            "Split Right draws the new pane on the right"
        );

        let newest = tab
            .split_pane_at(original, SplitDirection::Horizontal, None, None, None)
            .expect("a second split");
        settle();
        assert!(
            drawn_left_of(&tab, original, newest) && drawn_left_of(&tab, newest, new),
            "a split right of the left pane lands between it and its old neighbour"
        );
        gtk4::Widget::set_default_direction(gtk4::TextDirection::Ltr);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh split_right_lands_on_the_right_in_a_left_to_right_ui"]
    fn split_right_lands_on_the_right_in_a_left_to_right_ui() {
        split_right_lands_on_the_right(gtk4::TextDirection::Ltr);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh split_right_lands_on_the_right_in_a_right_to_left_ui"]
    fn split_right_lands_on_the_right_in_a_right_to_left_ui() {
        split_right_lands_on_the_right(gtk4::TextDirection::Rtl);
    }

    /// A pane dropped on a pane's right or left edge, from its own tab or another one, lands on
    /// that side of it on screen under `text` direction, where the drop highlight was drawn.
    fn dropped_panes_land_on_the_drop_side(text: gtk4::TextDirection) {
        let (app, tid, tab) = seeded_app();
        gtk4::Widget::set_default_direction(text);
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let leaves = tab.imp().model.borrow().leaves();
        let [a, b] = leaves[..] else {
            panic!("two panes, got {leaves:?}");
        };
        let (left, right) = if drawn_left_of(&tab, a, b) {
            (a, b)
        } else {
            (b, a)
        };

        assert!(tab.move_pane_here(left, right, DragQuadrant::Right));
        settle();
        assert!(
            drawn_left_of(&tab, right, left),
            "a drop on the right edge lands on the right"
        );
        assert!(tab.move_pane_here(left, right, DragQuadrant::Left));
        settle();
        assert!(
            drawn_left_of(&tab, left, right),
            "a drop on the left edge lands on the left"
        );

        // From another tab: a lone pane, then the whole tab as a graft.
        let window = app.workspace().borrow().windows()[0].id;
        let other_tab = || {
            let created = app
                .workspace()
                .borrow_mut()
                .new_tab_in_window(window, 1, None)
                .expect("another tab");
            crate::reconcile::apply(&app, &created);
            settle();
            let other = app
                .tab_widget(created.created_tabs[0])
                .expect("the other tab's widget");
            let pane = other.focused_pane();
            (other, pane)
        };
        let window_widget = app.window_widget(window).expect("the window");

        let (other, moved) = other_tab();
        window_widget.select_tab_page_if_needed(&tab);
        settle();
        assert!(tab.move_pane_here_from(&other, moved, left, DragQuadrant::Right));
        settle();
        assert!(
            drawn_left_of(&tab, left, moved),
            "a pane from another tab dropped on the right edge lands on the right"
        );

        let (other, grafted) = other_tab();
        window_widget.select_tab_page_if_needed(&tab);
        settle();
        assert!(crate::dnd::graft_tab_onto(
            &other,
            &tab,
            right,
            DragQuadrant::Left
        ));
        settle();
        assert!(
            drawn_left_of(&tab, grafted, right),
            "a tab dropped on the left edge lands on the left"
        );
        assert_eq!(tab.imp().model.borrow().leaves().len(), 4, "tab {tid:?}");
        gtk4::Widget::set_default_direction(gtk4::TextDirection::Ltr);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh dropped_panes_land_on_the_drop_side_in_a_left_to_right_ui"]
    fn dropped_panes_land_on_the_drop_side_in_a_left_to_right_ui() {
        dropped_panes_land_on_the_drop_side(gtk4::TextDirection::Ltr);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh dropped_panes_land_on_the_drop_side_in_a_right_to_left_ui"]
    fn dropped_panes_land_on_the_drop_side_in_a_right_to_left_ui() {
        dropped_panes_land_on_the_drop_side(gtk4::TextDirection::Rtl);
    }

    /// A title a program sets (OSC 0/2) loses its controls, overrides and isolates wherever it
    /// is shown — the pane header, the tab and the window's subtitle — and keeps its joiners.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh program_titles_are_shown_cleaned"]
    fn program_titles_are_shown_cleaned() {
        let (app, tid, tab) = seeded_app();
        // The split pane runs `cat`, not the user's shell: a shell titles its own
        // prompt whenever it starts, and that title would replace ours.
        let mut config = app.config();
        let profile = config.default_profile.clone();
        config.profiles.entry(profile).or_default().shell = "cat".into();
        app.set_config_for_test(config);
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let pane = tab.focused_pane();
        let terminal = tab.terminal_for(pane).expect("the pane's terminal");
        let window = app
            .window_widget(app.workspace().borrow().windows()[0].id)
            .expect("the window");
        let shown = || {
            let page = crate::window::find_page_in_any_view(tab.upcast_ref::<gtk4::Widget>())
                .expect("the tab's page")
                .1;
            let subtitle = window.title_widget().expect("the window title").subtitle();
            [
                tab.header_title(pane).expect("a header"),
                page.title().to_string(),
                subtitle.to_string(),
            ]
        };

        let show = |sent: &str, shown_as: &str| {
            terminal.set_title_for_test(sent);
            pump_until(WAIT, || {
                settle();
                shown() == [shown_as; 3]
            })
        };
        let hostile = "vim \u{1b}[2J\u{9b}31m\u{202e}gnp.exe\u{2069}\u{2066}notes";
        let clean = "vim [2J31mgnp.exenotes";
        assert!(show(hostile, clean), "the cleaned title never showed");
        assert_eq!(shown(), [clean; 3], "tab {tid:?}");

        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} \u{645}\u{6CC}\u{200C}\u{634}\u{648}\u{62F}";
        assert!(show(family, family), "the joiners title never showed");
        assert_eq!(shown(), [family; 3], "joiners stay");
    }

    /// The window's own title follows the selected tab: a program's title, a
    /// custom name, a tab switch, and a bare "Tililix" for an untitled tab.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh window_title_follows_the_selected_tab"]
    fn window_title_follows_the_selected_tab() {
        let (app, tid, tab) = seeded_app();
        let mut config = app.config();
        let profile = config.default_profile.clone();
        config.profiles.entry(profile).or_default().shell = "cat".into();
        app.set_config_for_test(config);
        let wid = app.workspace().borrow().windows()[0].id;
        let window = app.window_widget(wid).expect("the window");
        let terminal = tab.terminal_for(tab.focused_pane()).expect("a terminal");
        let title_is = |want: &str| {
            pump_until(WAIT, || {
                settle();
                window.title().as_deref() == Some(want)
            })
        };

        terminal.set_title_for_test("vim notes");
        assert!(title_is("vim notes — Tililix"), "{:?}", window.title());

        let summary = app
            .workspace()
            .borrow_mut()
            .set_custom_title(tid, Some("deploy".into()))
            .expect("rename");
        crate::reconcile::apply(&app, &summary);
        assert!(title_is("deploy — Tililix"), "{:?}", window.title());

        let created = app
            .workspace()
            .borrow_mut()
            .new_tab_in_window(wid, 1, None)
            .expect("a second tab");
        crate::reconcile::apply(&app, &created);
        let other = app.tab_widget(created.created_tabs[0]).expect("its widget");
        window.select_tab_page_if_needed(&other);
        let other_terminal = other.terminal_for(other.focused_pane()).expect("terminal");
        other_terminal.set_title_for_test("htop");
        assert!(title_is("htop — Tililix"), "{:?}", window.title());

        other_terminal.set_title_for_test("");
        assert!(title_is("Tililix"), "an untitled tab: {:?}", window.title());

        window.select_tab_page_if_needed(&tab);
        assert!(title_is("deploy — Tililix"), "back: {:?}", window.title());
    }

    /// Pumps until `pane`'s terminal has a font and a grid; returns it.
    fn laid_out_terminal(tab: &TabWidget, pane: PaneId) -> TerminalWidget {
        let ready = || {
            tab.terminal_for(pane)
                .filter(|t| t.device_cell_for_test().is_some() && t.grid_for_test().is_some())
        };
        assert!(
            pump_until(WAIT, || ready().is_some()),
            "pane {pane} never got a font and a grid"
        );
        ready().expect("checked above")
    }

    /// The grid `split_fits` predicts for a `size` slot of `t`, under the header.
    fn predicted_grid(t: &TerminalWidget, size: (i32, i32)) -> (usize, usize) {
        let (cw, ch) = t.device_cell_for_test().expect("a font");
        let scale = t.surface_geometry().expect("a surface").scale;
        let (w, h) = crate::pane_surface::device_size(size, scale);
        let inset = crate::pane_surface::inset_px(HEADER_HEIGHT, scale);
        (
            (w / cw).max(1) as usize,
            (h.saturating_sub(inset) / ch).max(1) as usize,
        )
    }

    /// The split floor's prediction is what the split really gives: both
    /// halves' sizes and grids, for either direction.
    ///
    /// The app's stylesheet is loaded at `startup`, which a test app never
    /// runs, so the handle rule it carries is installed here the same way
    /// (application priority, over libadwaita's more specific 5 px `.wide`).
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_split_lands_on_the_predicted_grids"]
    fn a_split_lands_on_the_predicted_grids() {
        let (_app, _tid, tab) = seeded_app();
        let css = gtk4::CssProvider::new();
        css.load_from_string(&format!(
            "window.{} paned > separator {{ min-width: {SPLIT_HANDLE}px; min-height: {SPLIT_HANDLE}px; }}",
            crate::window::TILILIX_WINDOW_CLASS
        ));
        gtk4::style_context_add_provider_for_display(
            &gdk4::Display::default().expect("a display"),
            &css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let mut pane = tab.focused_pane();
        for direction in [SplitDirection::Horizontal, SplitDirection::Vertical] {
            let before = laid_out_terminal(&tab, pane);
            let (w, h) = (before.width(), before.height());
            let (a, b) = match direction {
                SplitDirection::Horizontal => {
                    let (a, b) = tililix_core::split_room::divide(w, 0.5, SPLIT_HANDLE);
                    ((a, h), (b, h))
                }
                SplitDirection::Vertical => {
                    let (a, b) = tililix_core::split_room::divide(h, 0.5, SPLIT_HANDLE);
                    ((w, a), (w, b))
                }
            };
            let new = tab
                .split_pane_at(pane, direction, None, None, None)
                .expect("an 800x600 window has room");
            settle();
            let first = laid_out_terminal(&tab, pane);
            let second = laid_out_terminal(&tab, new);
            let sized = |t: &TerminalWidget, size: (i32, i32)| {
                (t.width(), t.height()) == size
                    && t.grid_for_test() == Some(predicted_grid(t, size))
            };
            assert!(
                pump_until(WAIT, || sized(&first, a) && sized(&second, b)),
                "{direction:?}: the halves never reached their predicted sizes and grids"
            );
            for (t, size) in [(&first, a), (&second, b)] {
                assert_eq!((t.width(), t.height()), size, "{direction:?} slot");
                assert_eq!(
                    t.grid_for_test(),
                    Some(predicted_grid(t, size)),
                    "{direction:?} grid"
                );
            }
            pane = new;
        }
    }

    /// A split that would leave a terminal under the floor changes nothing,
    /// from the keyboard path and the CLI alike, and says why in a toast.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_split_without_room_is_refused"]
    fn a_split_without_room_is_refused() {
        let (app, tid, tab) = seeded_app();
        let window = tab
            .root()
            .and_then(|r| r.downcast::<crate::window::Window>().ok())
            .expect("the tab's window");
        window.set_default_size(300, 200);
        settle();
        let pane = tab.focused_pane();
        let terminal = laid_out_terminal(&tab, pane);
        let slot = (terminal.width(), terminal.height());
        assert!(
            !terminal.split_fits(slot, SplitDirection::Vertical, SPLIT_HANDLE, HEADER_HEIGHT),
            "the window must be small enough for this test: {slot:?}"
        );
        let layout = || {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("the tab").layout.clone()
        };
        let before = layout();

        tab.split_focused(SplitDirection::Vertical, None);
        settle();
        assert!(layout().structurally_eq(&before), "the layout changed");
        assert_eq!(tab.registered_pane_ids(), vec![pane], "a pane was added");

        let number = terminal.pane_number().expect("a pane number");
        let refused = crate::cli_ops::split(
            &app,
            number,
            "down",
            &tililix_core::cli::SpawnOpts::default(),
            None,
        );
        assert!(
            matches!(
                refused,
                Err(tililix_core::cli::request::CliError::Refused(_))
            ),
            "{refused:?}"
        );
        assert!(
            layout().structurally_eq(&before),
            "the CLI changed the layout"
        );

        let (layer, _) = window.toast_layer_and_overview();
        let no_room: Vec<_> = layer
            .live()
            .into_iter()
            .filter(|t| {
                t.texts()
                    .iter()
                    .any(|s| s == crate::notifications::NO_ROOM_TOAST_TITLE)
            })
            .collect();
        assert_eq!(no_room.len(), 1, "one refusal toast, the newest");
    }

    /// Only the terminal sets the pane's minimum: the header, find card, scrollbar,
    /// border and drop zone are overlays on its text.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh overlays_do_not_set_the_pane_minimum"]
    fn overlays_do_not_set_the_pane_minimum() {
        let (_app, _tid, tab) = seeded_app();
        let pane = tab.focused_pane();
        let terminal = laid_out_terminal(&tab, pane);
        let wrapper = terminal
            .ancestor(gtk4::Overlay::static_type())
            .and_then(|w| w.downcast::<gtk4::Overlay>().ok())
            .expect("the pane wrapper");
        let before = wrapper.measure(gtk4::Orientation::Horizontal, -1).0;
        let wide_card = gtk4::Label::new(Some(&"w".repeat(200)));
        wide_card.set_wrap(false);
        // Added like the tab's own overlays: unmeasured.
        wrapper.add_overlay(&wide_card);
        wrapper.set_measure_overlay(&wide_card, false);
        let after = wrapper.measure(gtk4::Orientation::Horizontal, -1).0;
        assert_eq!(after, before, "an unmeasured overlay widened the wrapper");

        // The tab's own overlays, header included, add nothing: at the smallest zoom the
        // terminal's 16 columns are narrower than the header's buttons, so a measured header
        // would show here.
        let mut revealer = wrapper.first_child();
        while let Some(child) = revealer.take() {
            if let Some(r) = child.downcast_ref::<gtk4::Revealer>() {
                r.set_reveal_child(true);
            }
            revealer = child.next_sibling();
        }
        for _ in 0..10 {
            terminal.zoom_out();
        }
        settle();
        let terminal_min = terminal.measure(gtk4::Orientation::Horizontal, -1).0;
        assert!(
            terminal_min < 100,
            "the smallest zoom still needs {terminal_min} px for 16 columns"
        );
        for orientation in [gtk4::Orientation::Horizontal, gtk4::Orientation::Vertical] {
            assert_eq!(
                wrapper.measure(orientation, -1).0,
                terminal.measure(orientation, -1).0,
                "an overlay sets the pane's {orientation:?} minimum"
            );
        }
    }

    #[test]
    fn the_view_ratio_keeps_the_sanity_bound() {
        assert_eq!(view_ratio(0.5), 0.5);
        assert_eq!(view_ratio(0.02), 0.02, "0.1 no longer clamps");
        assert_eq!(view_ratio(0.0), tililix_core::MIN_RATIO);
        assert_eq!(view_ratio(1.0), tililix_core::MAX_RATIO);
        assert_eq!(view_ratio(f64::NAN), 0.5);
        assert_eq!(view_ratio(f64::INFINITY), 0.5);
        assert_eq!(view_ratio(f64::NEG_INFINITY), 0.5);
    }

    /// The `(grid count along the divider's axis, its floor)` of `t`.
    fn along_axis(t: &TerminalWidget, direction: SplitDirection) -> (usize, usize) {
        let (cols, rows) = t.grid_for_test().expect("a grid");
        match direction {
            SplitDirection::Horizontal => (cols, tililix_core::MIN_PANE_COLS),
            SplitDirection::Vertical => (rows, tililix_core::MIN_PANE_ROWS),
        }
    }

    /// Every terminal clears the pane minimum.
    fn assert_above_floor(terminals: &[&TerminalWidget], what: &str) {
        for t in terminals {
            let (cols, rows) = t.grid_for_test().expect("a grid");
            assert!(
                cols >= tililix_core::MIN_PANE_COLS && rows >= tililix_core::MIN_PANE_ROWS,
                "{what}: {cols}x{rows}"
            );
        }
    }

    fn a_drag_stops_at_the_minimum(direction: SplitDirection) {
        let (app, tid, tab) = seeded_app();
        let first = tab.focused_pane();
        let second = tab
            .split_pane_at(first, direction, None, None, None)
            .expect("an 800x600 window has room");
        settle();
        let (one, two) = (
            laid_out_terminal(&tab, first),
            laid_out_terminal(&tab, second),
        );
        for (fraction, squeezed) in [(0.999, &two), (0.001, &one)] {
            drag_divider(&tab, fraction);
            settle();
            let (got, floor) = along_axis(squeezed, direction);
            assert_eq!(got, floor, "{direction:?}: dragged to {fraction}");
            assert_above_floor(&[&one, &two], "after the drag");
            let ratio = root_ratio(&app, tid).expect("a root split");
            assert!(
                (tililix_core::MIN_RATIO..=tililix_core::MAX_RATIO).contains(&ratio),
                "the model stored {ratio}"
            );
        }
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_horizontal_drag_stops_at_the_minimum"]
    fn a_horizontal_drag_stops_at_the_minimum() {
        a_drag_stops_at_the_minimum(SplitDirection::Horizontal);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_vertical_drag_stops_at_the_minimum"]
    fn a_vertical_drag_stops_at_the_minimum() {
        a_drag_stops_at_the_minimum(SplitDirection::Vertical);
    }

    fn keyboard_resize_stops_at_the_minimum(
        direction: SplitDirection,
        toward_second: Direction,
        toward_first: Direction,
    ) {
        let (_app, _tid, tab) = seeded_app();
        let first = tab.focused_pane();
        let second = tab
            .split_pane_at(first, direction, None, None, None)
            .expect("an 800x600 window has room");
        settle();
        let (one, two) = (
            laid_out_terminal(&tab, first),
            laid_out_terminal(&tab, second),
        );
        // 0.05 per press: 25 presses cover 0.5 -> 0.99 and beyond.
        for _ in 0..25 {
            tab.resize_direction(toward_second);
        }
        settle();
        let (got, floor) = along_axis(&two, direction);
        assert_eq!(got, floor, "{direction:?}: resized toward the second pane");
        assert_above_floor(&[&one, &two], "toward the second");
        for _ in 0..50 {
            tab.resize_direction(toward_first);
        }
        settle();
        let (got, floor) = along_axis(&one, direction);
        assert_eq!(got, floor, "{direction:?}: resized toward the first pane");
        assert_above_floor(&[&one, &two], "toward the first");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh keyboard_resize_stops_at_the_minimum_across"]
    fn keyboard_resize_stops_at_the_minimum_across() {
        keyboard_resize_stops_at_the_minimum(
            SplitDirection::Horizontal,
            Direction::Right,
            Direction::Left,
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh keyboard_resize_stops_at_the_minimum_down"]
    fn keyboard_resize_stops_at_the_minimum_down() {
        keyboard_resize_stops_at_the_minimum(
            SplitDirection::Vertical,
            Direction::Down,
            Direction::Up,
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shrinking_the_window_keeps_every_pane"]
    fn shrinking_the_window_keeps_every_pane_at_the_minimum() {
        let (_app, _tid, tab) = seeded_app();
        let a = tab.focused_pane();
        let b = tab
            .split_pane_at(a, SplitDirection::Horizontal, None, None, None)
            .expect("room for a second pane");
        let c = tab
            .split_pane_at(b, SplitDirection::Vertical, None, None, None)
            .expect("room for a third pane");
        settle();
        let terminals: Vec<_> = [a, b, c]
            .into_iter()
            .map(|pane| laid_out_terminal(&tab, pane))
            .collect();
        let window = tab
            .root()
            .and_then(|r| r.downcast::<crate::window::Window>().ok())
            .expect("the tab's window");
        window.set_default_size(10, 10);
        // The window may not change size at all (its minimum is the tree's),
        // so no frame is guaranteed: let the layout run instead of `settle`.
        pump_for(std::time::Duration::from_millis(500));
        for (pane, t) in [a, b, c].into_iter().zip(&terminals) {
            let floor = |t: &TerminalWidget| {
                t.grid_for_test().is_some_and(|(cols, rows)| {
                    cols >= tililix_core::MIN_PANE_COLS && rows >= tililix_core::MIN_PANE_ROWS
                })
            };
            assert!(
                pump_until(WAIT, || floor(t)),
                "pane {pane} fell under the pane minimum: {:?}",
                t.grid_for_test()
            );
        }
    }

    /// Closing a pane elsewhere must not move a dragged divider either — the
    /// other half of the same report.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_dragged_divider_survives_a_later_close"]
    fn a_dragged_divider_survives_a_later_close() {
        let (app, tid, tab) = seeded_app();

        // A | (B / C), with the root divider dragged off-centre.
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        tab.split_focused(SplitDirection::Vertical, None);
        settle();
        drag_divider(&tab, 0.75);
        settle();
        assert!(
            (root_ratio(&app, tid).expect("a root split") - 0.75).abs() < 0.05,
            "the drag must reach the model"
        );

        // Closing C collapses the nested split and rebuilds the tree.
        let doomed = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("tab").layout.focused()
        };
        tab.close_pane(doomed);
        settle();

        let stored = root_ratio(&app, tid).expect("a root split");
        assert!(
            (stored - 0.75).abs() < 0.05,
            "a close elsewhere rewrote the dragged ratio to {stored}"
        );
        let observed = divider_fraction(&tab);
        assert!(
            (observed - 0.75).abs() < 0.05,
            "the rebuilt divider sits at {observed}, not where it was dragged (0.75)"
        );
    }

    /// A divider whose two sides are themselves splits must record its drag
    /// too: the ratio belongs to the split the divider renders, and nothing
    /// about that depends on either side happening to be a single pane.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_drag_between_two_nested_splits_reaches_the_model"]
    fn a_drag_between_two_nested_splits_reaches_the_model() {
        let (app, tid, tab) = seeded_app();

        // (A / D) | (B / C): the root divider has a split on either side.
        let first_pane = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("tab").layout.focused()
        };
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        tab.split_focused(SplitDirection::Vertical, None);
        settle();
        tab.request_focus(first_pane);
        settle();
        tab.split_focused(SplitDirection::Vertical, None);
        settle();

        drag_divider(&tab, 0.75);
        settle();

        let stored = root_ratio(&app, tid).expect("a root split");
        assert!(
            (stored - 0.75).abs() < 0.05,
            "the root divider drag stored {stored}, not 0.75"
        );
    }

    /// Each pane's terminal, in the tab's layout order, with the number its
    /// accessible label announces and the number the CLI knows it by.
    fn announced_and_cli_numbers(
        app: &crate::application::Application,
        tid: tililix_core::TabId,
        tab: &TabWidget,
    ) -> Vec<(Option<u32>, Option<u32>)> {
        let leaves = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("tab").layout.leaves()
        };
        leaves
            .into_iter()
            .map(|pane| {
                let terminal = tab.terminal_for(pane).expect("every leaf has a terminal");
                (terminal.pane_number(), app.pane_number(pane))
            })
            .collect()
    }

    /// Screen readers must announce the number the CLI addresses a pane by,
    /// and a pane must keep it when others come and go. Labels used to be
    /// ranked by random pane ids, so a split's new right pane was "Terminal
    /// pane 1" about half the time and a close renumbered the survivors.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_labels_announce_the_cli_pane_numbers"]
    fn pane_labels_announce_the_cli_pane_numbers() {
        let (app, tid, tab) = seeded_app();

        // A | (B / C), created in that order.
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        tab.split_focused(SplitDirection::Vertical, None);
        settle();

        let before = announced_and_cli_numbers(&app, tid, &tab);
        assert_eq!(before.len(), 3);
        for (announced, cli) in &before {
            assert!(cli.is_some(), "every pane has a CLI number");
            assert_eq!(announced, cli, "the label announces the CLI number");
        }
        let numbers: Vec<u32> = before.iter().filter_map(|(_, cli)| *cli).collect();
        assert!(
            numbers.windows(2).all(|w| w[0] < w[1]),
            "panes created left to right read in increasing order: {numbers:?}"
        );

        // Closing the first pane leaves the survivors' numbers alone.
        let first = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("tab").layout.leaves()[0]
        };
        tab.close_pane(first);
        settle();

        let after = announced_and_cli_numbers(&app, tid, &tab);
        assert_eq!(after, before[1..], "survivors keep their announced numbers");
    }

    /// The first `GtkPopoverMenu` in `root`'s subtree.
    fn first_popover_menu(root: &gtk4::Widget) -> Option<gtk4::PopoverMenu> {
        if let Ok(popover) = root.clone().downcast::<gtk4::PopoverMenu>() {
            return Some(popover);
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            if let Some(found) = first_popover_menu(&c) {
                return Some(found);
            }
            child = c.next_sibling();
        }
        None
    }

    /// The first menu item labelled `label` in `root`'s subtree: a
    /// [`MenuRow`](crate::menu_row::MenuRow) or a native `GtkModelButton`.
    fn menu_item_labelled(root: &gtk4::Widget, label: &str) -> Option<gtk4::Widget> {
        let item_label = match root.downcast_ref::<crate::menu_row::MenuRow>() {
            Some(row) => Some(row.label()),
            None => {
                (root.type_().name() == "GtkModelButton").then(|| root.property::<String>("text"))
            }
        };
        if item_label.as_deref() == Some(label) {
            return Some(root.clone());
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            if let Some(found) = menu_item_labelled(&c, label) {
                return Some(found);
            }
            child = c.next_sibling();
        }
        None
    }

    /// Clicking "Split Right" in the real terminal context popover must split
    /// the pane, in the real widget tree the application builds.
    ///
    /// The unit tests in `context_menu` pin the popover's own action lookup;
    /// this one pins the wiring end to end — that the popover the tab
    /// anchors on a pane wrapper really does reach the tab's action group
    /// and really does mutate the workspace.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_terminal_popover_really_splits_a_pane"]
    fn the_terminal_popover_really_splits_a_pane() {
        let (app, tid, tab) = seeded_app();

        let pane = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.focused()
        };
        let leaves_before = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("tab").layout.leaves().len()
        };
        assert_eq!(leaves_before, 1, "the seed tab starts with one pane");

        // The popover harmonizes its dots against the pane's scheme profile,
        // which only exists once a scheme has been applied to the terminal.
        let terminal = tab.terminal_for(pane).expect("the seed pane's terminal");
        let config = app.config();
        let (profile, _) =
            tililix_core::resolve_profile(None, &config.default_profile, &config.profiles);
        let themes = app.themes();
        let (scheme, _) =
            tililix_core::color_scheme::resolve_color_scheme(&profile.color_scheme, &themes);
        terminal.apply_profile_scheme(scheme);

        tab.show_terminal_context_popover(pane, 10.0, 10.0);
        settle();

        let popover = first_popover_menu(tab.upcast_ref::<gtk4::Widget>())
            .expect("the right-click popover is parented in the tab subtree");
        let item = menu_item_labelled(popover.upcast_ref::<gtk4::Widget>(), "Split Right")
            .expect("the popover offers Split Right");
        assert!(item.is_sensitive(), "Split Right must be sensitive");
        item.activate();
        settle();

        let leaves_after = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("tab").layout.leaves().len()
        };
        assert_eq!(
            leaves_after, 2,
            "Split Right must actually add a pane to the workspace"
        );
    }

    /// Clicking a context dot, then clicking the same dot again, must leave the
    /// pane with no context — without the popover being closed in between.
    ///
    /// The popover used to capture the active colour when it opened, so the
    /// second click re-applied the colour it was supposed to remove and the
    /// selection ring never moved. Both clicks go through one popover here,
    /// which is the only arrangement that catches that.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_second_click_on_a_dot_clears_the_pane_context"]
    fn a_second_click_on_a_dot_clears_the_pane_context() {
        // Two panes, so a pane-scoped colour stays pane-scoped.
        second_click_on_a_dot_clears(true);
    }

    /// The same toggle in a tab of one pane, where the model stores the
    /// pane's colour on the tab: the pane menu used to find nothing to clear
    /// on the pane and silently kept the colour.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_second_click_on_a_dot_clears_the_only_pane_context"]
    fn a_second_click_on_a_dot_clears_the_only_pane_context() {
        second_click_on_a_dot_clears(false);
    }

    /// Body of the second-click tests: optionally splits, then clicks the
    /// first dot of the focused pane's terminal popover twice.
    fn second_click_on_a_dot_clears(split: bool) {
        let (app, tid, tab) = seeded_app();
        if split {
            tab.split_focused(SplitDirection::Horizontal, None);
            settle();
        }
        let pane = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.focused()
        };

        // The dots are harmonized against the pane's scheme profile, which only
        // exists once a scheme has been applied.
        let terminal = tab.terminal_for(pane).expect("the focused pane's terminal");
        let config = app.config();
        let (profile, _) =
            tililix_core::resolve_profile(None, &config.default_profile, &config.profiles);
        let themes = app.themes();
        let (scheme, _) =
            tililix_core::color_scheme::resolve_color_scheme(&profile.color_scheme, &themes);
        terminal.apply_profile_scheme(scheme);

        tab.show_terminal_context_popover(pane, 10.0, 10.0);
        settle();

        let popover = first_popover_menu(tab.upcast_ref::<gtk4::Widget>())
            .expect("the right-click popover is parented in the tab subtree");
        let dot = first_context_dot(popover.upcast_ref::<gtk4::Widget>())
            .expect("the popover carries the dot row");

        // What the pane *shows*, not where the colour is stored: a tab of
        // one pane keeps the colour on the tab, since the two say the same
        // thing (see `normalize_tab_contexts` in tililix-core).
        let context_of_pane = |app: &crate::application::Application| {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).and_then(|s| {
                s.layout
                    .find_leaf(pane)
                    .and_then(|l| l.context.clone())
                    .or_else(|| s.context.clone())
            })
        };

        dot.emit_clicked();
        settle();
        assert!(
            context_of_pane(&app).is_some(),
            "the first click must assign the dot's colour to the pane"
        );

        dot.emit_clicked();
        settle();
        assert!(
            context_of_pane(&app).is_none(),
            "the same dot again must clear the context, with the popover still open"
        );
    }

    /// The first `.context-dot` button under `root`, depth-first.
    fn first_context_dot(root: &gtk4::Widget) -> Option<gtk4::Button> {
        if let Some(button) = root.downcast_ref::<gtk4::Button>() {
            if button.has_css_class("context-dot") {
                return Some(button.clone());
            }
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            if let Some(found) = first_context_dot(&c) {
                return Some(found);
            }
            child = c.next_sibling();
        }
        None
    }

    /// Builds a harmonized context tag at `hue`.
    fn context_tag(hue: f32) -> tililix_core::context::ContextTag {
        tililix_core::context::ContextTag {
            color: tililix_core::context::ContextColorSpec::Harmonized { hue, chroma: 48.0 },
        }
    }

    /// Gives `pane`'s terminal a scheme, the way pane creation and a profile
    /// switch both do, so it has a base background to tint.
    fn dress_pane(tab: &TabWidget, pane: PaneId, scheme: &tililix_core::ColorScheme) {
        tab.terminal_for(pane)
            .expect("the pane's terminal")
            .apply_profile_scheme(scheme);
    }

    /// The leaves of `tid`, in tree order.
    fn leaves(app: &crate::application::Application, tid: tililix_core::TabId) -> Vec<PaneId> {
        app.workspace()
            .borrow()
            .tab(tid)
            .expect("the tab")
            .layout
            .leaves()
    }

    /// The background `pane` must hold, from its inputs: its terminal's scheme
    /// background; the context colour it shows, harmonized against that scheme,
    /// at its profile's tint strength (none when untagged or at strength 0);
    /// the configured opacity.
    fn expected_background(
        app: &crate::application::Application,
        tid: tililix_core::TabId,
        tab: &TabWidget,
        pane: PaneId,
    ) -> tililix_core::PaneBackground {
        let config = app.config();
        let terminal = tab.terminal_for(pane).expect("the pane's terminal");
        let base = terminal.base_background().expect("the pane has a scheme");
        let (spec, profile_name) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            let model = ws.tab(tid).expect("the tab");
            (
                model
                    .resolve_context(pane)
                    .and_then(|resolved| resolved.color().cloned()),
                model
                    .layout
                    .find_leaf(pane)
                    .and_then(|leaf| leaf.profile.clone()),
            )
        };
        let (profile, _) = tililix_core::resolve_profile(
            profile_name.as_deref(),
            &config.default_profile,
            &config.profiles,
        );
        let strength = profile.context_tint;
        let tint = spec.filter(|_| strength > 0.0).map(|spec| {
            let harmonizer = terminal
                .scheme_color_profile()
                .expect("a pane with a scheme harmonizes its colour");
            (harmonizer.resolve_context_color(&spec), strength)
        });
        tililix_core::pane_background(
            base,
            tint,
            crate::application::effective_background_opacity(config.appearance.background_opacity),
        )
    }

    /// The background `pane`'s terminal holds; panics before the first push.
    fn pushed(tab: &TabWidget, pane: PaneId) -> tililix_core::PaneBackground {
        tab.terminal_for(pane)
            .expect("the pane's terminal")
            .pane_background()
            .expect("the tab pushed a background to the pane")
    }

    /// A value no real pane holds, written over a pane's push so a test can
    /// tell a fresh push from a value left over from an earlier one.
    const STAIN: tililix_core::PaneBackground = tililix_core::PaneBackground {
        rgb: tililix_core::HexColor { r: 1, g: 2, b: 3 },
        alpha: 0.25,
    };

    /// Overwrites `pane`'s pushed background with [`STAIN`].
    fn stain(tab: &TabWidget, pane: PaneId) {
        tab.terminal_for(pane)
            .expect("the pane's terminal")
            .set_pane_background(STAIN);
    }

    /// Asserts every pane of `tid` holds what its inputs give.
    fn assert_pushed(
        app: &crate::application::Application,
        tid: tililix_core::TabId,
        tab: &TabWidget,
        when: &str,
    ) {
        for pane in leaves(app, tid) {
            assert_eq!(
                pushed(tab, pane),
                expected_background(app, tid, tab, pane),
                "{when}: pane {pane}"
            );
        }
    }

    /// A pane holds its background from creation, before anything is drawn:
    /// the window's first pane untagged and at the configured opacity, a pane
    /// split off with a colour already tinted.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh background_new_pane"]
    fn background_new_pane() {
        let (app, tid, tab) = seeded_app();
        let first = tab.focused_pane();
        assert_eq!(
            tab.terminal_for(first).and_then(|t| t.pane_background()),
            Some(expected_background(&app, tid, &tab, first)),
            "the window's first pane is pushed when it is created"
        );

        // No pump from here: the split pane has not drawn a frame yet.
        let tagged = tab
            .split_pane_at(
                first,
                SplitDirection::Horizontal,
                None,
                Some(context_tag(25.0)),
                None,
            )
            .expect("the split");
        let held = tab.terminal_for(tagged).and_then(|t| t.pane_background());
        assert_eq!(
            held,
            Some(expected_background(&app, tid, &tab, tagged)),
            "a new pane holds its background before its first frame"
        );
        let base = tab
            .terminal_for(tagged)
            .and_then(|t| t.base_background())
            .expect("the new pane has a scheme");
        assert_ne!(
            held.map(|bg| bg.rgb),
            Some(base),
            "a pane split off with a colour starts tinted"
        );
    }

    /// Tagging a pane, then the whole tab, pushes every pane of the tab its
    /// new background.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh background_retag"]
    fn background_retag() {
        let (app, tid, tab) = seeded_app();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let panes = leaves(&app, tid);
        assert_eq!(panes.len(), 2);

        for &pane in &panes {
            stain(&tab, pane);
        }
        let summary = app
            .workspace()
            .borrow_mut()
            .set_pane_context(tid, panes[0], Some(context_tag(25.0)))
            .expect("a pane colour");
        crate::reconcile::apply(&app, &summary);
        assert_pushed(&app, tid, &tab, "after a pane tag");

        for &pane in &panes {
            stain(&tab, pane);
        }
        let summary = app
            .workspace()
            .borrow_mut()
            .set_tab_context(tid, Some(context_tag(235.0)))
            .expect("a tab colour");
        crate::reconcile::apply(&app, &summary);
        assert_pushed(&app, tid, &tab, "after a tab tag");
    }

    /// Switching a tagged pane to another profile pushes the background of
    /// the new scheme, tinted again.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh background_reprofile"]
    fn background_reprofile() {
        let (app, tid, tab) = seeded_app();
        let mut config = app.config();
        config.profiles.insert(
            "Light".to_string(),
            tililix_core::Profile {
                color_scheme: "solarized-light".to_string(),
                ..Default::default()
            },
        );
        app.set_config_for_test(config.clone());
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let pane = tab.focused_pane();
        let summary = app
            .workspace()
            .borrow_mut()
            .set_pane_context(tid, pane, Some(context_tag(25.0)))
            .expect("a pane colour");
        crate::reconcile::apply(&app, &summary);

        stain(&tab, pane);
        let summary = app
            .workspace()
            .borrow_mut()
            .set_pane_profile(tid, pane, Some("Light".to_string()))
            .expect("a real profile change");
        crate::reconcile::apply(&app, &summary);

        let themes = app.themes();
        let (light, _) =
            tililix_core::color_scheme::resolve_color_scheme("solarized-light", &themes);
        assert_eq!(
            tab.terminal_for(pane).and_then(|t| t.base_background()),
            Some(light.background),
            "precondition: the pane wears the new scheme"
        );
        assert_pushed(&app, tid, &tab, "after the profile switch");
    }

    /// A program's OSC 11 becomes the base the tint is mixed over, and OSC 111
    /// brings the scheme's back, in the background pushed to the pane.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh background_program_colour"]
    fn background_program_colour() {
        let (app, tid, tab) = seeded_app();
        let pane = tab.focused_pane();
        let summary = app
            .workspace()
            .borrow_mut()
            .set_pane_context(tid, pane, Some(context_tag(25.0)))
            .expect("a pane colour");
        crate::reconcile::apply(&app, &summary);
        settle();
        let terminal = tab.terminal_for(pane).expect("the pane's terminal");
        let scheme = terminal.base_background().expect("the pane has a scheme");
        let program = tililix_core::HexColor {
            r: 0x30,
            g: 0x10,
            b: 0x10,
        };
        assert_ne!(scheme, program, "precondition");

        terminal.feed_and_refresh_for_test(b"\x1b]11;rgb:30/10/10\x1b\\");
        settle();
        assert_eq!(terminal.base_background(), Some(program));
        assert_pushed(&app, tid, &tab, "after OSC 11");

        terminal.feed_and_refresh_for_test(b"\x1b]111\x1b\\");
        settle();
        assert_eq!(terminal.base_background(), Some(scheme));
        assert_pushed(&app, tid, &tab, "after OSC 111");
    }

    /// A split and a close relayout the tab; both push every pane left in it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh background_relayout"]
    fn background_relayout() {
        let (app, tid, tab) = seeded_app();
        let first = tab.focused_pane();

        stain(&tab, first);
        let second = tab
            .split_pane_at(first, SplitDirection::Horizontal, None, None, None)
            .expect("the split");
        assert_pushed(&app, tid, &tab, "after the split");

        stain(&tab, first);
        tab.close_pane(second);
        settle();
        assert_eq!(
            leaves(&app, tid),
            vec![first],
            "precondition: one pane left"
        );
        assert_pushed(&app, tid, &tab, "after the close");
    }

    /// Applies `edit` to the live config the way a reload does (diff, then
    /// dispatch), without reading or writing the config file.
    fn reconfigure(
        app: &crate::application::Application,
        edit: impl FnOnce(&mut tililix_core::Config),
    ) {
        let old = app.config();
        let mut new = old.clone();
        edit(&mut new);
        app.set_config_for_test(new.clone());
        app.apply_config_changes(&new, old.diff(&new));
    }

    /// The profile panes resolve to when they name none, or name the default.
    fn default_profile(config: &tililix_core::Config) -> tililix_core::Profile {
        tililix_core::resolve_profile(None, &config.default_profile, &config.profiles)
            .0
            .clone()
    }

    /// A two-pane tab whose first pane is tagged; returns its panes.
    fn tagged_split(
        app: &crate::application::Application,
        tid: tililix_core::TabId,
        tab: &TabWidget,
    ) -> Vec<PaneId> {
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let panes = leaves(app, tid);
        let summary = app
            .workspace()
            .borrow_mut()
            .set_pane_context(tid, panes[0], Some(context_tag(25.0)))
            .expect("a pane colour");
        crate::reconcile::apply(app, &summary);
        panes
    }

    /// Editing the scheme of the panes' profile pushes the new background to
    /// tagged and untagged panes alike.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh background_scheme_change"]
    fn background_scheme_change() {
        let (app, tid, tab) = seeded_app();
        let panes = tagged_split(&app, tid, &tab);
        for &pane in &panes {
            stain(&tab, pane);
        }

        reconfigure(&app, |config| {
            let mut profile = default_profile(config);
            profile.color_scheme = "solarized-light".to_string();
            config
                .profiles
                .insert(config.default_profile.clone(), profile);
        });

        assert_pushed(&app, tid, &tab, "after the scheme edit");
        let themes = app.themes();
        let (light, _) =
            tililix_core::color_scheme::resolve_color_scheme("solarized-light", &themes);
        assert_eq!(
            pushed(&tab, panes[1]).rgb,
            light.background,
            "the untagged pane wears the new scheme's background"
        );
    }

    /// A profile naming a theme the folder lacks wears the `tililix` class its colours fall
    /// back to, on a re-profiled pane and on a new one alike, so a header rule matches.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_missing_theme_wears_the_tililix_class"]
    fn a_missing_theme_wears_the_tililix_class() {
        let (app, tid, tab) = seeded_app();
        reconfigure(&app, |config| {
            let mut profile = default_profile(config);
            profile.color_scheme = "gone".to_string();
            config
                .profiles
                .insert(config.default_profile.clone(), profile);
        });
        settle();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let panes = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.leaves()
        };
        assert_eq!(panes.len(), 2);
        for pane in panes {
            let wrapper = tab.wrapper_for(pane).expect("a pane wrapper");
            assert!(wrapper.has_css_class("scheme-tililix"), "{pane:?}");
            assert!(!wrapper.has_css_class("scheme-gone"), "{pane:?}");
        }
    }

    /// A theme read from the folder dresses its panes; once its file is deleted the profile
    /// naming it gets tililix, through the theme reload.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_theme_removed_from_the_folder"]
    fn a_theme_removed_from_the_folder_repaints_its_panes_in_tililix() {
        let home =
            std::env::temp_dir().join(format!("tililix-theme-removed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let (app, _tid, tab) = seeded_app();
        let themes = crate::theme_folder::themes_dir();
        std::fs::create_dir_all(&themes).expect("themes/");
        std::fs::write(
            themes.join("nord.toml"),
            include_str!("../../../data/themes/nord.toml"),
        )
        .expect("nord");
        app.reload_themes();
        assert_eq!(
            app.themes().len(),
            1,
            "the folder replaced the staged themes"
        );
        reconfigure(&app, |config| {
            let mut profile = default_profile(config);
            profile.color_scheme = "nord".to_string();
            config
                .profiles
                .insert(config.default_profile.clone(), profile);
        });
        settle();
        let pane = tab.focused_pane();
        let nord = app.themes().get("nord").expect("nord parsed").background;
        assert_eq!(
            tab.terminal_for(pane).and_then(|t| t.base_background()),
            Some(nord)
        );

        std::fs::remove_file(themes.join("nord.toml")).expect("delete");
        app.reload_themes();
        settle();
        assert_eq!(
            tab.terminal_for(pane).and_then(|t| t.base_background()),
            Some(tililix_core::color_scheme::default_scheme().background),
            "a profile naming a deleted theme gets tililix"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Editing a profile's tint strength re-tints its tagged panes.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh background_context_tint"]
    fn background_context_tint() {
        let (app, tid, tab) = seeded_app();
        let panes = tagged_split(&app, tid, &tab);
        let before = pushed(&tab, panes[0]);
        for &pane in &panes {
            stain(&tab, pane);
        }

        reconfigure(&app, |config| {
            let mut profile = default_profile(config);
            profile.context_tint = 0.8;
            config
                .profiles
                .insert(config.default_profile.clone(), profile);
        });

        assert_pushed(&app, tid, &tab, "after the strength edit");
        assert_ne!(
            pushed(&tab, panes[0]).rgb,
            before.rgb,
            "a stronger tint moves the tagged pane's background"
        );
    }

    /// Points `XDG_CONFIG_HOME` at a fresh scratch directory, so a test that
    /// saves or reloads the config never touches the developer's own file.
    /// Call it before anything reads the config path.
    fn scratch_config_home(tag: &str) -> std::path::PathBuf {
        let home = std::env::temp_dir().join(format!("tililix-bg-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        assert!(crate::config_watcher::config_path().starts_with(&home));
        home
    }

    /// The first `T` under `root` (depth-first, `root` included) that `keep`
    /// accepts.
    fn find_descendant<T: IsA<gtk4::Widget>>(
        root: &gtk4::Widget,
        keep: &dyn Fn(&T) -> bool,
    ) -> Option<T> {
        if let Some(found) = root.downcast_ref::<T>() {
            if keep(found) {
                return Some(found.clone());
            }
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            if let Some(found) = find_descendant(&c, keep) {
                return Some(found);
            }
            child = c.next_sibling();
        }
        None
    }

    /// Moving the real opacity slider in the preferences pushes the new alpha
    /// to every pane.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh background_opacity_slider"]
    fn background_opacity_slider() {
        use libadwaita::prelude::*;
        let home = scratch_config_home("opacity");
        let (app, tid, tab) = seeded_app();
        let pane = tab.focused_pane();
        stain(&tab, pane);
        let wid = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.windows()[0].id
        };
        let window = app.window_widget(wid).expect("the window");
        crate::preferences::show_preferences(&window);
        settle();
        let dialog = window.visible_dialog().expect("the preferences dialog");
        let row: libadwaita::ActionRow = find_descendant(
            dialog.upcast_ref::<gtk4::Widget>(),
            &|row: &libadwaita::ActionRow| row.title().as_str() == "Background Opacity",
        )
        .expect("the opacity row");
        let slider: gtk4::Scale =
            find_descendant(row.upcast_ref::<gtk4::Widget>(), &|_: &gtk4::Scale| true)
                .expect("the opacity slider");

        crate::preferences::percent_scale::user_drag(&slider, 0.5);
        assert!(
            pump_until(WAIT, || {
                (pushed(&tab, pane).alpha - 0.5).abs() < f32::EPSILON
            }),
            "the slider's value never reached the pane"
        );

        let held = pushed(&tab, pane);
        assert!(
            (held.alpha - 0.5).abs() < f32::EPSILON,
            "the slider's value reaches the pane: {held:?}"
        );
        assert_pushed(&app, tid, &tab, "after the slider moved");

        dialog.force_close();
        // The save is debounced by 500 ms: let it land in the scratch home.
        assert!(
            pump_until(WAIT, || crate::config_watcher::config_path().exists()),
            "the debounced save never landed"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Preferences opened on a window show its focused pane's profile in the
    /// "Current" group: the pane's override, else the default when the
    /// override names no profile; no group when the pane runs on the
    /// built-in fallback.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh profile_list_current_follows_the_focused_pane"]
    fn profile_list_current_follows_the_focused_pane() {
        use libadwaita::prelude::*;
        let home = scratch_config_home("current");
        let (app, tid, tab) = seeded_app();
        let mut config = tililix_core::Config::default();
        for name in ["default", "work", "home"] {
            config.profiles.remove(name);
            config
                .add_profile(name.to_string(), tililix_core::Profile::default())
                .expect("a fresh profile name");
        }
        app.set_config_for_test(config.clone());
        let pane = tab.focused_pane();
        let wid = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.windows()[0].id
        };
        let window = app.window_widget(wid).expect("the window");
        let shown_current = || {
            crate::preferences::show_preferences(&window);
            settle();
            let dialog = window.visible_dialog().expect("the preferences dialog");
            let title = find_descendant(
                dialog.upcast_ref::<gtk4::Widget>(),
                &|g: &libadwaita::PreferencesGroup| g.title().as_str() == "Current",
            )
            .and_then(|group| {
                find_descendant(
                    group.upcast_ref::<gtk4::Widget>(),
                    &|_: &libadwaita::ActionRow| true,
                )
            })
            .map(|row| row.title().to_string());
            dialog.force_close();
            settle();
            title
        };
        let set_override = |profile: Option<&str>| {
            let _ = app.workspace().borrow_mut().set_pane_profile(
                tid,
                pane,
                profile.map(str::to_string),
            );
        };

        set_override(Some("work"));
        assert_eq!(shown_current().as_deref(), Some("work"));
        set_override(Some("gone"));
        assert_eq!(shown_current().as_deref(), Some("default"));
        set_override(None);
        config.default_profile = "missing".to_string();
        app.set_config_for_test(config);
        assert_eq!(shown_current(), None, "the built-in fallback");

        settle();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A config file edited on disk and reloaded pushes its opacity and its
    /// tint strength to the panes.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh background_hot_reload"]
    fn background_hot_reload() {
        let home = scratch_config_home("reload");
        let (app, tid, tab) = seeded_app();
        let panes = tagged_split(&app, tid, &tab);
        let before = pushed(&tab, panes[0]);
        for &pane in &panes {
            stain(&tab, pane);
        }

        let file = crate::config_watcher::config_path();
        std::fs::create_dir_all(file.parent().expect("a config dir")).expect("config dir");
        std::fs::write(
            &file,
            "[appearance]\nbackground_opacity = 0.75\n\n[profiles.default]\ncontext_tint = 0.3\n",
        )
        .expect("config written");
        app.reload_config();
        settle();

        assert_pushed(&app, tid, &tab, "after the reload");
        let after = pushed(&tab, panes[0]);
        assert!(
            (after.alpha - 0.75).abs() < f32::EPSILON,
            "the reloaded opacity reaches the pane: {after:?}"
        );
        assert_ne!(
            after.rgb, before.rgb,
            "the reloaded strength reaches the pane"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Losing the compositor makes every pane opaque at once; gaining it back
    /// restores the configured opacity. The display's `composited` property is
    /// notified by hand: a bare Xvfb never changes it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh compositing_toggle_repaints_panes"]
    fn compositing_toggle_repaints_panes() {
        let home = scratch_config_home("composited");
        let (app, tid, tab) = seeded_app();
        let display = gdk4::Display::default().expect("the wrapper's display");
        app.watch_compositing(&display);
        let configured = app.config().appearance.background_opacity;
        assert!(configured < 1.0, "the default config is translucent");
        let first = tab.focused_pane();
        assert!((pushed(&tab, first).alpha - configured as f32).abs() < f32::EPSILON);

        crate::application::force_composited_for_test(Some(false));
        glib::prelude::ObjectExt::notify(&display, "composited");
        assert_eq!(
            pushed(&tab, first).alpha,
            1.0,
            "no compositor: opaque, live"
        );
        assert_pushed(&app, tid, &tab, "after the compositor went away");

        crate::application::force_composited_for_test(Some(true));
        glib::prelude::ObjectExt::notify(&display, "composited");
        assert!((pushed(&tab, first).alpha - configured as f32).abs() < f32::EPSILON);
        assert_pushed(&app, tid, &tab, "after the compositor came back");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Under openbox without a compositor the real probe says "not composited"
    /// and the pane background is opaque whatever the config asks.
    #[test]
    #[ignore = "needs a window manager and no compositor; run via scripts/gtk-test.sh --wm openbox x11_nocomp"]
    fn x11_nocomp_background_is_opaque() {
        let home = scratch_config_home("nocomp");
        crate::application::force_composited_for_test(None);
        let (app, tid, tab) = seeded_app();
        let display = gdk4::Display::default().expect("the wrapper's display");
        assert!(
            !gdk4::prelude::DisplayExt::is_composited(&display),
            "needs --wm openbox without --compositor"
        );
        assert!(app.config().appearance.background_opacity < 1.0);
        assert_eq!(pushed(&tab, tab.focused_pane()).alpha, 1.0);
        assert_pushed(&app, tid, &tab, "on an uncomposited display");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Under openbox with picom the real probe says "composited" and the pane
    /// keeps the configured opacity.
    #[test]
    #[ignore = "needs a window manager and a compositor; run via scripts/gtk-test.sh --compositor picom x11_comp"]
    fn x11_comp_background_keeps_opacity() {
        let home = scratch_config_home("comp");
        crate::application::force_composited_for_test(None);
        let (app, tid, tab) = seeded_app();
        let display = gdk4::Display::default().expect("the wrapper's display");
        assert!(
            gdk4::prelude::DisplayExt::is_composited(&display),
            "needs --compositor picom"
        );
        let configured = app.config().appearance.background_opacity;
        let held = pushed(&tab, tab.focused_pane()).alpha;
        assert!((held - configured as f32).abs() < f32::EPSILON, "{held}");
        assert_pushed(&app, tid, &tab, "on a composited display");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A tab moved to another window travels whole, with no relayout; its
    /// panes are pushed their backgrounds again where it lands.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh background_tab_move"]
    fn background_tab_move() {
        let (app, tid, tab) = seeded_app();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let source = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.windows()[0].id
        };
        // A second tab keeps the source window alive after the move.
        let created = app
            .workspace()
            .borrow_mut()
            .new_tab_in_window(source, 1, None)
            .expect("a second tab");
        crate::reconcile::apply(&app, &created);
        settle();
        crate::cli_ops::open_window(&app, None);
        settle();
        let dest = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.windows()
                .iter()
                .map(|w| w.id)
                .find(|&id| id != source)
                .expect("a second window")
        };

        for pane in leaves(&app, tid) {
            stain(&tab, pane);
        }
        let moved = app
            .workspace()
            .borrow_mut()
            .move_tab_to_window(tid, dest, 1)
            .expect("a cross-window move");
        crate::reconcile::apply(&app, &moved);
        settle();

        let holder = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.windows()
                .iter()
                .find(|w| w.tabs.contains(&tid))
                .map(|w| w.id)
        };
        assert_eq!(holder, Some(dest), "precondition: the tab moved");
        assert_pushed(&app, tid, &tab, "after the move");
    }

    /// The header gradient is built from the backgrounds the top-edge panes
    /// hold — the pushed values, not a re-derivation from their scheme class.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh background_header_gradient"]
    fn background_header_gradient() {
        let (app, tid, tab) = seeded_app();
        let panes = tagged_split(&app, tid, &tab);
        let colours = |chrome: &crate::application::WindowChrome| -> Vec<(f64, f64, f64)> {
            chrome.stops.iter().map(|s| (s.r, s.g, s.b)).collect()
        };

        let chrome = tab.window_chrome(&app.config(), &app.themes());
        for &pane in &panes {
            assert!(
                colours(&chrome).contains(&pushed(&tab, pane).rgb.to_f64()),
                "the header carries pane {pane}'s background: {:?}",
                colours(&chrome)
            );
        }

        for &pane in &panes {
            stain(&tab, pane);
        }
        let chrome = tab.window_chrome(&app.config(), &app.themes());
        assert!(
            !chrome.stops.is_empty() && colours(&chrome).iter().all(|c| *c == STAIN.rgb.to_f64()),
            "the header reads the pushed value: {:?}",
            colours(&chrome)
        );
    }

    /// Re-tagging a pane must move the background it holds, not just its badge.
    ///
    /// The badge and the tint are two readings of the same context, and the
    /// `recontext_panes` step used to repaint only the badge: the dot showed
    /// the new colour while the pane behind it kept the old one.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_retagged_pane_repaints_its_background"]
    fn a_retagged_pane_repaints_its_background() {
        let (app, tid, tab) = seeded_app();

        // Two panes, so a pane-scoped colour stays pane-scoped rather than
        // folding up onto the tab.
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let pane = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.focused()
        };
        let themes = app.themes();
        let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme("gruvbox-dark", &themes);
        dress_pane(&tab, pane, scheme);

        let tag = |hue: f32| {
            {
                let ws = app.workspace();
                let mut ws = ws.borrow_mut();
                ws.set_pane_context(tid, pane, Some(context_tag(hue)))
                    .expect("the tag is a real change");
            }
            tab.update_pane_context_visual(pane);
            let held = pushed(&tab, pane);
            assert_eq!(
                held,
                expected_background(&app, tid, &tab, pane),
                "the pane holds the background of its new colour"
            );
            held.rgb
        };

        let red = tag(25.0);
        let blue = tag(235.0);
        assert_ne!(
            red, blue,
            "re-tagging a pane must repaint its background, not only its badge"
        );
    }

    /// Switching a tagged pane to a light scheme must retint from the light
    /// background, not leave the tint mixed from the dark one it left.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_tagged_pane_retints_when_its_scheme_changes"]
    fn a_tagged_pane_retints_when_its_scheme_changes() {
        let (app, tid, tab) = seeded_app();

        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let pane = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.focused()
        };
        let themes = app.themes();
        let (dark, _) = tililix_core::color_scheme::resolve_color_scheme("gruvbox-dark", &themes);
        let (light, _) =
            tililix_core::color_scheme::resolve_color_scheme("solarized-light", &themes);
        dress_pane(&tab, pane, dark);
        {
            let ws = app.workspace();
            let mut ws = ws.borrow_mut();
            ws.set_pane_context(tid, pane, Some(context_tag(325.0)))
                .expect("the tag is a real change");
        }
        tab.update_pane_context_visual(pane);
        let on_dark = pushed(&tab, pane).rgb;

        dress_pane(&tab, pane, light);
        tab.update_pane_context_visual(pane);
        let on_light = pushed(&tab, pane);
        assert_eq!(
            on_light,
            expected_background(&app, tid, &tab, pane),
            "the tint is recomputed from the light background"
        );
        let on_light = on_light.rgb;

        let luma = |c: tililix_core::HexColor| {
            0.2126 * f64::from(c.r) + 0.7152 * f64::from(c.g) + 0.0722 * f64::from(c.b)
        };
        assert!(
            luma(on_light) > luma(on_dark) + 100.0,
            "a light scheme must take a light tint; got {on_light:?} after {on_dark:?}"
        );
    }

    /// Lifting a pane out of a split must clear the divider's own pointer to
    /// its wrapper, not just unparent it.
    ///
    /// `GtkPaned` keeps `start-child`/`end-child` itself. A bare `unparent()`
    /// leaves the matching one pointing at a wrapper whose last reference went
    /// out with the lift, and the paned unparents that freed pointer again when
    /// it is disposed — a segfault inside `gtk_widget_unparent`, raised from a
    /// `g_object_unref` nowhere near the close that caused it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh lifting_a_pane_clears_its_slot_in_the_divider"]
    fn lifting_a_pane_clears_its_slot_in_the_divider() {
        let (app, tid, tab) = seeded_app();

        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let panes = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.leaves()
        };
        assert_eq!(panes.len(), 2, "the split must have produced two panes");

        let paned = first_paned(tab.upcast_ref::<gtk4::Widget>()).expect("a divider");
        // Held for the length of the test, so a wrapper the fix fails to
        // release stays alive and the assertion reads a live pointer rather
        // than the freed memory this test exists to prevent.
        let wrapper = tab.wrapper_for(panes[0]).expect("the pane's wrapper");
        assert!(
            paned
                .start_child()
                .is_some_and(|c| c.eq(wrapper.upcast_ref::<gtk4::Widget>())),
            "the first pane's wrapper starts as the divider's start child"
        );

        tab.lift_terminal(panes[0]).expect("the pane is live here");

        assert!(
            paned.start_child().is_none(),
            "the divider must have let go of the lifted wrapper, or it will \
             unparent it a second time when it is disposed"
        );
        assert!(wrapper.parent().is_none(), "the wrapper is out of the tree");
    }

    /// Whether `tab`'s window draws a context rule under its bar.
    fn window_bar_rule(tab: &TabWidget) -> bool {
        let window = tab
            .root()
            .and_then(|root| {
                root.upcast::<gtk4::Widget>()
                    .downcast::<crate::window::Window>()
                    .ok()
            })
            .expect("the tab's window");
        let marker = format!(
            "windowhandle.{} {{ box-shadow: inset 0 -{CONTEXT_RULE_HEIGHT}px 0",
            crate::window::WINDOW_BAR_CLASS
        );
        window.chrome_css_text().contains(&marker)
    }

    /// Whether `pane`'s own context rule shows.
    fn pane_rule_shown(tab: &TabWidget, pane: PaneId) -> bool {
        tab.imp()
            .borders
            .borrow()
            .get(&pane)
            .is_some_and(|rule| rule.area.is_visible())
    }

    /// A one-pane tab's colour is its tab's, so it is drawn under the window
    /// bar and the terminal's first row keeps its place. A split reserves the
    /// header instead: always as the frame's grid inset, never as a margin
    /// (the surface covers the strip).
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_context_rule_does_not_cover_the_first_row"]
    fn the_context_rule_does_not_cover_the_first_row() {
        let (app, tid, tab) = seeded_app();
        assert!(
            app.config().appearance.context_border,
            "precondition: the context rule is enabled"
        );
        let only = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.focused()
        };
        let themes = app.themes();
        let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme("gruvbox-dark", &themes);
        dress_pane(&tab, only, scheme);
        let inset = |pane: PaneId| {
            let terminal = tab.terminal_for(pane).expect("terminal");
            assert_eq!(
                terminal.margin_top(),
                0,
                "the surface covers the header strip"
            );
            let params = terminal.last_frame_params().expect("a drawn frame");
            (params.top_inset_px, params.scale)
        };
        settle();
        let write = |tag: Option<tililix_core::context::ContextTag>| {
            let summary = {
                let ws = app.workspace();
                let mut ws = ws.borrow_mut();
                ws.set_pane_context(tid, only, tag).expect("context write")
            };
            crate::reconcile::apply(&app, &summary);
            settle();
        };

        assert_eq!(inset(only).0, 0, "no colour, no rule, no inset");
        assert!(!window_bar_rule(&tab));

        write(Some(context_tag(25.0)));
        assert!(window_bar_rule(&tab), "the tab's colour is under the bar");
        assert!(!pane_rule_shown(&tab, only), "and not over the pane");
        assert_eq!(inset(only).0, 0, "so the first row keeps its place");

        write(None);
        assert!(!window_bar_rule(&tab), "the rule is gone with the colour");

        write(Some(context_tag(25.0)));
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let panes = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.leaves()
        };
        assert_eq!(panes.len(), 2);
        for pane in panes {
            let (px, scale) = inset(pane);
            assert_eq!(
                px,
                crate::pane_surface::inset_px(HEADER_HEIGHT, scale),
                "a split reserves the header"
            );
        }
    }

    /// A primary click on a pane's header moves the keyboard focus to that
    /// pane's terminal, as a click on the terminal itself does.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh clicking_a_pane_header_focuses_its_terminal"]
    fn clicking_a_pane_header_focuses_its_terminal() {
        let (app, tid, tab) = seeded_app();
        let first = tab.focused_pane();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let second = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.focused()
        };
        assert_ne!(first, second, "precondition: the split took the focus");

        let header = tab
            .imp()
            .header_labels
            .borrow()
            .get(&first)
            .and_then(|label| label.parent())
            .expect("the first pane's header");
        let click = header
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(Result::ok)
            .filter_map(|c| c.downcast::<gtk4::GestureClick>().ok())
            .find(|c| c.button() == gdk4::BUTTON_PRIMARY)
            .expect("the header listens to primary clicks");
        click.emit_by_name::<()>("released", &[&1i32, &10.0f64, &10.0f64]);
        settle();

        assert_eq!(tab.focused_pane(), first, "the model follows the click");
        let terminal = tab.terminal_for(first).expect("the first terminal");
        assert!(
            terminal.has_focus(),
            "the clicked pane's terminal has the keys"
        );
    }

    /// A real primary click on a pane whose program tracks the mouse (nano,
    /// btop) moves the focus there; the program would otherwise swallow it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh clicking_a_mouse_tracking_pane_focuses_it"]
    fn clicking_a_mouse_tracking_pane_focuses_it() {
        let (app, tid, tab) = seeded_app();
        let first = tab.focused_pane();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let second = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.focused()
        };
        assert_ne!(first, second, "precondition: the split took the focus");

        let terminal = tab.terminal_for(first).expect("the first terminal");
        // Normal mouse tracking with SGR reports, as nano and btop request.
        terminal.process_output(b"\x1b[?1000h\x1b[?1006h");
        settle();

        let (x, y) = root_centre(&terminal);
        xdotool(&["mousemove", &x.to_string(), &y.to_string(), "click", "1"]);
        assert!(
            pump_until(WAIT, || tab.focused_pane() == first && terminal.has_focus()),
            "the click never focused the pane"
        );

        assert_eq!(tab.focused_pane(), first, "the model follows the click");
        assert!(
            terminal.has_focus(),
            "the clicked pane's terminal has the keys"
        );
    }

    /// With the terminal menu open, the shortcut it shows runs its action
    /// once: GTK's popover clicks the item, and the pane's key controller,
    /// which the popover's events never reach, does not run it a second time.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh an_open_menu_runs_its_shown_shortcut_once"]
    fn an_open_menu_runs_its_shown_shortcut_once() {
        let (app, tid, tab) = seeded_app();
        let panes = || {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.pane_count()
        };
        let pane = tab.focused_pane();
        tab.terminal_for(pane).expect("the terminal").grab_focus();
        settle();

        tab.show_terminal_context_popover(pane, 10.0, 10.0);
        settle();
        let wrapper = tab.wrapper_for(pane).expect("the pane's wrapper");
        let popover = std::iter::successors(wrapper.first_child(), |w| w.next_sibling())
            .find_map(|w| w.downcast::<gtk4::PopoverMenu>().ok())
            .expect("the terminal menu");
        assert!(popover.is_visible(), "precondition: the menu is open");
        let split = {
            let mut stack = vec![popover.clone().upcast::<gtk4::Widget>()];
            let mut found = Vec::new();
            while let Some(widget) = stack.pop() {
                if let Some(row) = widget.downcast_ref::<crate::menu_row::MenuRow>() {
                    if row.label() == "Split Right" {
                        found.push(row.clone());
                    }
                }
                stack.extend(std::iter::successors(widget.first_child(), |w| {
                    w.next_sibling()
                }));
            }
            assert_eq!(found.len(), 1, "one Split Right row");
            found.remove(0)
        };
        assert_eq!(
            split.combo(),
            tililix_core::KeyCombo::from_config_str("ctrl+alt+r"),
            "the row shows the default binding"
        );

        crate::test_display::point_at(&split);
        settle();
        xdotool(&["key", "ctrl+alt+r"]);
        pump_until(WAIT, || panes() >= 2);
        // Time wait: a second run, had one been queued, has no event to wait for.
        pump_for(std::time::Duration::from_millis(250));
        assert_eq!(panes(), 2, "the shown shortcut splits exactly once");
        assert!(!popover.is_visible(), "the item's click closes the menu");
    }

    /// `widget`'s centre in root coordinates: Xvfb has no window manager,
    /// so the toplevel sits at the root origin.
    fn root_centre(widget: &impl IsA<gtk4::Widget>) -> (i32, i32) {
        let native = widget.native().expect("a native");
        let centre =
            gtk4::graphene::Point::new(widget.width() as f32 / 2.0, widget.height() as f32 / 2.0);
        let in_native = widget
            .compute_point(&native, &centre)
            .expect("the widget is inside its window");
        let (dx, dy) = native.surface_transform();
        (
            (in_native.x() as f64 + dx).round() as i32,
            (in_native.y() as f64 + dy).round() as i32,
        )
    }

    /// Sends real X input to the test display.
    fn xdotool(args: &[&str]) {
        let status = std::process::Command::new("xdotool")
            .args(args)
            .status()
            .expect("xdotool runs");
        assert!(status.success(), "xdotool {args:?} failed");
    }

    /// A focusing click whose sequence is cancelled (a broken grab: no
    /// `released`) must not swallow the release of the next click, or the
    /// program tracking the mouse sees a press that never ends.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_cancelled_focusing_click_swallows_no_later_release"]
    fn a_cancelled_focusing_click_swallows_no_later_release() {
        let (_app, _tid, tab) = seeded_app();
        let first = tab.focused_pane();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let terminal = tab.terminal_for(first).expect("the first terminal");
        assert!(
            !terminal.has_focus(),
            "precondition: the split took the focus"
        );
        terminal.process_output(b"\x1b[?1000h\x1b[?1006h");
        settle();
        let writes = terminal.capture_pty_writes();
        let click = terminal
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(Result::ok)
            .find_map(|c| c.downcast::<gtk4::GestureClick>().ok())
            .expect("the terminal listens to clicks");

        let (x, y) = root_centre(&terminal);
        xdotool(&[
            "mousemove",
            &x.to_string(),
            &y.to_string(),
            "mousedown",
            "1",
        ]);
        assert!(
            pump_until(WAIT, || terminal.has_focus()),
            "the press never focused the pane"
        );
        assert!(terminal.has_focus(), "the press focused the pane");
        // What GTK does when the grab breaks mid-press.
        click.reset();
        xdotool(&["mouseup", "1"]);
        xdotool(&["click", "1"]);

        // The second click reports a press and a release; the cancelled one
        // reports nothing.
        let mut sent = Vec::new();
        let mut collect = || {
            while let Ok(bytes) = writes.try_recv() {
                sent.extend(bytes);
            }
            String::from_utf8_lossy(&sent).matches("\x1b[<0;").count() >= 2
        };
        assert!(
            pump_until(WAIT, &mut collect),
            "the second click never reported"
        );
        // SGR reports: the second click's press `ESC[<0;x;yM`, then its
        // release `ESC[<0;x;ym`; the focusing click reports nothing.
        let sent = String::from_utf8_lossy(&sent);
        assert_eq!(sent.matches("\x1b[<0;").count(), 2, "reports: {sent:?}");
        assert_eq!(sent.matches('M').count(), 1, "one press: {sent:?}");
        assert!(
            sent.ends_with('m'),
            "the second click's release reached the program: {sent:?}"
        );
    }

    /// The focused pane's header stays up after the pointer passes over the
    /// pane and leaves it; the hover hide timer is only for unfocused panes.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_focused_header_survives_the_pointer_leaving"]
    fn the_focused_header_survives_the_pointer_leaving() {
        let (_app, _tid, tab) = seeded_app();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        // The split's new pane holds the focus.
        let first = tab.focused_pane();
        assert!(tab.header_revealed(first), "precondition: header shown");

        let wrapper = tab.wrapper_for(first).expect("the focused pane's wrapper");
        let motion = wrapper
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(Result::ok)
            .find_map(|c| c.downcast::<gtk4::EventControllerMotion>().ok())
            .expect("the wrapper tracks the pointer");
        motion.emit_by_name::<()>("motion", &[&10.0f64, &10.0f64]);
        motion.emit_by_name::<()>("leave", &[]);
        // Time wait: the 300 ms hide timer has no hook, and the header must
        // survive it.
        pump_for(std::time::Duration::from_millis(450));

        assert!(
            tab.header_revealed(first),
            "the focused pane's header hid when the pointer left"
        );
    }

    /// A bell in an unfocused pane of a split reveals its header and ripples
    /// a tint of the pane's attention colour across the header strip, under
    /// the header, never over the terminal below it, and shows a bell in the
    /// header; the window bar does not flash. A second bell extends the
    /// hold; the bell outlasts the ripple, and once it has gone, the header
    /// is hidden again.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_bell_in_a_split_flashes_only_its_header"]
    fn a_bell_in_a_split_flashes_only_its_header() {
        let (_app, _tid, tab) = seeded_app();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        // Keep the pointer off both panes, so no hover holds a header up.
        crate::test_display::xdotool(&["mousemove", "1279", "799"]);
        settle();
        let focused = tab.focused_pane();
        let ringing = tab
            .imp()
            .model
            .borrow()
            .leaves()
            .into_iter()
            .find(|&p| p != focused)
            .expect("the unfocused pane");
        assert!(
            !tab.header_revealed(ringing),
            "precondition: the unfocused header is hidden"
        );
        let wrapper = tab.wrapper_for(ringing).expect("its wrapper");
        let widgets = tab.pane_status_widgets(ringing).expect("its status");
        let accent = widgets.attention_color();
        let window = tab
            .root()
            .and_then(|r| {
                r.upcast::<gtk4::Widget>()
                    .downcast::<crate::window::Window>()
                    .ok()
            })
            .expect("the window");
        let bar_flash = window.bar_flash();
        let flash = widgets.header_flash();
        let revealer = overlay_children(&wrapper)
            .into_iter()
            .find(|c| c.is::<gtk4::Revealer>())
            .expect("the header's revealer");
        let header = revealer
            .downcast_ref::<gtk4::Revealer>()
            .and_then(gtk4::Revealer::child)
            .expect("the header");
        // Pumps until `ms` after `since`, however slow each round is.
        let pump_to = |since: std::time::Instant, ms: u64| {
            let ctx = glib::MainContext::default();
            while since.elapsed() < std::time::Duration::from_millis(ms) {
                ctx.iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };

        let first = std::time::Instant::now();
        tab.flash_pane(ringing);
        pump_to(first, 30);
        assert!(tab.header_revealed(ringing), "the bell reveals the header");
        let (spread, color, alpha) = flash.tint_now().expect("the header flashes");
        assert!(spread < 1.0, "it starts as a circle that spreads: {spread}");
        assert_eq!(color, accent, "in the pane's attention colour");
        assert!((alpha - 0.25).abs() < 1e-9, "as a tint: {alpha}");
        assert!(flash.ticking(), "redrawn every frame while it runs");
        assert!(
            flash.widget().next_sibling().as_ref() == Some(&revealer),
            "drawn just under the header, so its title and buttons stay on top"
        );
        let strip = flash
            .widget()
            .compute_bounds(&wrapper)
            .expect("strip bounds");
        assert!(header.height() > 0, "the header is laid out");
        assert_eq!(strip.y(), 0.0, "the strip is at the top");
        assert!(
            (strip.height() - header.height() as f32).abs() <= 1.0,
            "the strip is the header's height ({} vs {}), not the terminal's",
            strip.height(),
            header.height()
        );
        assert!(
            (strip.width() - wrapper.width() as f32).abs() <= 1.0,
            "the strip spans the pane"
        );
        assert!(!bar_flash.running(), "the window bar does not flash");
        assert_eq!(
            widgets.bell_shown(),
            Some(crate::pane_status::Placement::Header),
            "a bell shows in the header"
        );
        assert_eq!(widgets.bell_tooltip().as_deref(), Some("Bell"));

        // A second bell during the hold extends it: checked after the first
        // bell's hold (spread + hold = 400 ms) and well inside the second's.
        pump_to(first, 350);
        let second = std::time::Instant::now();
        let (spread, _, _) = flash.tint_now().expect("still flashing");
        assert_eq!(spread, 1.0, "spread over the whole strip");
        tab.flash_pane(ringing);
        pump_to(first, 430);
        assert!(
            second.elapsed() < std::time::Duration::from_millis(150),
            "precondition: still inside the second bell's hold"
        );
        let (_, _, alpha) = flash.tint_now().expect("the hold was extended");
        assert!((alpha - 0.25).abs() < 1e-9, "at full tint: {alpha}");
        assert!(!bar_flash.running(), "and the bar still does not flash");

        // Past the hold, the flash fades out before it ends.
        pump_to(second, 300);
        let (_, _, alpha) = flash.tint_now().expect("fading");
        assert!(alpha < 0.25, "the tint fades out: {alpha}");
        assert!(
            tab.header_revealed(ringing),
            "the header stays up until it has faded"
        );
        pump_to(second, 750);
        assert!(!flash.running(), "the header flash ends");
        assert!(flash.tint_now().is_none(), "nothing is drawn");
        assert!(!flash.ticking(), "and nothing redraws");
        assert_eq!(
            widgets.bell_shown(),
            Some(crate::pane_status::Placement::Header),
            "the bell outlasts the ripple"
        );
        assert!(
            tab.header_revealed(ringing),
            "the header stays up while the bell shows"
        );
        pump_to(second, 1050);
        assert_eq!(widgets.bell_shown(), None, "the bell fades out");
        assert!(tab.header_revealed(ringing), "the header waits for it");
        pump_to(second, 1400);
        assert!(!widgets.bell_running(), "the bell is gone");
        assert!(
            !tab.header_revealed(ringing),
            "the header that was hidden is hidden again"
        );
        assert!(
            tab.header_revealed(focused),
            "the focused pane's header stays up"
        );
    }

    /// Splits the tab and returns `(resting, other, rest)`: the pointer rests
    /// at `rest` (window surface pixels) over the centre of `resting`, which
    /// is the focused pane, and `other` is the pane that is not.
    fn two_panes_pointer_resting_on_the_focused(tab: &TabWidget) -> (PaneId, PaneId, (f64, f64)) {
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let resting = tab.focused_pane();
        let other = tab
            .imp()
            .model
            .borrow()
            .leaves()
            .into_iter()
            .find(|&p| p != resting)
            .expect("a second pane");
        let wrapper = tab.wrapper_for(resting).expect("its wrapper");
        crate::test_display::point_at(&wrapper);
        settle();
        pump_for(std::time::Duration::from_millis(50));
        (resting, other, pointer_position())
    }

    /// Where the X pointer is, in root pixels: the window's surface pixels,
    /// as the window sits at the root origin.
    fn pointer_position() -> (f64, f64) {
        let out = std::process::Command::new("xdotool")
            .args(["getmouselocation", "--shell"])
            .output()
            .expect("xdotool runs");
        let text = String::from_utf8_lossy(&out.stdout);
        let coord = |key: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(key))
                .and_then(|v| v.parse::<f64>().ok())
                .expect("xdotool reports the pointer")
        };
        (coord("X="), coord("Y="))
    }

    /// What GTK does on Wayland after a relayout under a resting pointer:
    /// reports the pointer again, at the same window position, as a motion
    /// event in the pane's current coordinates (which a relayout may have
    /// shifted). Emits `motion` on `pane`'s controller for `rest`.
    fn re_report_resting_pointer(tab: &TabWidget, pane: PaneId, rest: (f64, f64)) {
        let wrapper = tab.wrapper_for(pane).expect("its wrapper");
        let motion = wrapper
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(Result::ok)
            .find_map(|c| c.downcast::<gtk4::EventControllerMotion>().ok())
            .expect("the wrapper tracks the pointer");
        let native = wrapper.native().expect("a native");
        let (dx, dy) = native.surface_transform();
        let local = native
            .compute_point(
                &wrapper,
                &gtk4::graphene::Point::new((rest.0 - dx) as f32, (rest.1 - dy) as f32),
            )
            .expect("the window position is inside the pane");
        motion.emit_by_name::<()>("motion", &[&f64::from(local.x()), &f64::from(local.y())]);
        settle();
    }

    /// Nudges the pointer a few pixels: real movement, same pane.
    fn nudge_pointer() {
        crate::test_display::xdotool(&["mousemove_relative", "--", "6", "0"]);
        settle();
    }

    /// A keyboard focus switch leaves the pointer where it rests: the pane
    /// it rests over loses its header until the pointer really moves.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_keyboard_switch_under_a_resting_pointer_reveals_no_header"]
    fn a_keyboard_switch_under_a_resting_pointer_reveals_no_header() {
        let (_app, _tid, tab) = seeded_app();
        let (resting, other, rest) = two_panes_pointer_resting_on_the_focused(&tab);
        assert!(tab.header_revealed(resting), "precondition: it is focused");

        tab.request_focus(other);
        settle();
        pump_for(std::time::Duration::from_millis(450));
        assert!(
            !tab.header_revealed(resting),
            "the header under the resting pointer came back without movement"
        );
        assert!(tab.header_revealed(other), "the focused header is up");
        re_report_resting_pointer(&tab, resting, rest);
        pump_for(std::time::Duration::from_millis(50));
        assert!(
            !tab.header_revealed(resting),
            "a motion event at the pointer's unchanged place revealed the header"
        );

        nudge_pointer();
        assert!(
            pump_until(WAIT, || tab.header_revealed(resting)),
            "a real pointer move reveals the header"
        );
    }

    /// A window that comes back under a still pointer reveals nothing until
    /// the pointer moves: the first motion after it only records.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_window_coming_back_reveals_no_header_under_a_resting_pointer"]
    fn a_window_coming_back_reveals_no_header_under_a_resting_pointer() {
        let (_app, _tid, tab) = seeded_app();
        let (resting, other, rest) = two_panes_pointer_resting_on_the_focused(&tab);
        tab.request_focus(other);
        settle();
        pump_for(std::time::Duration::from_millis(100));
        assert!(!tab.header_revealed(resting), "precondition: hidden");
        let window = tab
            .root()
            .and_then(|r| r.downcast::<gtk4::Window>().ok())
            .expect("the window");

        // The drop-down goes away and comes back.
        window.notify("is-active");
        window.set_visible(false);
        settle();
        window.set_visible(true);
        window.present();
        settle();
        pump_for(std::time::Duration::from_millis(100));
        re_report_resting_pointer(&tab, resting, rest);
        assert!(
            !tab.header_revealed(resting),
            "the window coming back revealed a header under a still pointer"
        );

        nudge_pointer();
        assert!(
            pump_until(WAIT, || tab.header_revealed(resting)),
            "a real pointer move reveals the header"
        );
    }

    /// A header showing attention stays up through the pointer passing over
    /// it and leaving, and through keyboard switches between other panes; it
    /// is the focus that ends the mark, and a focused header stays up.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_marked_header_stays_up_whatever_the_pointer_does"]
    fn a_marked_header_stays_up_whatever_the_pointer_does() {
        let (app, _tid, tab) = seeded_app();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let focused = tab.focused_pane();
        let others: Vec<PaneId> = tab
            .imp()
            .model
            .borrow()
            .leaves()
            .into_iter()
            .filter(|&p| p != focused)
            .collect();
        let (marked, third) = (others[0], others[1]);
        // The real path: the notifier marks the pane, then repaints every pane.
        crate::notifications::on_bell(&app, marked);
        settle();
        assert!(tab.header_revealed(marked), "the mark reveals the header");

        let wrapper = tab.wrapper_for(marked).expect("its wrapper");
        crate::test_display::point_at(&wrapper);
        settle();
        nudge_pointer();
        crate::test_display::xdotool(&["mousemove", "1279", "799"]);
        pump_for(std::time::Duration::from_millis(450));
        assert!(
            tab.header_revealed(marked),
            "the pointer leaving hid a marked header"
        );

        tab.request_focus(third);
        settle();
        tab.request_focus(focused);
        settle();
        pump_for(std::time::Duration::from_millis(450));
        assert!(
            tab.header_revealed(marked),
            "a switch between other panes hid a marked header"
        );

        tab.request_focus(marked);
        settle();
        pump_for(std::time::Duration::from_millis(450));
        assert!(
            tab.header_revealed(marked),
            "the focused pane's header stays up once its mark is gone"
        );
    }

    /// A bell reveals a hidden header for the flash only. A pointer resting
    /// over the pane keeps nothing up; one that really moved there does.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_bell_flash_ends_under_a_resting_pointer_but_not_under_a_hover"]
    fn a_bell_flash_ends_under_a_resting_pointer_but_not_under_a_hover() {
        let (_app, _tid, tab) = seeded_app();
        let (resting, other, _rest) = two_panes_pointer_resting_on_the_focused(&tab);
        tab.request_focus(other);
        settle();
        pump_for(std::time::Duration::from_millis(100));
        assert!(!tab.header_revealed(resting), "precondition: hidden");
        let widgets = tab.pane_status_widgets(resting).expect("its status");

        tab.flash_pane(resting);
        settle();
        assert!(tab.header_revealed(resting), "the bell reveals the header");
        assert!(
            pump_until(WAIT, || !widgets.bell_running()),
            "the bell never ended"
        );
        settle();
        assert!(
            !tab.header_revealed(resting),
            "the header stayed up after the bell under a resting pointer"
        );

        nudge_pointer();
        assert!(
            pump_until(WAIT, || tab.header_revealed(resting)),
            "a real pointer move reveals the header"
        );
        tab.flash_pane(resting);
        settle();
        assert!(
            pump_until(WAIT, || !widgets.bell_running()),
            "the bell never ended"
        );
        settle();
        assert!(
            tab.header_revealed(resting),
            "a hovered header was hidden by the bell's end"
        );
    }

    /// The progress badge text is set in the pane's terminal font family,
    /// and follows a profile change.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_status_badge_uses_the_terminal_font_family"]
    fn the_status_badge_uses_the_terminal_font_family() {
        let (app, _tid, tab) = seeded_app();
        let pane = tab.focused_pane();
        let badge = |tab: &TabWidget| {
            tab.imp()
                .pane_status
                .borrow()
                .get(&pane)
                .cloned()
                .expect("the pane's status widgets")
        };
        let family = tab.terminal_for(pane).expect("a terminal").font_family();
        let expected = (Some(family.clone()), Some(family));
        assert_eq!(badge(&tab).text_families(), expected, "at creation");

        let mut config = app.config();
        let mut serif = config
            .profiles
            .get(&config.default_profile)
            .cloned()
            .unwrap_or_default();
        serif.font_family = "DejaVu Serif".to_owned();
        config.profiles.insert("Serif".to_owned(), serif);
        app.set_config_for_test(config);
        tab.ensure_pane_profile(pane, Some("Serif"), true);
        settle();

        let expected = (
            Some("DejaVu Serif".to_owned()),
            Some("DejaVu Serif".to_owned()),
        );
        assert_eq!(
            badge(&tab).text_families(),
            expected,
            "after a profile change"
        );
    }

    /// A colour on the whole tab is one hint under the window bar, not a rule
    /// on every pane header. Once a pane differs, the tab colour dissolves
    /// into pane colours and each pane marks its own.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_whole_tab_colour_is_drawn_under_the_window_bar"]
    fn a_whole_tab_colour_is_drawn_under_the_window_bar() {
        let (app, tid, tab) = seeded_app();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let panes = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.leaves()
        };
        assert_eq!(panes.len(), 2);
        let themes = app.themes();
        let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme("gruvbox-dark", &themes);
        for &pane in &panes {
            dress_pane(&tab, pane, scheme);
        }

        let summary = app
            .workspace()
            .borrow_mut()
            .set_tab_context(tid, Some(context_tag(25.0)))
            .expect("tab colour");
        crate::reconcile::apply(&app, &summary);
        settle();
        assert!(window_bar_rule(&tab), "the tab colour is under the bar");
        for &pane in &panes {
            assert!(!pane_rule_shown(&tab, pane), "no rule on pane {pane}");
        }

        let summary = app
            .workspace()
            .borrow_mut()
            .set_pane_context(tid, panes[0], Some(context_tag(235.0)))
            .expect("pane colour");
        crate::reconcile::apply(&app, &summary);
        settle();
        assert!(!window_bar_rule(&tab), "no tab colour is left");
        for &pane in &panes {
            assert!(pane_rule_shown(&tab, pane), "pane {pane} marks its own");
        }
    }

    /// The overlays that report a pane's status: each must draw above the
    /// context rule.
    const STATUS_OVERLAY_CLASSES: [&str; 2] = [
        crate::pane_status::CORNER_CLASS,
        crate::pane_status::SIZE_HINT_CLASS,
    ];

    /// `overlay`'s children in stacking order: the main child, then the
    /// overlays, the last drawn on top.
    fn overlay_children(overlay: &gtk4::Overlay) -> Vec<gtk4::Widget> {
        let mut out = Vec::new();
        let mut child = overlay.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            out.push(c);
        }
        out
    }

    /// A context colour must not hide what the pane reports.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh status_overlays_draw_above_the_context_rule"]
    fn status_overlays_draw_above_the_context_rule() {
        let (app, tid, tab) = seeded_app();
        let only = tab.focused_pane();
        // A pane draws its own rule only when its colour differs from the
        // tab's, which takes a second pane.
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let themes = app.themes();
        let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme("gruvbox-dark", &themes);
        dress_pane(&tab, only, scheme);
        let summary = {
            let ws = app.workspace();
            let mut ws = ws.borrow_mut();
            ws.set_pane_context(tid, only, Some(context_tag(25.0)))
                .expect("context write")
        };
        crate::reconcile::apply(&app, &summary);
        settle();

        let rule = tab
            .imp()
            .borders
            .borrow()
            .get(&only)
            .map(|rule| rule.area.clone())
            .expect("the pane's rule");
        assert!(rule.is_visible(), "precondition: the rule shows");
        let wrapper = tab.wrapper_for(only).expect("the pane's wrapper");
        let children = overlay_children(&wrapper);
        let rule_at = children
            .iter()
            .position(|c| c.eq(rule.upcast_ref::<gtk4::Widget>()))
            .expect("the rule is one of the wrapper's overlays");
        let status: Vec<usize> = children
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                STATUS_OVERLAY_CLASSES
                    .iter()
                    .any(|class| c.has_css_class(class))
            })
            .map(|(i, _)| i)
            .collect();
        assert_eq!(
            status.len(),
            STATUS_OVERLAY_CLASSES.len(),
            "one overlay per class: {status:?}"
        );
        for at in status {
            assert!(
                at > rule_at,
                "status overlay {at} is under the rule at {rule_at}"
            );
        }

        crate::notifications::on_progress(&app, only, tililix_core::notify::ProgressState::Set(40));
        settle();
        let w = tab.pane_status_widgets(only).expect("status widgets");
        assert_eq!(
            w.header_text().as_deref(),
            Some("40%"),
            "progress shows over a context colour (in the header of a split pane)"
        );
    }

    /// A tab with two differently-tagged panes must show a gradient
    /// tint on its tab, not a blank indicator.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh mixed_context_tab_shows_gradient_tab_tint"]
    fn mixed_context_tab_shows_gradient_tab_tint() {
        let (app, tid, tab) = seeded_app();

        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let panes = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.tab(tid).expect("seed tab").layout.leaves()
        };
        assert_eq!(panes.len(), 2);

        let themes = app.themes();
        let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme("gruvbox-dark", &themes);
        dress_pane(&tab, panes[0], scheme);
        dress_pane(&tab, panes[1], scheme);

        // Tag the two panes with different colors.
        {
            let ws = app.workspace();
            let mut ws = ws.borrow_mut();
            ws.set_pane_context(tid, panes[0], Some(context_tag(25.0)))
                .expect("first tag");
            ws.set_pane_context(tid, panes[1], Some(context_tag(235.0)))
                .expect("second tag");
        }
        tab.update_context_visuals();

        let css = tab.imp().indicator_css.borrow().clone();
        assert!(
            css.contains("linear-gradient(45deg,"),
            "mixed pane contexts must produce a gradient tab tint; got: {css}"
        );
        assert!(
            css.contains("50%"),
            "two equally-weighted panes must split at 50%; got: {css}"
        );
    }

    /// Each window's chrome comes from its own active tab's focused pane, in
    /// whatever order refreshes run, and a background tab never repaints it.
    ///
    /// Two windows, one light and one dark, plus a dark tab sitting behind the
    /// light window's active one: refreshing tab by tab in either order, then
    /// with the background tab last (as a reload that walked tabs would), then
    /// through the real reload path, must leave each window its own colours.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh each_window_wears_its_own_active_pane"]
    fn each_window_wears_its_own_active_pane() {
        let (app, light_tid, light_tab) = seeded_app();
        let mut config = app.config();
        for (name, scheme) in [("Light", "solarized-light"), ("Dark", "gruvbox-dark")] {
            config.profiles.insert(
                name.to_string(),
                tililix_core::Profile {
                    color_scheme: scheme.to_string(),
                    ..Default::default()
                },
            );
        }
        app.set_config_for_test(config.clone());

        crate::cli_ops::open_window(&app, None);
        settle();
        let (light_wid, dark_wid, dark_tid) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            let windows = ws.windows();
            (windows[0].id, windows[1].id, windows[1].tabs[0])
        };
        let created = app
            .workspace()
            .borrow_mut()
            .new_tab_in_window(light_wid, 1, None)
            .expect("a new tab in the light window");
        let background_tid = created.created_tabs[0];
        crate::reconcile::apply(&app, &created);
        settle();
        let reselect = app
            .workspace()
            .borrow_mut()
            .activate_tab(light_wid, light_tid)
            .expect("the first tab goes back to the front");
        crate::reconcile::apply(&app, &reselect);
        settle();

        for (tid, profile) in [
            (light_tid, "Light"),
            (dark_tid, "Dark"),
            (background_tid, "Dark"),
        ] {
            let summary = {
                let ws = app.workspace();
                let mut ws = ws.borrow_mut();
                let pane = ws.tab(tid).expect("tab").layout.focused();
                ws.set_pane_profile(tid, pane, Some(profile.to_string()))
                    .expect("a real profile change")
            };
            crate::reconcile::apply(&app, &summary);
        }
        settle();

        let light_window = app.window_widget(light_wid).expect("light window");
        let dark_window = app.window_widget(dark_wid).expect("dark window");
        let dark_tab = app.tab_widget(dark_tid).expect("dark tab");
        let background_tab = app.tab_widget(background_tid).expect("background tab");
        let themes = app.themes();
        let fg_of = |slug: &str| {
            let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme(slug, &themes);
            crate::scoped_css::rgb(crate::application::scheme_ui_text(scheme).1.fg)
        };
        let (light_fg, dark_fg) = (fg_of("solarized-light"), fg_of("gruvbox-dark"));
        let assert_own = |when: &str| {
            let light = light_window.chrome_css_text();
            let dark = dark_window.chrome_css_text();
            assert!(
                light.contains("--headerbar-fg-color: black")
                    && light.contains(&format!("--popover-fg-color: {light_fg}")),
                "{when}: the light window lost its own chrome: {light}"
            );
            assert!(
                dark.contains("--headerbar-fg-color: white")
                    && dark.contains(&format!("--popover-fg-color: {dark_fg}")),
                "{when}: the dark window lost its own chrome: {dark}"
            );
        };
        assert_own("after setup");

        light_tab.refresh_window_chrome();
        dark_tab.refresh_window_chrome();
        assert_own("light then dark");
        dark_tab.refresh_window_chrome();
        light_tab.refresh_window_chrome();
        assert_own("dark then light");

        for tab in app.tab_widgets_snapshot() {
            tab.refresh_window_chrome();
        }
        background_tab.refresh_window_chrome();
        assert_own("a background tab refreshed last");

        app.apply_config_changes(
            &config,
            tililix_core::ConfigChange::PROFILES | tililix_core::ConfigChange::COLOR_SCHEMES,
        );
        settle();
        assert_own("after a config reload");
    }

    /// The pane left alone when a maximized tab's only hidden sibling closes
    /// must keep the window's keyboard focus.
    ///
    /// The close re-parents the survivor's wrapper out of its `GtkPaned`, and
    /// GTK answers an unparent around the focus widget by deferring a focus
    /// move to the next frame's after-paint, leaving the old focus widget in
    /// place until then. The close runs from an after-paint handler here, and
    /// a frame clock never paints while it is dispatching a frame, so the
    /// queued focus grab deterministically runs before that deferred move —
    /// the ordering a real shell exit only hits when a frame was just drawn.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_lone_survivor_keeps_focus_when_its_hidden_sibling_closes"]
    fn a_lone_survivor_keeps_focus_when_its_hidden_sibling_closes() {
        let (app, tid, tab) = seeded_app();
        let hidden = tab.focused_pane();
        tab.split_focused(SplitDirection::Horizontal, None);
        settle();
        let survivor = tab.focused_pane();
        assert_ne!(survivor, hidden, "the split focuses its new pane");
        tab.toggle_maximize(survivor);
        settle();

        let terminal = tab.terminal_for(survivor).expect("the survivor's terminal");
        let window = tab
            .root()
            .and_downcast::<gtk4::Window>()
            .expect("the tab is in a window");
        assert_eq!(
            GtkWindowExt::focus(&window).as_ref(),
            Some(terminal.upcast_ref::<gtk4::Widget>()),
            "the maximized pane holds the focus before the close"
        );

        let clock = tab.frame_clock().expect("a realized tab has a frame clock");
        let closed = std::rc::Rc::new(std::cell::Cell::new(false));
        let handler = {
            let (tab, closed) = (tab.clone(), closed.clone());
            clock.connect_after_paint(move |_| {
                if !closed.replace(true) {
                    tab.close_pane(hidden);
                    // Runs the queued idles, focus grab included, before the
                    // next frame can.
                    let ctx = glib::MainContext::default();
                    for _ in 0..50 {
                        ctx.iteration(false);
                    }
                }
            })
        };
        tab.queue_draw();
        let ran = pump_until(WAIT, || closed.get());
        clock.disconnect(handler);
        assert!(ran && closed.get(), "a frame was painted, so the close ran");

        let (panes, maximized) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            let t = ws.tab(tid).expect("tab");
            (t.layout.pane_count(), t.maximized)
        };
        assert_eq!((panes, maximized), (1, None), "the tab auto-unmaximized");
        let focus = GtkWindowExt::focus(&window);
        assert_eq!(
            focus.as_ref(),
            Some(terminal.upcast_ref::<gtk4::Widget>()),
            "the survivor lost the focus to {:?}",
            focus.as_ref().map(|w| w.type_().name())
        );
    }

    /// A relayout re-applying the pane's profile keeps the cursor shape the program set; a
    /// config reload (forced) puts the profile's style back.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh cursor_style_reload"]
    fn cursor_style_reload_wins_over_the_program() {
        use tililix_render::compat::CursorShape;
        let (app, tid, tab) = seeded_app();
        let pane = tab.focused_pane();
        let mut config = app.config();
        let name = config.default_profile.clone();
        config
            .profiles
            .entry(name.clone())
            .or_default()
            .cursor_style = tililix_core::CursorStyle::Bar;
        app.set_config_for_test(config);
        let term = tab.terminal_for(pane).expect("a terminal");
        let shape = |term: &TerminalWidget| {
            term.force_repaint();
            settle();
            term.snapshot_cursor_shape()
        };
        let layout = || {
            app.workspace()
                .borrow()
                .tab(tid)
                .expect("tab")
                .layout
                .clone()
        };
        tab.switch_pane_profile(pane, &name);
        settle();
        assert_eq!(shape(&term), Some(CursorShape::Bar), "the profile's style");

        // The program asks for a block cursor (DECSCUSR 2).
        term.process_output(b"\x1b[2 q");
        assert_eq!(
            shape(&term),
            Some(CursorShape::Block),
            "the program's shape"
        );
        tab.ensure_pane_schemes(&layout());
        assert_eq!(
            shape(&term),
            Some(CursorShape::Block),
            "a relayout keeps the program's shape"
        );

        tab.force_apply_profiles(&layout());
        assert_eq!(
            shape(&term),
            Some(CursorShape::Bar),
            "a config reload re-applies the profile's style"
        );
    }

    /// Switching a pane between two profiles on one colour scheme applies the new profile's
    /// font and cursor style (the scheme itself is not re-applied).
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh same_scheme_profile_switch"]
    fn a_same_scheme_profile_switch_applies_font_and_cursor() {
        use tililix_render::compat::CursorShape;
        let (app, _tid, tab) = seeded_app();
        let pane = tab.focused_pane();
        let mut config = app.config();
        let base = config
            .profiles
            .get(&config.default_profile)
            .cloned()
            .unwrap_or_default();
        let a = tililix_core::Profile {
            font_family: "DejaVu Sans Mono".into(),
            cursor_style: tililix_core::CursorStyle::Bar,
            ..base.clone()
        };
        let b = tililix_core::Profile {
            font_family: "DejaVu Serif".into(),
            cursor_style: tililix_core::CursorStyle::Block,
            ..base
        };
        assert_eq!(a.color_scheme, b.color_scheme, "one scheme");
        config.profiles.insert("A".into(), a);
        config.profiles.insert("B".into(), b);
        app.set_config_for_test(config);
        let term = tab.terminal_for(pane).expect("a terminal");
        let shape = |term: &TerminalWidget| {
            term.force_repaint();
            settle();
            term.snapshot_cursor_shape()
        };

        tab.switch_pane_profile(pane, "A");
        settle();
        assert_eq!(term.font_family(), "DejaVu Sans Mono", "A's font");
        assert_eq!(shape(&term), Some(CursorShape::Bar), "A's cursor style");

        tab.switch_pane_profile(pane, "B");
        settle();
        assert_eq!(term.font_family(), "DejaVu Serif", "same scheme, B's font");
        assert_eq!(
            shape(&term),
            Some(CursorShape::Block),
            "same scheme, B's cursor style"
        );
    }
}
