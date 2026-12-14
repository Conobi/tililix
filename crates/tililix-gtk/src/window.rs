//! Main application window for Tililix.
//!
//! Hosts an [`adw::TabView`] for multi-tab support, wrapped in an
//! [`adw::TabOverview`] that provides a full-screen thumbnail grid as the
//! tab switcher. A single header bar holds split buttons, a native
//! [`adw::TabBar`] with per-tab color injection, and CSD controls.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tililix_i18n::{gettext_f, pgettext};

/// Globally unique tab counter for cross-window identification.
pub(crate) static NEXT_TAB_NUMBER: AtomicU32 = AtomicU32::new(1);

/// Counter for unique per-window CSS class names.
static NEXT_WINDOW_CSS_ID: AtomicU32 = AtomicU32::new(1);

/// Source of each window's pacer id in the bench log.
#[cfg(feature = "bench")]
static NEXT_PACER_ID: AtomicU32 = AtomicU32::new(1);

/// Where a user close of a window stands in the running-jobs confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloseGate {
    /// The next user close checks for running jobs.
    Ask,
    /// The dialog is up; further close requests are swallowed.
    Asking,
    /// The user chose Close; the next close request goes through.
    Confirmed,
}

thread_local! {
    /// When true, Window::constructed() skips create_tab().
    /// Set by new_empty(), cleared immediately after construction.
    static SKIP_INITIAL_TAB: Cell<bool> = const { Cell::new(false) };
}

mod imp {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::atomic::Ordering;

    use glib::subclass::prelude::*;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;
    use libadwaita as adw;
    use libadwaita::prelude::*;
    use libadwaita::subclass::prelude::*;
    use tililix_core::WindowId;
    use tililix_i18n::{gettext, pgettext};

    /// Weak handles of the panes this window's pacer knows.
    pub(super) type PacedPanes = std::collections::HashMap<
        crate::terminal_widget::PaneKey,
        glib::WeakRef<crate::terminal_widget::TerminalWidget>,
    >;

    /// Inner implementation for [`super::Window`].
    pub struct Window {
        /// The tab view holding tab pages.
        pub(super) tab_view: adw::TabView,
        /// The native Adwaita tab bar.
        pub(super) tab_bar: RefCell<Option<adw::TabBar>>,
        /// The window title widget (visible only with a single tab).
        pub(super) title_widget: RefCell<Option<adw::WindowTitle>>,
        /// Signal handler tracking the active tab's focused-title-changed.
        pub(super) title_signal: RefCell<Option<(glib::Object, glib::SignalHandlerId)>>,
        /// Transparent surface over the content area that receives tab
        /// drops. Inert unless a tab drag is in flight.
        pub(super) drop_surface: RefCell<Option<gtk4::DrawingArea>>,
        /// Highlight state shared with the drop surface's draw/motion closures.
        pub(super) drop_surface_state: RefCell<Option<Rc<crate::dnd::SurfaceState>>>,
        /// The `Workspace` id this window renders, once registered by the reconciler.
        pub(super) window_id: Cell<Option<WindowId>>,
        /// This window's own stylesheet: every colour derived from its
        /// active tab's focused pane. Written only by `refresh_chrome`.
        pub(super) chrome_css: RefCell<Option<gtk4::CssProvider>>,
        /// The text last loaded into `chrome_css`, so a refresh that changes
        /// nothing skips the restyle.
        pub(super) chrome_css_text: RefCell<String>,
        /// Unique CSS class scoping this window's stylesheet (e.g. `tililix-w-1`).
        pub(super) chrome_css_class: String,
        /// The scheme `chrome_css` was built from (the focused pane's), kept
        /// for the toasts no pane sent, which wear it.
        pub(super) chrome_scheme: RefCell<Option<tililix_core::ColorScheme>>,
        /// The accent `chrome_css` hands libadwaita (`None`: System), kept
        /// for the same toasts.
        pub(super) chrome_accent: Cell<Option<tililix_core::accent::Accent>>,
        /// The stops of the gradient currently painted behind the header, kept
        /// so each tab can be asked what colour sits underneath it.
        pub(super) gradient_stops: RefCell<Vec<crate::application::GradientStop>>,
        /// Whether a tab-foreground resample is already armed on the frame
        /// clock, so overlapping triggers do not stack callbacks.
        pub(super) tab_fg_armed: Cell<bool>,
        /// Horizontal box holding the title mark and the title widget; shown
        /// only while the tab bar is hidden (single tab).
        pub(super) title_box: RefCell<Option<gtk4::Box>>,
        /// The single-tab context mark (a coloured dot before the title).
        pub(super) title_mark: RefCell<Option<gtk4::DrawingArea>>,
        /// Color distribution read by the title mark's draw function.
        #[allow(clippy::type_complexity)]
        pub(super) title_mark_colors: Rc<RefCell<Vec<((u8, u8, u8), f64)>>>,
        /// Handler id of the `close-page` connection, blocked around the
        /// reconciler's own `close_page` calls so a model-originated close
        /// never re-enters the user-close path.
        pub(super) close_page_handler: RefCell<Option<glib::SignalHandlerId>>,
        /// The header's main menu button.
        pub(super) menu_button: RefCell<Option<gtk4::MenuButton>>,
        /// Nesting depth of `close_page_silently`: while an outer call holds
        /// the handler id out of its cell (with the signal blocked), a
        /// re-entrant call must neither take the empty cell nor block again.
        pub(super) close_page_depth: Cell<u32>,
        /// The visual bell's flash under the window bar's contents.
        pub(super) bar_flash: crate::pane_status::BellFlash,
        /// The notification toasts over the window's content.
        pub(super) toasts: RefCell<Option<crate::toast::ToastLayer>>,
        /// Shader failure notices this window showed.
        pub(super) shader_notices: RefCell<crate::shaders::NoticeBook>,
        /// The pane that last held the keyboard focus in this window.
        pub(super) shader_focus:
            RefCell<Option<glib::WeakRef<crate::terminal_widget::TerminalWidget>>>,
        /// The tab overview, kept to read and close it.
        pub(super) tab_overview: RefCell<Option<adw::TabOverview>>,
        /// The page a tab drag last detached from this view, with its
        /// position. `create-window` names no page, so this is how it learns
        /// which tab is being torn off.
        pub(super) dragged_page: RefCell<Option<(glib::WeakRef<adw::TabPage>, i32)>>,
        /// Draw pacing of this window's unfocused panes.
        pub(super) pacer:
            RefCell<tililix_term::pacing::WindowPacer<crate::terminal_widget::PaneKey>>,
        /// The panes a slow tick may hand back, by key.
        pub(super) paced_panes: RefCell<PacedPanes>,
        /// The slow tick callback is installed on the frame clock.
        pub(super) pacer_tick: Cell<bool>,
        /// This window's id in the bench log's `pacer` lines; set once, when
        /// its pacer is created.
        #[cfg(feature = "bench")]
        pub(super) pacer_id: u32,
        /// Slow ticks run, and those that fired.
        #[cfg(test)]
        pub(super) pacer_counts: Cell<(u64, u64)>,
        /// The compositor blur behind this window, on while the appearance
        /// settings ask for it.
        pub(super) compositor_blur: crate::compositor_blur::WindowBlur,
        /// Where a user close of this window stands in the running-jobs
        /// confirmation.
        pub(super) close_gate: Cell<super::CloseGate>,
        /// Ctrl, Alt and Super as held at this window's latest key press,
        /// recorded by the capture observer; what a cycle started by that
        /// press is held by.
        pub(super) held_mods: Cell<tililix_core::KeyModifiers>,
        /// The modifiers whose release commits the running recent-use cycle;
        /// `NONE` while none runs.
        pub(super) cycle_mods: Cell<tililix_core::KeyModifiers>,
        /// The card listing the recently used tabs while a cycle runs.
        pub(super) switcher: crate::switcher_card::SwitcherCard,
        /// The pending delay before the card first shows, if the cycle's
        /// first step is still waiting for it.
        pub(super) switcher_timer: RefCell<Option<glib::SourceId>>,
    }

    impl Default for Window {
        fn default() -> Self {
            Self {
                tab_view: adw::TabView::new(),
                tab_bar: RefCell::new(None),
                title_widget: RefCell::new(None),
                title_signal: RefCell::new(None),
                drop_surface: RefCell::new(None),
                drop_surface_state: RefCell::new(None),
                window_id: Cell::new(None),
                chrome_css: RefCell::new(None),
                chrome_css_text: RefCell::new(String::new()),
                chrome_css_class: format!(
                    "tililix-w-{}",
                    super::NEXT_WINDOW_CSS_ID.fetch_add(1, Ordering::Relaxed)
                ),
                chrome_scheme: RefCell::new(None),
                chrome_accent: Cell::new(None),
                gradient_stops: RefCell::new(Vec::new()),
                tab_fg_armed: Cell::new(false),
                title_box: RefCell::new(None),
                title_mark: RefCell::new(None),
                title_mark_colors: Rc::new(RefCell::new(Vec::new())),
                close_page_handler: RefCell::new(None),
                menu_button: RefCell::new(None),
                close_page_depth: Cell::new(0),
                bar_flash: crate::pane_status::BellFlash::new(),
                toasts: RefCell::new(None),
                shader_notices: RefCell::default(),
                shader_focus: RefCell::default(),
                tab_overview: RefCell::new(None),
                dragged_page: RefCell::new(None),
                pacer: RefCell::new(tililix_term::pacing::WindowPacer::new()),
                paced_panes: RefCell::default(),
                pacer_tick: Cell::new(false),
                #[cfg(feature = "bench")]
                pacer_id: super::NEXT_PACER_ID.fetch_add(1, Ordering::Relaxed),
                #[cfg(test)]
                pacer_counts: Cell::new((0, 0)),
                compositor_blur: Default::default(),
                close_gate: Cell::new(super::CloseGate::Ask),
                held_mods: Cell::new(tililix_core::KeyModifiers::NONE),
                cycle_mods: Cell::new(tililix_core::KeyModifiers::NONE),
                switcher: crate::switcher_card::SwitcherCard::new(),
                switcher_timer: RefCell::new(None),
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
            // Scopes the chrome stylesheet to Tililix's own windows. The
            // terminal background rules make `window` transparent so the
            // configured opacity shows through; unscoped, they also hit every
            // dialog GTK opens for us (the color chooser above all), leaving it
            // see-through. See `build_chrome_css`.
            window.add_css_class(super::TILILIX_WINDOW_CLASS);

            let tab_view = &self.tab_view;
            // The tab view's own switching shortcuts run in the capture phase,
            // ahead of the terminal: they would pre-empt the keybind table,
            // which owns these keys so that rebinding or unbinding them works.
            // Alt+0 and the reorder shortcuts have no action of ours and stay.
            tab_view.remove_shortcuts(super::TAB_VIEW_SHORTCUTS_OWNED_BY_KEYBINDS);

            // === Custom header bar: Box inside WindowHandle for full layout control ===
            let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            bar.add_css_class("toolbar");
            bar.set_margin_start(6);
            bar.set_margin_end(6);

            // -- Left: split buttons --
            let split_v_btn = gtk4::Button::from_icon_name("tililix-dock-to-bottom-symbolic");
            split_v_btn.add_css_class("flat");

            let split_h_btn = gtk4::Button::from_icon_name("tililix-dock-to-left-symbolic");
            split_h_btn.add_css_class("flat");

            let tv_weak = tab_view.downgrade();
            split_v_btn.connect_clicked(move |_| {
                if let Some(tv) = tv_weak.upgrade() {
                    if let Some(page) = tv.selected_page() {
                        if let Some(tab) = page.child().downcast_ref::<crate::tab::TabWidget>() {
                            tab.split_focused(tililix_core::SplitDirection::Vertical, None);
                        }
                    }
                }
            });

            let tv_weak = tab_view.downgrade();
            split_h_btn.connect_clicked(move |_| {
                if let Some(tv) = tv_weak.upgrade() {
                    if let Some(page) = tv.selected_page() {
                        if let Some(tab) = page.child().downcast_ref::<crate::tab::TabWidget>() {
                            tab.split_focused(tililix_core::SplitDirection::Horizontal, None);
                        }
                    }
                }
            });

            // "+" button first, before the split buttons.
            let plus_btn = gtk4::Button::from_icon_name("tililix-new-window-symbolic");
            plus_btn.add_css_class("flat");
            plus_btn.set_action_name(Some("win.new-tab"));

            // One lookup each: the name is also the button's tooltip.
            // Translators: [a11y-name] Header bar › New tab button. Screen-reader name of the icon button that opens a new tab in this window. Also its tooltip.
            let new_tab_label = pgettext("header-bar", "New Tab");
            // Translators: [a11y-name] Header bar › Split vertically button. Screen-reader name of the icon button that splits the focused pane in two, one above the other. Also its tooltip.
            let split_v_label = pgettext("header-bar", "Split Vertically");
            // Translators: [a11y-name] Header bar › Split horizontally button. Screen-reader name of the icon button that splits the focused pane in two, side by side. Also its tooltip.
            let split_h_label = pgettext("header-bar", "Split Horizontally");
            plus_btn.update_property(&[gtk4::accessible::Property::Label(&new_tab_label)]);
            split_v_btn.update_property(&[gtk4::accessible::Property::Label(&split_v_label)]);
            split_h_btn.update_property(&[gtk4::accessible::Property::Label(&split_h_label)]);

            // Hold-to-pick: a short click keeps its normal action, a 0.5 s
            // hold opens the creation picker (profile list + context dots).
            let w = window.downgrade();
            super::install_hold_to_pick(&plus_btn, move |btn| {
                let Some(window) = w.upgrade() else { return };
                let w_inner = window.downgrade();
                // A new tab has no panes yet: it resolves to the global
                // default profile, so that is the row the picker checks.
                window.show_creation_picker(btn, None, move |name, tag| {
                    if let Some(win) = w_inner.upgrade() {
                        win.create_tab_with(Some(&name), tag);
                    }
                });
            });
            for (btn, direction) in [
                (&split_v_btn, tililix_core::SplitDirection::Vertical),
                (&split_h_btn, tililix_core::SplitDirection::Horizontal),
            ] {
                let w = window.downgrade();
                super::install_hold_to_pick(btn, move |btn| {
                    let Some(window) = w.upgrade() else { return };
                    let w_inner = window.downgrade();
                    // A split inherits the focused pane's profile, so that is
                    // the row the picker checks — not the global default.
                    let inherited = window.selected_tab().and_then(|s| s.focused_pane_profile());
                    window.show_creation_picker(btn, inherited, move |name, tag| {
                        if let Some(tab) = w_inner.upgrade().and_then(|w| w.selected_tab()) {
                            tab.split_focused_with(direction, Some(&name), tag);
                        }
                    });
                });
            }

            // Group left buttons for per-zone foreground coloring.
            let start_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            start_box.add_css_class("toolbar-start");
            start_box.append(&plus_btn);
            start_box.append(&split_v_btn);
            start_box.append(&split_h_btn);

            let separator = gtk4::Separator::new(gtk4::Orientation::Vertical);
            separator.set_margin_start(4);
            separator.set_margin_end(4);
            separator.set_margin_top(6);
            separator.set_margin_bottom(6);
            start_box.append(&separator);

            bar.append(&start_box);

            // -- Center: native adw::TabBar (2+ tabs) OR window title
            //    (single tab). Only one of the two is visible at a time;
            //    both expand to fill the middle of the header. --
            //
            // `autohide` is what makes a single-tab window a valid drop
            // target: libadwaita reveals the bar when the view has 2+ tabs,
            // has pinned tabs, *or a tab is being transferred*. Hiding the
            // bar by hand instead would remove the drop target entirely.
            let tab_bar = adw::TabBar::new();
            tab_bar.set_view(Some(tab_view));
            tab_bar.set_expand_tabs(false);
            tab_bar.set_autohide(true);
            tab_bar.set_hexpand(true);
            tab_bar.add_css_class("toolbar-center");

            let title_widget = adw::WindowTitle::new("Tililix", "");

            // Right-click on the single-tab title → tab-scope popover.
            {
                let right_click = gtk4::GestureClick::new();
                right_click.set_button(gdk4::BUTTON_SECONDARY);
                let w = window.downgrade();
                let title_weak = title_widget.downgrade();
                right_click.connect_pressed(move |gesture, _n_press, x, y| {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                    let Some(window) = w.upgrade() else { return };
                    if let Some(tab) = window.selected_tab() {
                        if let Some(title) = title_weak.upgrade() {
                            tab.show_tab_context_popover(&title, x, y);
                        }
                    }
                });
                title_widget.add_controller(right_click);
            }

            // Double-click on the single-tab title → rename popover, as on a
            // tab in the bar. Claimed, so the header bar's own double-click
            // (maximize the window) is left to its empty space.
            {
                let double_click = gtk4::GestureClick::new();
                double_click.set_button(gdk4::BUTTON_PRIMARY);
                let w = window.downgrade();
                let title_weak = title_widget.downgrade();
                double_click.connect_pressed(move |gesture, n_press, _, _| {
                    if n_press != 2 {
                        return;
                    }
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                    let Some(window) = w.upgrade() else { return };
                    if let (Some(tab), Some(title)) = (window.selected_tab(), title_weak.upgrade())
                    {
                        crate::tab_rename::open(&tab, Some(title.upcast()));
                    }
                });
                title_widget.add_controller(double_click);
            }

            bar.append(&tab_bar);

            // Single-tab context mark: a dot before the title, painted from
            // the active tab's context by the active-tab hook.
            let title_mark = gtk4::DrawingArea::new();
            title_mark.set_content_width(12);
            title_mark.set_content_height(12);
            title_mark.set_valign(gtk4::Align::Center);
            title_mark.set_visible(false);
            title_mark.set_accessible_role(gtk4::AccessibleRole::Img);
            // Translators: [a11y-name] Window › Title. Read by screen readers for the coloured mark of the current tab's context colour. Max 30 chars.
            let mark_label = gettext("Tab context mark");
            title_mark.update_property(&[gtk4::accessible::Property::Label(&mark_label)]);
            let mark_colors = self.title_mark_colors.clone();
            title_mark.set_draw_func(move |_da, cr, width, height| {
                let colors = mark_colors.borrow();
                if colors.is_empty() {
                    return;
                }
                let cx = width as f64 / 2.0;
                let cy = height as f64 / 2.0;
                let radius = cx.min(cy) - 1.0;
                cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
                if colors.len() == 1 {
                    let (r, g, b) = colors[0].0;
                    cr.set_source_rgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
                    let _ = cr.fill();
                } else {
                    cr.clip();
                    let grad = cairo::LinearGradient::new(0.0, height as f64, width as f64, 0.0);
                    let mut offset = 0.0_f64;
                    for (i, ((r, g, b), frac)) in colors.iter().enumerate() {
                        let rf = *r as f64 / 255.0;
                        let gf = *g as f64 / 255.0;
                        let bf = *b as f64 / 255.0;
                        grad.add_color_stop_rgb(offset, rf, gf, bf);
                        offset += frac;
                        if i < colors.len() - 1 {
                            grad.add_color_stop_rgb(offset, rf, gf, bf);
                        }
                    }
                    let _ = cr.set_source(&grad);
                    let _ = cr.paint();
                }
            });

            // The box expands to hold the centre of the header, but is aligned
            // rather than filled: the title doubles as the drag handle for a
            // lone tab, and only its own extent should stop the
            // surrounding header from moving the window.
            let title_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            title_box.set_hexpand(true);
            title_box.set_halign(gtk4::Align::Center);
            title_box.add_css_class("toolbar-center");
            title_box.append(&title_mark);
            title_box.append(&title_widget);
            bar.append(&title_box);
            *self.title_box.borrow_mut() = Some(title_box);
            *self.title_mark.borrow_mut() = Some(title_mark);

            // A tab dropped here from another window arrives through
            // libadwaita's extra-drop-target channel.
            crate::dnd::setup_tab_drop_target(&tab_bar);

            // Added last so it runs first: GTK runs drop controllers
            // last-added-first, and this one is the broader matcher.
            crate::dnd::setup_pane_drop_target(&tab_bar);

            // -- Right: overview, menu, CSD --
            let overview_btn = gtk4::Button::from_icon_name("tililix-grid-view-symbolic");
            overview_btn.add_css_class("flat");
            overview_btn.set_action_name(Some("win.toggle-overview"));

            let menu_button = gtk4::MenuButton::new();
            menu_button.set_icon_name("tililix-more-vert-symbolic");
            // Translators: [tooltip] Header bar › Main menu button. Tooltip of the icon
            // button that opens the main menu; screen readers also read it as the
            // button's name.
            menu_button.set_tooltip_text(Some(&gettext("Main Menu")));
            menu_button.add_css_class("flat");
            *self.menu_button.borrow_mut() = Some(menu_button.clone());

            // The split buttons call the tab directly: `pane.*` lives on each
            // TabWidget, which the header is outside of. Their hints still
            // come from the pane actions they match.
            // The split buttons call the tab directly: `pane.*` lives on each
            // TabWidget, which the header is outside of. Their hints still
            // come from the pane actions they match.
            for (button, label, action) in [
                (&plus_btn, new_tab_label, "win.new-tab"),
                (&split_v_btn, split_v_label, "pane.split-down"),
                (&split_h_btn, split_h_label, "pane.split-right"),
                (
                    &overview_btn,
                    // Translators: [tooltip] Header bar › Tab overview button. Shows every tab of the window as a grid of thumbnails. Max 30 chars.
                    gettext("Tab Overview"),
                    "win.toggle-overview",
                ),
            ] {
                crate::kbd::ShortcutTooltip::new(label, action).install(button);
            }
            // Built on every opening, like the right-click menus, so its
            // shortcut hints are the table's at that moment.
            menu_button.set_create_popup_func(|button| {
                button.set_popover(Some(&super::main_menu()));
            });

            let window_controls = gtk4::WindowControls::new(gtk4::PackType::End);

            // Group right buttons for per-zone foreground coloring.
            let end_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            end_box.add_css_class("toolbar-end");
            end_box.append(&overview_btn);
            end_box.append(&menu_button);
            end_box.append(&window_controls);
            bar.append(&end_box);

            // The bell flash draws under the bar's contents, inside the
            // handle so the `.top-bar > windowhandle` rules still match. Both
            // are overlays, so the flash can come first; the bar alone sizes
            // the overlay.
            let bar_overlay = gtk4::Overlay::new();
            bar_overlay.add_overlay(self.bar_flash.widget());
            bar_overlay.add_overlay(&bar);
            bar_overlay.set_measure_overlay(&bar, true);

            // Wrap in WindowHandle for window dragging.
            let handle = gtk4::WindowHandle::new();
            handle.add_css_class(super::WINDOW_BAR_CLASS);
            handle.set_child(Some(&bar_overlay));

            // The title is the grab point for a lone tab, which has no
            // tab to drag.
            crate::dnd::install_tab_drag_handle(&title_widget, &window);

            // Store references.
            *self.tab_bar.borrow_mut() = Some(tab_bar.clone());
            *self.title_widget.borrow_mut() = Some(title_widget);

            // Settle the header for the starting state. `tabs-revealed` is
            // already false and stays false for the first tab, so its
            // notify never fires and cannot do this first pass.
            window.update_header_content();

            // === Toolbar view: custom header + content ===
            let toolbar_view = adw::ToolbarView::new();
            toolbar_view.add_top_bar(&handle);

            // The tab drop surface sits *outside* any page, deliberately.
            // libadwaita makes every page's content untargetable for the whole
            // duration of a tab drag, so a drop target inside a pane is pruned
            // from hit-testing and never sees the drag at all.
            let (drop_surface, drop_target, surface_state) =
                crate::dnd::create_tab_drop_surface(&window);
            let content_overlay = gtk4::Overlay::new();
            content_overlay.set_child(Some(tab_view));
            content_overlay.add_overlay(&drop_surface);
            content_overlay.add_overlay(self.switcher.widget());
            let w = window.downgrade();
            self.switcher.connect_row_activated(move |index| {
                if let Some(window) = w.upgrade() {
                    window.commit_recent_cycle_at(index);
                }
            });
            drop_surface.add_controller(drop_target);
            *self.drop_surface.borrow_mut() = Some(drop_surface);
            *self.drop_surface_state.borrow_mut() = Some(surface_state);

            toolbar_view.set_content(Some(&content_overlay));

            // === Tab overview: wraps everything, provides thumbnail grid ===
            let tab_overview = adw::TabOverview::new();
            tab_overview.set_view(Some(tab_view));
            tab_overview.set_child(Some(&toolbar_view));
            tab_overview.set_enable_new_tab(true);
            tab_overview.set_enable_search(true);

            // Toasts float over everything, the open overview included: an
            // open overview hides every pane, so it is when toasts matter.
            // Top stacks stay below the header bar.
            let toasts = crate::toast::ToastLayer::new(&tab_overview, &toolbar_view);
            window.set_content(Some(toasts.widget()));
            *self.toasts.borrow_mut() = Some(toasts);
            *self.tab_overview.borrow_mut() = Some(tab_overview.clone());

            // A pane's visibility depends on these three. Attention is
            // re-evaluated once the change settles.
            window.connect_is_active_notify(|_| crate::notifications::resync_default());
            window.connect_is_active_notify(|w| {
                if w.is_active() {
                    crate::desktop_notify::urgency::clear(w);
                }
            });
            // Pane focus moving inside the window wakes the two panes' shaders.
            window.connect_focus_widget_notify(|w| w.on_pane_focus_moved());
            tab_overview.connect_open_notify(|_| crate::notifications::resync_default());
            tab_view.connect_selected_page_notify(|_| crate::notifications::resync_default());

            // Native AdwTabBar installs a tab drop target on the view itself —
            // the whole window body — that re-accepts any tab released over the
            // content, so a tab could only be torn off by dropping it fully
            // outside the window. Neuter it so a tab dropped on the body tears
            // off into its own window. See `disable_content_tab_drop_targets`.
            super::disable_content_tab_drop_targets(tab_view);

            // --- Signal: create-tab (from overview "+" button) ---
            let w = window.downgrade();
            tab_overview.connect_create_tab(move |_overview| {
                let window = w.upgrade().expect("window should exist during create-tab");
                window.create_tab(None)
            });

            // --- Signal: close-page (confirm closure, routed through the model) ---
            //
            // libadwaita fires this as a confirmation with the page still
            // attached. For a registered tab: complete the page removal
            // (`close_page_finish`), then drive `Workspace::close_tab` +
            // reconcile under the origin guard, so the reconcile's teardown does
            // not `close_page` the now-removed page again and loop.
            //
            // A model-originated last-pane / window close goes through
            // `close_page_silently`, which blocks this handler by id so the
            // default class handler alone completes it. Should such a close
            // still land here (a tab already gone from the workspace), it
            // is simply completed, never routed a second time. An unregistered
            // legacy tab is completed directly.
            //
            // A user close of a tab running jobs first asks
            // (`close_confirm::ask`): the page stays "closing" until the
            // answer, and Cancel hands it back with `close_page_finish(false)`.
            let close_page_id = tab_view.connect_close_page(move |tab_view, page| {
                let tab = page.child().downcast::<crate::tab::TabWidget>().ok();
                if let Some(tab) = tab.filter(|_| super::tab_is_modelled(page)) {
                    let (view, pending) = (tab_view.downgrade(), page.clone());
                    let asked = crate::close_confirm::ask(
                        tab_view,
                        crate::close_confirm::CloseScope::Tab,
                        &tab.busy_panes(),
                        move |close| {
                            let Some(view) = view.upgrade() else {
                                return;
                            };
                            // A tab the model dropped meanwhile (its shells
                            // exited) is finished either way.
                            if close || !super::tab_is_modelled(&pending) {
                                super::finish_close_page(&view, &pending);
                            } else {
                                view.close_page_finish(&pending, false);
                            }
                        },
                    );
                    if asked {
                        return glib::Propagation::Stop;
                    }
                }
                super::finish_close_page(tab_view, page);
                glib::Propagation::Stop
            });
            *self.close_page_handler.borrow_mut() = Some(close_page_id);

            // --- Signals: window outlives its last tab? ---
            //
            // Both handlers are needed.  Closing a tab drops `n-pages`
            // directly, but a tab leaving for another window does not:
            // the page detaches (taking `n-pages` to zero mid-transfer,
            // when closing is unsafe) and the transfer only ends once the
            // *other* view has taken it.  `is-transferring-page` is notified
            // group-wide, so this window still hears when that happens.
            //
            // Header content (`update_header_content`) is NOT called here —
            // it is driven solely by `tabs-revealed` (see below), keeping a
            // single source of truth for tab-bar / title visibility.
            let w = window.downgrade();
            tab_view.connect_notify_local(Some("n-pages"), move |_tv, _| {
                if let Some(window) = w.upgrade() {
                    window.close_if_empty();
                }
            });

            let w = window.downgrade();
            tab_view.connect_is_transferring_page_notify(move |tv| {
                let Some(window) = w.upgrade() else { return };
                window.close_if_empty();
                if tv.is_transferring_page() {
                    window.set_drop_surface_active(true);
                } else {
                    // Hiding the surface mid-notify unmaps its drop target,
                    // which finishes the drop again and re-enters libadwaita's
                    // drag end before the first has finished: the page is
                    // attached twice and its chip is left in the source strip.
                    let w = window.downgrade();
                    let tv = tv.downgrade();
                    glib::idle_add_local_once(move || {
                        // A new drag may have started since: keep its surface.
                        let dragging = tv.upgrade().is_some_and(|tv| tv.is_transferring_page());
                        if let Some(window) = w.upgrade().filter(|_| !dragging) {
                            window.set_drop_surface_active(false);
                        }
                    });
                }
            });

            // A native libadwaita tab drag can move a page into this window's view
            // without touching the model. Mirror that transfer into the workspace so the
            // model stays the source of truth (the missing sibling of the create-window
            // tear-off sync).
            let w = window.downgrade();
            tab_view.connect_page_attached(move |_tv, page, position| {
                if let Some(window) = w.upgrade() {
                    window.sync_native_transfer(page, position);
                }
            });

            // A same-window tab reorder (user drags a tab to a new position
            // within the same bar) is handled entirely by libadwaita. Mirror
            // the final position into the workspace model so the model stays
            // the source of truth. When the reconcile's own `reorder_page`
            // fires this signal, the model already agrees — `NoOp` is the
            // natural guard against re-entrancy.
            let w = window.downgrade();
            tab_view.connect_page_reordered(move |_tv, page, position| {
                if let Some(window) = w.upgrade() {
                    window.sync_native_reorder(page, position);
                }
            });

            // --- Signal: close-request (WM / close-button window close) ---
            //
            // Route a whole-window close through the workspace so the model does
            // not keep a ghost window that a later op would mis-resolve. GTK's
            // `Proceed` return destroys the window and its widget subtree, reaping
            // every shell, so only the model + registries need updating here. The
            // window widget is unregistered *before* applying, so the reconcile's
            // `remove_window` cannot re-enter this in-flight close by calling
            // `window.close()` again. An unregistered legacy window carries no id
            // and closes with no model change.
            //
            // A registered window whose panes run jobs asks first
            // (`confirm_close`) and stops this close; a confirmed close
            // re-enters here and falls through.
            window.connect_close_request(move |window| {
                if window.confirm_close() {
                    return glib::Propagation::Stop;
                }
                if let Some(wid) = window.window_id() {
                    if let Some(app) = window
                        .application()
                        .and_then(|a| a.downcast::<crate::application::Application>().ok())
                    {
                        // Borrow dropped at the semicolon, before `apply`.
                        let summary = app.workspace().borrow_mut().close_window(wid).ok();
                        if let Some(summary) = summary {
                            app.unregister_window(wid);
                            crate::reconcile::apply(&app, &summary);
                        }
                    }
                }
                glib::Propagation::Proceed
            });

            // --- Signal: create-window (tab tear-off, and husk re-homing) ---
            //
            // `create-window` names no page, so remember which one a tab drag
            // detached; `tear_off_view` reads it back. Only detaches made while
            // a transfer is in flight count: a plain close is not a drag.
            let w = window.downgrade();
            tab_view.connect_page_detached(move |tv, page, position| {
                if !tv.is_transferring_page() {
                    return;
                }
                if let Some(window) = w.upgrade() {
                    *window.imp().dragged_page.borrow_mut() = Some((page.downgrade(), position));
                }
            });
            let w = window.downgrade();
            tab_view.connect_create_window(move |tab_view| {
                Some(match w.upgrade() {
                    Some(window) => window.tear_off_view(),
                    None => tab_view.clone(),
                })
            });

            // --- Signal: selected-page → activate_tab (view→model) ---
            //
            // Returns early while a reconcile applies (its own idle-queued
            // `set_selected_page`); the hook the resulting `restrip` runs does
            // the title/sensitivity/gradient work. `NoOp` (already active) and
            // `UnknownTab` (a page mid-transfer the model does not list
            // here yet) and `UnknownWindow` (a window already dropped from the
            // model, its close in flight) are ignored.
            let w = window.downgrade();
            tab_view.connect_selected_page_notify(move |tv| {
                let Some(window) = w.upgrade() else { return };
                // The chrome follows the page on screen, whoever selected it:
                // this fires for the reconcile's idle-queued selection too.
                window.refresh_chrome();
                let Some(app) = window
                    .application()
                    .and_then(|a| a.downcast::<crate::application::Application>().ok())
                else {
                    return;
                };
                if app.is_applying() {
                    return;
                }
                let Some(wid) = window.window_id() else {
                    return;
                };
                let Some(tid) = tv
                    .selected_page()
                    .and_then(|p| p.child().downcast::<crate::tab::TabWidget>().ok())
                    .and_then(|s| s.tab_id())
                else {
                    return;
                };
                // Borrow dropped at the semicolon, before `apply`.
                let summary = app.workspace().borrow_mut().activate_tab(wid, tid);
                match summary {
                    Ok(summary) => crate::reconcile::apply(&app, &summary),
                    Err(tililix_core::OpError::NoOp)
                    | Err(tililix_core::OpError::UnknownTab(_))
                    | Err(tililix_core::OpError::UnknownWindow(_)) => {}
                    Err(e) => log::warn!("selected-page: activate_tab refused: {e}"),
                }
            });

            // --- Signal: sole trigger for tab-bar / title toggle ---
            //
            // `tabs-revealed` is the single source of truth for header
            // content: autohide reacts internally to `n-pages` and
            // `is-transferring-page`, so we follow its outcome rather
            // than duplicating the logic.
            let w = window.downgrade();
            tab_bar.connect_notify_local(Some("tabs-revealed"), move |_bar, _| {
                if let Some(window) = w.upgrade() {
                    window.update_header_content();
                    window.queue_tab_foreground_refresh();
                }
            });

            // --- Signals: everything that moves a tab across the gradient ---
            //
            // A tab's label colour is a function of where it sits, so it has to
            // be recomputed whenever the strip is re-laid out: tabs added,
            // removed or reordered, and the window resized. The gradient's own
            // changes are covered by `apply_chrome`.
            for property in ["default-width", "maximized"] {
                let w = window.downgrade();
                window.connect_notify_local(Some(property), move |_, _| {
                    if let Some(window) = w.upgrade() {
                        window.queue_tab_foreground_refresh();
                    }
                });
            }

            // Scrolling the strip moves every tab across the gradient without
            // any of the signals below firing. Kinetic scrolling also carries
            // on after the gesture ends, so this resamples for about a second
            // rather than for the few frames a relayout takes.
            let w = window.downgrade();
            crate::tab_bar::connect_scroll_signal(&tab_bar, move || {
                if let Some(window) = w.upgrade() {
                    window.queue_tab_foreground_refresh_for(super::SCROLL_RESAMPLE_FRAMES);
                }
            });

            let w = window.downgrade();
            tab_view.connect_page_attached(move |_, _, _| {
                if let Some(window) = w.upgrade() {
                    window.refresh_chrome();
                    window.queue_tab_foreground_refresh();
                }
            });
            let w = window.downgrade();
            tab_view.connect_page_detached(move |_, _, _| {
                if let Some(window) = w.upgrade() {
                    window.refresh_chrome();
                    window.queue_tab_foreground_refresh();
                }
            });
            let w = window.downgrade();
            tab_view.connect_page_reordered(move |_, _, _| {
                if let Some(window) = w.upgrade() {
                    window.queue_tab_foreground_refresh();
                }
            });

            // --- Per-tab color injection ---
            crate::tab_bar::connect_color_signals(&tab_bar, tab_view);
            crate::tab_bar::apply_tab_colors(&tab_bar);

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

            let action_new_tab = gio::SimpleAction::new("new-tab", None);
            let w = window.downgrade();
            action_new_tab.connect_activate(move |_, _| {
                if let Some(window) = w.upgrade() {
                    window.create_tab(None);
                }
            });
            win_actions.add_action(&action_new_tab);

            let action_close_tab = gio::SimpleAction::new("close-tab", None);
            let tv = tab_view.downgrade();
            action_close_tab.connect_activate(move |_, _| {
                if let Some(tv) = tv.upgrade() {
                    if let Some(page) = tv.selected_page() {
                        tv.close_page(&page);
                    }
                }
            });
            win_actions.add_action(&action_close_tab);

            let action_next = gio::SimpleAction::new("next-tab", None);
            let tv = tab_view.downgrade();
            action_next.connect_activate(move |_, _| {
                if let Some(tv) = tv.upgrade() {
                    super::select_wrapped(&tv, true);
                }
            });
            win_actions.add_action(&action_next);

            let action_prev = gio::SimpleAction::new("prev-tab", None);
            let tv = tab_view.downgrade();
            action_prev.connect_activate(move |_, _| {
                if let Some(tv) = tv.upgrade() {
                    super::select_wrapped(&tv, false);
                }
            });
            win_actions.add_action(&action_prev);

            let action_cycle = gio::SimpleAction::new("cycle-tabs", None);
            let w = window.downgrade();
            action_cycle.connect_activate(move |_, _| {
                if let Some(window) = w.upgrade() {
                    window.cycle_tabs(false);
                }
            });
            win_actions.add_action(&action_cycle);

            let action_first = gio::SimpleAction::new("first-tab", None);
            let tv = tab_view.downgrade();
            action_first.connect_activate(move |_, _| {
                if let Some(tv) = tv.upgrade() {
                    if tv.n_pages() > 0 {
                        tv.set_selected_page(&tv.nth_page(0));
                    }
                }
            });
            win_actions.add_action(&action_first);

            let action_last = gio::SimpleAction::new("last-tab", None);
            let tv = tab_view.downgrade();
            action_last.connect_activate(move |_, _| {
                if let Some(tv) = tv.upgrade() {
                    let n = tv.n_pages();
                    if n > 0 {
                        tv.set_selected_page(&tv.nth_page(n - 1));
                    }
                }
            });
            win_actions.add_action(&action_last);

            for n in 1..=9i32 {
                let name = format!("switch-tab-{n}");
                let action = gio::SimpleAction::new(&name, None);
                let tv = tab_view.downgrade();
                action.connect_activate(move |_, _| {
                    if let Some(tv) = tv.upgrade() {
                        let index = n - 1;
                        if index < tv.n_pages() {
                            tv.set_selected_page(&tv.nth_page(index));
                        }
                    }
                });
                win_actions.add_action(&action);
            }

            // Registered on the window's own action map (not inserted as a
            // separate group): GtkApplicationWindow exports that map on D-Bus
            // under `win.*`, which an inserted SimpleActionGroup never is.
            for name in win_actions.list_actions() {
                if let Some(action) = win_actions.lookup_action(&name) {
                    window.add_action(&action);
                }
            }

            window.install_cycle_observers();

            // Per-window stylesheet. Each window gets a unique CSS class
            // (e.g. `.tililix-w-1`) so its rules don't affect other windows
            // even though the provider is display-global.
            window.add_css_class(&self.chrome_css_class);
            let chrome_css = gtk4::CssProvider::new();
            gtk4::style_context_add_provider_for_display(
                &gdk4::Display::default().expect("display"),
                &chrome_css,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 1,
            );
            *self.chrome_css.borrow_mut() = Some(chrome_css);

            // `refresh_chrome` says whether blur is wanted.
            self.compositor_blur.follow(window.upcast_ref());

            // --- Create the initial tab (skipped for new_empty) ---
            if !super::SKIP_INITIAL_TAB.get() {
                window.create_tab(None);
            }
            // Painted now, not on the first focus change: a window that is
            // still waiting for its tab wears the default profile.
            window.refresh_chrome();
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

use crate::terminal_widget::{PaneKey, TerminalWidget};
use tililix_term::pacing::Route;

/// Disables libadwaita's tab-page drop target(s) on the tab *view* (the window
/// body), so a tab released over the body tears off into its own window instead
/// of snapping back.
///
/// `AdwTabBar` installs two `GtkDropTarget`s for `ADW_TYPE_TAB_PAGE`: one on the
/// tab strip (reordering, and accepting a tab dragged from another window) and
/// one on the `AdwTabView` itself. The second — the window body — re-attaches
/// any tab dropped over it and clears libadwaita's tear-off flag
/// (`view_drag_drop_cb` → `do_drag_drop`), so the only way to detach a tab is to
/// release it entirely off the window. Before the native tab bar, tabs carried
/// a private MIME the body never accepted, so dropping onto the body tore off;
/// neutering this target restores that.
///
/// With the body target inert, a tab dropped over the content finds nothing that
/// accepts it — page content is `can-target = FALSE` for the duration of a
/// transfer — so the drag cancels with `NO_TARGET`, which libadwaita turns into
/// a tear-off. Reordering and accepting a tab onto the strip run through the
/// tab-strip target, which is left alone.
///
/// The target is *disabled* (propagation phase set to `None`), never removed:
/// `gtk_widget_add_controller` hands the widget ownership, but `AdwTabBox` keeps
/// a bare pointer to it (`self->view_drop_target`). Removing it finalizes the
/// controller and dangles that pointer, which libadwaita later dereferences —
/// a segfault. Setting the phase to `None` stops event delivery while leaving
/// the controller attached and libadwaita's pointer valid.
///
/// Targets are matched by their `ADW_TYPE_TAB_PAGE` content format, since
/// libadwaita exposes no handle to them. If a future libadwaita stops installing
/// them, nothing matches and this is a logged no-op — the gesture degrades to
/// the still-usable release-outside tear-off rather than breaking.
fn disable_content_tab_drop_targets(tab_view: &adw::TabView) {
    let controllers = tab_view.observe_controllers();
    let tab_page_type = adw::TabPage::static_type();
    let mut disabled = 0u32;

    for i in 0..controllers.n_items() {
        let Some(controller) = controllers.item(i) else {
            continue;
        };
        let Ok(drop_target) = controller.downcast::<gtk4::DropTarget>() else {
            continue;
        };
        if drop_target
            .formats()
            .is_some_and(|f| f.contains_type(tab_page_type))
        {
            drop_target.set_propagation_phase(gtk4::PropagationPhase::None);
            disabled += 1;
        }
    }

    if disabled == 0 {
        log::warn!(
            "tab tear-off: no ADW_TYPE_TAB_PAGE drop target found on the tab view; \
             a tab dropped on the window body may snap back instead of tearing off"
        );
    } else {
        log::info!("tab tear-off: disabled {disabled} content-view tab drop target(s)");
    }
}

glib::wrapper! {
    /// The main Tililix application window.
    ///
    /// Hosts an [`adw::TabView`] for multi-tab support with a thumbnail
    /// overview accessible via the header bar or F12.
    pub struct Window(ObjectSubclass<imp::Window>)
        @extends adw::ApplicationWindow, gtk4::ApplicationWindow,
                 gtk4::Window, gtk4::Widget,
        @implements gio::ActionMap, gio::ActionGroup, gtk4::Accessible, gtk4::Buildable,
                    gtk4::ConstraintTarget, gtk4::Native, gtk4::Root, gtk4::ShortcutManager;
}

/// The header's main menu, with the shortcut hints of the moment. Built
/// here rather than by the `MenuButton` from a model, so its items can be
/// [`MenuRow`](crate::menu_row::MenuRow)s.
fn main_menu() -> gtk4::PopoverMenu {
    use crate::menu_row::menu_row;
    let menu = gio::Menu::new();
    let windows = gio::Menu::new();
    windows.append_item(&menu_row(
        // Translators: [menu-item] Header bar › Main menu. Opens a new tab in this window.
        &pgettext("main-menu", "New Tab"),
        "win.new-tab",
    ));
    windows.append_item(&menu_row(
        // Translators: [menu-item] Header bar › Main menu. Opens a new Tililix window.
        &pgettext("main-menu", "New Window"),
        "app.new-window",
    ));
    menu.append_section(None, &windows);
    let app = gio::Menu::new();
    app.append_item(&menu_row(
        // Translators: [menu-item] Header bar › Main menu. Opens the Preferences window.
        &pgettext("main-menu", "Preferences"),
        "app.preferences",
    ));
    app.append_item(&menu_row(
        // Translators: [menu-item] Header bar › Main menu. Opens the window listing
        // every keyboard shortcut.
        &pgettext("main-menu", "Keyboard Shortcuts"),
        "app.shortcuts",
    ));
    app.append_item(&menu_row(
        // Translators: [menu-item] Header bar › Main menu. Opens the About dialog.
        &pgettext("main-menu", "About Tililix"),
        "app.about",
    ));
    menu.append_section(None, &app);
    let popover = gtk4::PopoverMenu::from_model(Some(&menu));
    crate::menu_row::attach_rows(&popover, &menu);
    popover
}

/// The `AdwTabView` built-in shortcuts removed so the keybind table decides.
const TAB_VIEW_SHORTCUTS_OWNED_BY_KEYBINDS: adw::TabViewShortcuts =
    adw::TabViewShortcuts::CONTROL_TAB
        .union(adw::TabViewShortcuts::CONTROL_SHIFT_TAB)
        .union(adw::TabViewShortcuts::CONTROL_PAGE_UP)
        .union(adw::TabViewShortcuts::CONTROL_PAGE_DOWN)
        .union(adw::TabViewShortcuts::CONTROL_HOME)
        .union(adw::TabViewShortcuts::CONTROL_END)
        .union(adw::TabViewShortcuts::ALT_DIGITS);

/// The tab `pos` steps to in a bar of `len` tabs, wrapping at both ends.
fn wrapped_index(pos: i32, len: i32, forward: bool) -> i32 {
    if len < 2 {
        return pos;
    }
    if forward {
        (pos + 1) % len
    } else {
        (pos + len - 1) % len
    }
}

/// Selects the tab after (or before) the selected one in bar order, wrapping;
/// `AdwTabView::select_next_page` and `select_previous_page` stop at the ends.
fn select_wrapped(view: &adw::TabView, forward: bool) {
    let Some(page) = view.selected_page() else {
        return;
    };
    let target = wrapped_index(view.page_position(&page), view.n_pages(), forward);
    view.set_selected_page(&view.nth_page(target));
}

impl Window {
    /// Creates a new main window attached to the given application.
    pub fn new(app: &crate::application::Application) -> Self {
        Object::builder().property("application", app).build()
    }

    /// Creates a new window without an initial tab.
    ///
    /// Used by tab tear-off (`connect_create_window`) to avoid spawning
    /// and immediately killing a shell process.
    pub fn new_empty(app: &crate::application::Application) -> Self {
        SKIP_INITIAL_TAB.set(true);
        let window: Self = Object::builder().property("application", app).build();
        SKIP_INITIAL_TAB.set(false);
        window
    }

    /// Returns a reference to the window's tab view.
    pub fn tab_view(&self) -> &adw::TabView {
        &self.imp().tab_view
    }

    /// Closes one of this window's pages without running the `close-page`
    /// handler (a model-originated removal; the model already dropped it).
    ///
    /// The handler id is moved out of its cell for the duration of the call
    /// and put back afterwards, so no borrow is live while `close_page`
    /// re-enters GTK. The call is re-entrancy safe: a nested call (a
    /// `close_page` side effect that reaches this method again) finds the
    /// depth counter raised, closes its page under the outer call's block
    /// without taking the now-empty cell, and logs at debug — so the outer
    /// frame's put-back never overwrites a real id with `None`.
    pub(crate) fn close_page_silently(&self, page: &adw::TabPage) {
        let imp = self.imp();
        let view = imp.tab_view.clone();
        let depth = imp.close_page_depth.get();
        imp.close_page_depth.set(depth + 1);
        if depth > 0 {
            // The outer frame holds the id and the signal is already blocked
            // on `view`; blocking nothing here is exactly the right thing.
            log::debug!("close_page_silently: re-entered at depth {depth}; outer block covers it");
            view.close_page(page);
        } else {
            // The id is taken out of the cell (not borrowed across the call):
            // `close_page` re-enters GTK, and a handler that reaches this cell
            // again must not trip a live shared borrow.
            let handler = imp.close_page_handler.take();
            close_page_with_blocked(&view, handler.as_ref(), page);
            *imp.close_page_handler.borrow_mut() = handler;
        }
        imp.close_page_depth.set(depth);
    }

    /// Returns the window's tab bar, once the header has been built.
    pub(crate) fn tab_bar(&self) -> Option<adw::TabBar> {
        self.imp().tab_bar.borrow().clone()
    }

    /// The header's title, shown in place of the tab bar while a lone tab
    /// hides it.
    pub(crate) fn title_widget(&self) -> Option<adw::WindowTitle> {
        self.imp().title_widget.borrow().clone()
    }

    /// The current directory of the selected tab's focused pane, which a new
    /// tab or window opened from here starts in.
    pub(crate) fn focused_dir(&self) -> Option<std::path::PathBuf> {
        let tab = self.selected_tab()?;
        tab.terminal_for(tab.focused_pane())?.current_dir()
    }

    /// Returns the `Workspace` id this window renders, if it has been registered.
    pub(crate) fn window_id(&self) -> Option<tililix_core::WindowId> {
        self.imp().window_id.get()
    }

    /// Tags this window with the `Workspace` id it renders.
    pub(crate) fn set_window_id(&self, id: tililix_core::WindowId) {
        self.imp().window_id.set(Some(id));
    }

    /// The application this window belongs to and this window's model id,
    /// once both exist.
    fn app_and_id(&self) -> Option<(crate::application::Application, tililix_core::WindowId)> {
        let app = self
            .application()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())?;
        Some((app, self.window_id()?))
    }

    /// `win.cycle-tabs`: moves the cycle's candidate one tab back through the
    /// recently used tabs (`backwards`: one forward again), or selects one tab
    /// right with wrap when `cycle_tabs_by_recent_use` is off. The active tab
    /// changes only when the cycle is committed.
    ///
    /// The modifiers the capture observer saw held become the cycle's; with
    /// none (D-Bus, menu, a binding without modifiers) the step is a quick
    /// tap and commits at once, as does every step in a window of fewer than
    /// [`SWITCHER_MIN_TABS`] tabs. The switcher card shows on the cycle's second
    /// step, or [`SWITCHER_DELAY`] after the first. Must not read the keybind
    /// table: the terminal holds it while it runs this.
    pub(crate) fn cycle_tabs(&self, backwards: bool) {
        let Some((app, wid)) = self.app_and_id() else {
            return;
        };
        if !app.config().behavior.cycle_tabs_by_recent_use {
            select_wrapped(self.tab_view(), true);
            return;
        }
        // Consumed: a later activation without a key must not inherit it.
        let held = self
            .imp()
            .held_mods
            .replace(tililix_core::KeyModifiers::NONE);
        let was_cycling = self.imp().cycle_mods.get() != tililix_core::KeyModifiers::NONE;
        // Borrow dropped at the semicolon.
        let step = app.workspace().borrow_mut().cycle_recent(wid, backwards);
        if settled("cycle_recent", step).is_none() {
            return;
        }
        if !was_cycling {
            // As in Firefox, two tabs leave nothing to pick: every press
            // flips at once, like a quick tap, and no card shows.
            let tabs = app
                .workspace()
                .borrow()
                .window(wid)
                .map_or(0, |w| w.tabs.len());
            let few = tabs < SWITCHER_MIN_TABS;
            self.imp().cycle_mods.set(if few {
                tililix_core::KeyModifiers::NONE
            } else {
                held
            });
        }
        if self.imp().cycle_mods.get() == tililix_core::KeyModifiers::NONE {
            self.commit_recent_cycle();
        } else if was_cycling {
            self.refresh_switcher(true);
        } else {
            self.arm_switcher_timer();
        }
    }

    /// Ends the running recent-use cycle by selecting its candidate, which
    /// moves to the front of the history. A no-op when none runs.
    pub(crate) fn commit_recent_cycle(&self) {
        self.imp().cycle_mods.set(tililix_core::KeyModifiers::NONE);
        if let Some((app, wid)) = self.app_and_id() {
            // Borrow dropped at the semicolon, before `apply`.
            let summary = app.workspace().borrow_mut().commit_recent_cycle(wid);
            if let Some(summary) = settled("commit_recent_cycle", summary) {
                crate::reconcile::apply(&app, &summary);
            }
        }
        self.refresh_switcher(false);
    }

    /// Ends the running recent-use cycle leaving the tabs as they were. A
    /// no-op when none runs.
    pub(crate) fn cancel_recent_cycle(&self) {
        self.imp().cycle_mods.set(tililix_core::KeyModifiers::NONE);
        if let Some((app, wid)) = self.app_and_id() {
            // Borrow dropped at the semicolon.
            let result = app.workspace().borrow_mut().cancel_recent_cycle(wid);
            settled("cancel_recent_cycle", result);
        }
        self.refresh_switcher(false);
    }

    /// Follows the core ending this window's cycle by itself (a tab opened,
    /// closed or selected mid-cycle): forgets the cycle's modifiers, so Escape
    /// and Shift+Tab stop being taken and the next Tab starts afresh, and
    /// hides the card. A no-op while the core's cycle still runs.
    pub(crate) fn sync_cycle_with_core(&self) {
        let cycling = self.app_and_id().is_some_and(|(app, wid)| {
            app.workspace()
                .borrow()
                .window(wid)
                .is_some_and(|w| w.is_cycling())
        });
        if !cycling {
            self.imp().cycle_mods.set(tililix_core::KeyModifiers::NONE);
            self.refresh_switcher(false);
        }
    }

    /// Makes the switcher card match the core: hidden (and its delay dropped)
    /// when no cycle runs; otherwise listing the history with the candidate
    /// highlighted, shown at once when `show_now`, else only if already shown.
    fn refresh_switcher(&self, show_now: bool) {
        let imp = self.imp();
        let cycle = self.app_and_id().and_then(|(app, wid)| {
            let ws = app.workspace();
            let ws = ws.borrow();
            let w = ws.window(wid)?;
            let candidate = w.cycle_candidate()?;
            let candidate = w.recent().iter().position(|&t| t == candidate)?;
            Some((app.clone(), w.recent().to_vec(), candidate))
        });
        let Some((app, recent, candidate)) = cycle else {
            self.drop_switcher_timer();
            imp.switcher.set_shown(false);
            return;
        };
        if show_now {
            self.drop_switcher_timer();
        } else if !imp.switcher.is_shown() {
            return;
        }
        let rows: Vec<crate::switcher_card::Row> = recent
            .iter()
            .map(|&tid| {
                let page = app
                    .tab_widget(tid)
                    .and_then(|tab| page_of_view(self.tab_view(), tab.upcast_ref()));
                crate::switcher_card::Row {
                    title: page
                        .as_ref()
                        .map(|p| p.title().to_string())
                        .unwrap_or_default(),
                    icon: page.and_then(|p| p.indicator_icon()),
                }
            })
            .collect();
        imp.switcher.set_rows(&rows, candidate);
        imp.switcher.set_shown(true);
    }

    /// Starts the delay after which the card shows even if the cycle makes
    /// no second step.
    fn arm_switcher_timer(&self) {
        self.drop_switcher_timer();
        let w = self.downgrade();
        let id = glib::timeout_add_local_once(SWITCHER_DELAY, move || {
            if let Some(window) = w.upgrade() {
                // Fired: the source is gone already, so it must not be removed.
                window.imp().switcher_timer.borrow_mut().take();
                window.refresh_switcher(true);
            }
        });
        *self.imp().switcher_timer.borrow_mut() = Some(id);
    }

    /// Cancels the delay before the card first shows, if it is pending.
    fn drop_switcher_timer(&self) {
        // Taken in a statement of its own: `remove` must not run under the borrow.
        let pending = self.imp().switcher_timer.borrow_mut().take();
        if let Some(id) = pending {
            id.remove();
        }
    }

    /// Records the modifiers held at a key press and tells the capture
    /// controller what to do with the event while a cycle runs: Escape
    /// cancels and is taken, `win.prev-tab` steps the candidate back and is
    /// taken, any other key cancels and goes on to do its normal job.
    /// `bound_action` is what the live keybind table binds the press to.
    pub(crate) fn observe_key_press(
        &self,
        keyval: gdk4::Key,
        state: gdk4::ModifierType,
        bound_action: Option<&str>,
    ) -> glib::Propagation {
        use crate::cycle_keys::PressEffect;
        self.imp()
            .held_mods
            .set(crate::cycle_keys::held_cycle_mods(state));
        if self.imp().cycle_mods.get() == tililix_core::KeyModifiers::NONE {
            return glib::Propagation::Proceed;
        }
        let effect = crate::cycle_keys::press_effect(keyval, bound_action);
        match effect {
            PressEffect::Keep | PressEffect::Step => glib::Propagation::Proceed,
            PressEffect::StepForward | PressEffect::StepBack => {
                self.cycle_tabs(effect == PressEffect::StepBack);
                self.taken_while_cycling()
            }
            PressEffect::First | PressEffect::Last => {
                let last = effect == PressEffect::Last;
                self.pick_candidate(|len| if last { len - 1 } else { 0 });
                self.taken_while_cycling()
            }
            PressEffect::Commit => {
                self.commit_recent_cycle();
                glib::Propagation::Stop
            }
            PressEffect::Cancel => {
                self.cancel_recent_cycle();
                glib::Propagation::Stop
            }
            PressEffect::Abandon => {
                self.cancel_recent_cycle();
                glib::Propagation::Proceed
            }
        }
    }

    /// Stop while a cycle really runs; a refused step lets the key go on to
    /// its action.
    fn taken_while_cycling(&self) -> glib::Propagation {
        if self.imp().cycle_mods.get() == tililix_core::KeyModifiers::NONE {
            glib::Propagation::Proceed
        } else {
            glib::Propagation::Stop
        }
    }

    /// Puts the running cycle's candidate on the row `index_in` picks from
    /// the history's length, without redrawing the card. Whether it moved.
    fn set_candidate_row(&self, index_in: impl FnOnce(usize) -> usize) -> bool {
        let Some((app, wid)) = self.app_and_id() else {
            return false;
        };
        let len = app
            .workspace()
            .borrow()
            .window(wid)
            .map_or(0, |w| w.recent().len());
        if len == 0 {
            return false;
        }
        // Borrow dropped at the semicolon.
        let result = app
            .workspace()
            .borrow_mut()
            .set_recent_candidate(wid, index_in(len));
        settled("set_recent_candidate", result).is_some()
    }

    /// Moves the candidate (see [`Self::set_candidate_row`]) and redraws the
    /// card.
    fn pick_candidate(&self, index_in: impl FnOnce(usize) -> usize) {
        if self.set_candidate_row(index_in) {
            self.refresh_switcher(true);
        }
    }

    /// A click on the card's row `index`: that tab is selected at once, while
    /// the modifiers are still held. The rows are not rebuilt first: the
    /// click is still being delivered to one of them.
    fn commit_recent_cycle_at(&self, index: usize) {
        if self.set_candidate_row(|_| index) {
            self.commit_recent_cycle();
        }
    }

    /// Commits the running cycle when `keyval` is the release of one of the
    /// modifiers it was started with.
    pub(crate) fn observe_key_release(&self, keyval: gdk4::Key) {
        if crate::cycle_keys::releases_cycle_modifier(keyval, self.imp().cycle_mods.get()) {
            self.commit_recent_cycle();
        }
    }

    /// Whether the focus is in a terminal or the find card, which run bound
    /// shortcuts themselves.
    fn focus_dispatches_keys(&self) -> bool {
        let mut widget = gtk4::prelude::GtkWindowExt::focus(self);
        while let Some(w) = widget {
            if w.is::<TerminalWidget>() || w.has_css_class("find-card") {
                return true;
            }
            widget = w.parent();
        }
        false
    }

    /// Installs the observers that end a recent-use cycle: one capture-phase
    /// key controller (it sees every press and release before the focused
    /// terminal, and takes Escape and `win.prev-tab` presses during a cycle)
    /// and the loss of window focus.
    fn install_cycle_observers(&self) {
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let w = self.downgrade();
        keys.connect_key_pressed(move |_, keyval, _, state| {
            if let Some(window) = w.upgrade() {
                // The guard is dropped before the observer runs.
                let bound = {
                    let guard = crate::keybinds::keybinds();
                    crate::keybinds::lookup_layout_aware(
                        crate::keybinds::key_combo_from_gdk(keyval, state),
                        Vec::new,
                        |combo| guard.lookup(combo).map(|b| b.action.clone()),
                    )
                };
                if window.observe_key_press(keyval, state, bound.as_deref())
                    == glib::Propagation::Stop
                {
                    return glib::Propagation::Stop;
                }
                // Focus outside the terminal and the find card (a tab, a
                // button) reaches no key handler that runs the shortcut.
                if bound
                    .as_deref()
                    .is_some_and(crate::cycle_keys::is_tab_switch_action)
                    && !window.focus_dispatches_keys()
                {
                    if let Some(action) = bound {
                        let _ = gtk4::prelude::WidgetExt::activate_action(&window, &action, None);
                    }
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        let w = self.downgrade();
        keys.connect_key_released(move |_, keyval, _, _| {
            if let Some(window) = w.upgrade() {
                window.observe_key_release(keyval);
            }
        });
        self.add_controller(keys);

        // A dialog taking the focus counts: its Ctrl release never arrives here.
        self.connect_is_active_notify(|window| {
            if !window.is_active() {
                window.imp().held_mods.set(tililix_core::KeyModifiers::NONE);
                window.cancel_recent_cycle();
            }
        });
    }

    /// Creates a tab with `profile_name` (`None` follows the default
    /// profile, even after it changes), then — when `context` is `Some`
    /// — tags the **tab** with `set_tab_context`. Both summaries are
    /// merged and applied once.
    ///
    /// The scope rule: a new tab *is* a new tab, so a context picked while
    /// creating one colours the tab (its badge and title mark). Only a
    /// split, which adds a pane to an existing tab, colours at pane scope
    /// — see `TabWidget::split_focused_with`.
    pub(crate) fn create_tab_with(
        &self,
        profile_name: Option<&str>,
        context: Option<tililix_core::context::ContextTag>,
    ) {
        let Some(wid) = self.window_id() else {
            return;
        };
        let Some(app) = self
            .application()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        let index = self.imp().tab_view.n_pages() as usize;
        let dir = self.focused_dir();
        let parts = {
            let ws = app.workspace();
            let mut ws = ws.borrow_mut();
            let Ok(created) = ws.new_tab_in_window(wid, index, profile_name.map(String::from))
            else {
                log::warn!("create_tab_with: unknown window {wid:?}");
                return;
            };
            let mut parts = vec![created.clone()];
            let target = created.created_tabs.first().copied();
            if let (Some(tag), Some(tid)) = (context, target) {
                match ws.set_tab_context(tid, Some(tag)) {
                    Ok(ctx) => parts.push(ctx),
                    Err(e) => log::warn!("create_tab_with: context refused: {e}"),
                }
            }
            parts
        };
        if let Some(created) = parts.first() {
            app.stash_dir_for_new_tab(created, dir);
        }
        let merged = crate::reconcile::merge_summaries(&parts);
        crate::reconcile::apply(&app, &merged);
    }

    /// Opens the creation picker anchored to `anchor`, its dots harmonized
    /// against the selected tab's focused pane (or the global colours).
    ///
    /// `indicated_profile` is the profile creation would resolve to without a
    /// choice — the caller passes the focused pane's inherited profile for a
    /// split, and `None` for a new tab, which falls back to the global
    /// default. That row is the one the picker checks.
    pub(crate) fn show_creation_picker(
        &self,
        anchor: &gtk4::Button,
        indicated_profile: Option<String>,
        on_choice: impl Fn(String, Option<tililix_core::context::ContextTag>) + 'static,
    ) {
        let Some(app) = self
            .application()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        let config = app.config();
        let themes = app.themes();
        let dots_profile = self
            .selected_tab()
            .and_then(|s| s.terminal_for(s.focused_pane()))
            .and_then(|t| t.scheme_color_profile())
            .unwrap_or_else(|| {
                let (profile, _) =
                    tililix_core::resolve_profile(None, &config.default_profile, &config.profiles);
                let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme(
                    &profile.color_scheme,
                    &themes,
                );
                tililix_core::context::SchemeColorProfile::from_scheme(scheme)
            });
        let indicated = indicated_profile.unwrap_or_else(|| config.default_profile.clone());
        crate::profile_picker::build_creation_picker(
            &config,
            &themes,
            &indicated,
            anchor,
            dots_profile,
            on_choice,
        )
        .popup();
    }

    /// Creates a new tab, routing through the workspace model when possible.
    ///
    /// Creates a new tab via the [`tililix_core::Workspace`] model.
    ///
    /// Runs `new_tab_in_window` and applies the returned summary: the
    /// reconcile appends the tab, builds its single-pane layout (a fresh
    /// shell), and queues its selection to idle. Returns the new
    /// [`adw::TabPage`], resolved from the created tab's widget.
    ///
    /// When `profile_name` is `Some`, the initial pane uses the named profile
    /// instead of the global default.
    pub fn create_tab(&self, profile_name: Option<&str>) -> adw::TabPage {
        let wid = self
            .window_id()
            .expect("every window is registered with the Workspace");
        let app = self
            .application()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
            .expect("a live window belongs to a Tililix application");
        let index = self.imp().tab_view.n_pages() as usize;
        let dir = self.focused_dir();
        // The borrow is dropped at the semicolon, before `apply` re-enters GTK.
        let summary = app
            .workspace()
            .borrow_mut()
            .new_tab_in_window(wid, index, profile_name.map(String::from))
            .expect("new_tab_in_window refuses only an unknown window");
        let tid = summary
            .created_tabs
            .first()
            .copied()
            .expect("new_tab_in_window creates exactly one tab");
        app.stash_dir_for_new_tab(&summary, dir);
        crate::reconcile::apply(&app, &summary);
        let tab = app
            .tab_widget(tid)
            .expect("the reconcile registered the new tab");
        page_of_view(&self.imp().tab_view, tab.upcast_ref::<gtk4::Widget>())
            .expect("the reconcile appended the new tab's page")
    }

    /// Keeps a tab page's title tracking its own tab's focused OSC title, for
    /// the life of that tab and regardless of which tab is selected.
    ///
    /// The window's single `title_signal` only follows the *selected* page, so a
    /// background tab created in a burst would never catch its shell's
    /// late-arriving OSC title and would stay stranded on its `Tab {n}`
    /// fallback. This per-tab handler — connected once when the tab is built,
    /// freed with the tab — gives every tab a listener that survives
    /// deselection. It seeds from any title the tab already has (an adopted
    /// pane arrives with one; a freshly spawned shell has none yet).
    fn bind_page_title(&self, page: &adw::TabPage, tab: &crate::tab::TabWidget) {
        // Translators: [default-title] Tab bar › Tab. Title of a tab whose program set none. {n}: the tab's position, e.g. `3`. Max 30 chars.
        let fallback = gettext_f("Tab {n}", &[("n", &tab.tab_number())]);
        let page_weak = page.downgrade();
        let fallback_for_handler = fallback.clone();
        tab.connect_local("focused-title-changed", false, move |values| {
            let title = values[1].get::<String>().unwrap_or_default();
            if let Some(page) = page_weak.upgrade() {
                page.set_title(if title.is_empty() {
                    fallback_for_handler.as_str()
                } else {
                    title.as_str()
                });
            }
            None
        });

        let title = tab.focused_title();
        if !title.is_empty() {
            page.set_title(&title);
        }
    }

    /// Wires the **model's active** tab's `focused-title-changed` signal
    /// to its page title, the header subtitle and the window's own title
    /// (what Alt+Tab and window switchers show, see [`window_title_for`]).
    ///
    /// Disconnects from the previously wired tab, connects to `tab`,
    /// and immediately sets the current title on all three.
    ///
    /// The old handler is taken out in a statement of its own. An `if let`
    /// would keep the `RefMut` alive across `disconnect`, and this now sits on
    /// the pane-transfer path, where that GObject call runs deep inside a
    /// chain of glib callbacks that abort instead of unwinding on panic.
    pub(crate) fn wire_active_tab_title(&self, tab: &crate::tab::TabWidget) {
        let imp = self.imp();

        // Disconnect old handler.
        let old_title_signal = imp.title_signal.borrow_mut().take();
        if let Some((old_obj, old_id)) = old_title_signal {
            old_obj.disconnect(old_id);
        }

        let Some(page) = page_of_view(&imp.tab_view, tab.upcast_ref::<gtk4::Widget>()) else {
            return; // the page is still in flight; the next restrip re-wires it
        };
        let tab = tab.clone();

        // Translators: [default-title] Tab bar › Tab. Title of a tab whose program set none. {n}: the tab's position, e.g. `3`. Max 30 chars.
        let fallback = gettext_f("Tab {n}", &[("n", &tab.tab_number())]);

        // Connect to focused-title-changed → update tab page title + the
        // single-tab header title.
        let page_weak = page.downgrade();
        let fallback_clone = fallback.clone();
        let title_weak = imp.title_widget.borrow().as_ref().map(|w| w.downgrade());
        let window_weak = self.downgrade();
        let handler_id = tab.connect_local("focused-title-changed", false, move |values| {
            let title = values[1].get::<String>().unwrap_or_default();
            if let Some(page) = page_weak.upgrade() {
                if title.is_empty() {
                    page.set_title(&fallback_clone);
                } else {
                    page.set_title(&title);
                }
            }
            if let Some(Some(tw)) = title_weak.as_ref().map(|w| w.upgrade()) {
                tw.set_subtitle(&title);
            }
            if let Some(window) = window_weak.upgrade() {
                window.set_title(Some(&window_title_for(&title)));
            }
            None
        });

        let obj: glib::Object = tab.clone().upcast();
        *imp.title_signal.borrow_mut() = Some((obj, handler_id));

        // Immediately set the current title.
        let title = tab.focused_title();
        if title.is_empty() {
            page.set_title(&fallback);
        } else {
            page.set_title(&title);
        }
        let title_widget = imp.title_widget.borrow().clone();
        if let Some(tw) = title_widget {
            tw.set_subtitle(&title);
        }
        self.set_title(Some(&window_title_for(&title)));
    }

    /// The `restrip` active-tab hook: from the model's `active`,
    /// re-wires the title signal, paints the single-tab title mark from
    /// `active.context` (harmonized against its first leaf's scheme),
    /// refreshes the window chrome, and queues the gated focus grab.
    pub(crate) fn refresh_active_tab(&self, app: &crate::application::Application) {
        let Some(wid) = self.window_id() else {
            return;
        };
        let active = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.window(wid)
                .and_then(|w| ws.tab(w.active).map(|s| (s.id, s.layout.focused())))
        };
        let Some((tid, focused)) = active else {
            return;
        };
        let Some(tab) = app.tab_widget(tid) else {
            return;
        };
        self.wire_active_tab_title(&tab);
        self.refresh_title_mark(app);
        self.refresh_chrome();
        crate::reconcile::queue_focus_grab(app, tid, focused);
    }

    /// Repaints the single-tab title mark from the model: the active
    /// tab's colored panes, each color weighted by its share of them and
    /// harmonized against the first leaf's scheme, or hidden when no pane
    /// is colored. Part of the active-tab hook, and run on its own by the
    /// `recontext` and `reprofile` steps —
    /// the mark is window-owned, so a tab-context write that touches no
    /// tab strip would otherwise leave it stale.
    pub(crate) fn refresh_title_mark(&self, app: &crate::application::Application) {
        let Some(wid) = self.window_id() else {
            return;
        };
        let (tid, distribution, first_leaf) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            let Some(w) = ws.window(wid) else { return };
            let Some(s) = ws.tab(w.active) else {
                return;
            };
            (
                s.id,
                s.color_distribution(),
                s.layout.leaves().first().copied(),
            )
        };
        let Some(tab) = app.tab_widget(tid) else {
            return;
        };
        let profile = first_leaf
            .and_then(|id| tab.terminal_for(id))
            .and_then(|tw| tw.scheme_color_profile());
        let resolved: Vec<((u8, u8, u8), f64)> = match profile {
            Some(profile) => distribution
                .iter()
                .map(|(spec, frac)| (profile.resolve_context_color(spec), *frac))
                .collect(),
            None => Vec::new(),
        };
        self.set_title_mark(&resolved);
    }

    /// Closes the window once its last tab has left.
    ///
    /// Guarded on `is-transferring-page`, which is not paranoia: libadwaita
    /// detaches a page from its view for the *entire* duration of a native
    /// tab drag, so a window showing a single tab reports zero pages the
    /// moment its tab is picked up. Closing on the page count alone would
    /// destroy the window — and the page in flight — as the drag began.
    ///
    /// A window created empty to receive a torn-off tab is covered too:
    /// `adw_tab_view_create_window` copies the in-progress transfer count
    /// into the new view, so it reads as transferring until the page lands.
    pub(crate) fn close_if_empty(&self) {
        let view = &self.imp().tab_view;
        if view.n_pages() != 0 || view.is_transferring_page() {
            return;
        }

        // Deferred, and re-checked: this runs inside a TabView signal
        // emission, and closing now would tear down the very view being
        // emitted from. The delay also lets a page still in flight arrive.
        let weak = self.downgrade();
        glib::idle_add_local_once(move || {
            let Some(window) = weak.upgrade() else {
                return;
            };
            let view = &window.imp().tab_view;
            if view.n_pages() == 0 && !view.is_transferring_page() {
                log::info!("window has no tabs left, closing");
                // Drop the window from the registry so it does not pin a
                // destroyed widget; the model side (if the window is registered)
                // is already handled by whichever op emptied it.
                if let Some(wid) = window.window_id() {
                    if let Some(app) = window
                        .application()
                        .and_then(|a| a.downcast::<crate::application::Application>().ok())
                    {
                        app.unregister_window(wid);
                    }
                }
                window.close();
            }
        });
    }

    /// Returns true if any page holds a tab with at least one live pane.
    ///
    /// Reads each tab's terminal registry, not `pane_count()`: the model
    /// always has a root node, so `pane_count()` reports 1 even for a tab
    /// whose last pane has been detached.
    pub(crate) fn has_live_tab(&self) -> bool {
        let view = &self.imp().tab_view;
        (0..view.n_pages()).any(|i| {
            view.nth_page(i)
                .child()
                .downcast_ref::<crate::tab::TabWidget>()
                .is_some_and(|s| s.has_live_panes())
        })
    }

    /// The view a tab dragged out of this window must land in: the
    /// `create-window` answer.
    ///
    /// A tear-off the model would refuse returns this window's own view, so
    /// libadwaita puts the page back where it came from (where the model
    /// still lists it) and no unmodelled window is ever built. NULL would
    /// cancel too, but libadwaita logs a critical for it. Anything else gets
    /// a fresh window, settled on the next idle by `settle_torn_off`: an
    /// accepted tear-off, or a husk — a tab whose drop a pane elsewhere
    /// consumed, which libadwaita re-homes regardless.
    fn tear_off_view(&self) -> adw::TabView {
        let source_view = self.imp().tab_view.clone();
        let Some(app) = self
            .application()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            log::error!("tab tear-off: the window has no application; keeping the tab");
            return source_view;
        };
        let dragged = self
            .imp()
            .dragged_page
            .take()
            .and_then(|(page, position)| page.upgrade().map(|page| (page, position)));
        if let Some((page, position)) = dragged {
            if let Some(reason) = tear_off_refusal(&app, &page) {
                log::debug!("tab tear-off refused ({reason}); the tab stays in its window");
                restore_position_soon(&source_view, &page, position);
                return source_view;
            }
        }
        let new_window = Self::new_empty(&app);
        let w = new_window.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(window) = w.upgrade() {
                window.settle_torn_off(&app);
            }
        });
        new_window.tab_view().clone()
    }

    /// Settles a window `tear_off_view` built, once libadwaita has moved the
    /// dragged page into it: records an accepted tear-off in the model and
    /// registers the window, or disposes a husk.
    fn settle_torn_off(&self, app: &crate::application::Application) {
        if !self.has_live_tab() {
            // destroy(), not close(): gtk_window_close() returns early for an
            // unrealized window, so an unpresented husk would survive on the
            // application's window list and keep the process alive.
            //
            // present() first — interim guard for GTK #8098: destroying a
            // *never-realized* GtkApplicationWindow on Wayland NULL-derefs
            // inside gdk_wayland_toplevel_remove_from_session (unguarded in
            // GTK 4.22.x; fixed upstream by !9643/!10101). present() realizes
            // the window synchronously, so its GdkSurface is non-NULL by the
            // time destroy() runs; destroying it in this same main-loop
            // iteration commits no frame, so the husk never flashes on screen.
            // The dnd close_page idle re-resolves the source page, so it skips
            // this now-destroyed view. When the model refactor removes the husk
            // path, this present()/destroy() dance goes with it.
            log::info!("discarding the husk window of an emptied tab");
            self.present();
            self.destroy();
            return;
        }
        let tid = self.selected_tab().and_then(|tab| tab.tab_id());
        // `tear_off_view` already refused every tear-off the model would, so
        // only a change between the drag's drop and this idle lands below.
        let result = match tid {
            None => Err("the tab has no model id".to_string()),
            Some(_) if app.is_applying() => Err("a reconcile is in flight".to_string()),
            // Borrow dropped at the semicolon, before `apply_tear_off`
            // re-enters GTK.
            Some(tid) => app
                .workspace()
                .borrow_mut()
                .tear_off_tab_to_new_window(tid)
                .map_err(|e| e.to_string()),
        };
        debug_assert!(result.is_ok(), "tab tear-off refused after acceptance");
        match result {
            Ok(summary) if crate::reconcile::apply_tear_off(app, &summary, self) => {
                self.present();
            }
            Ok(_) => self.rehome_torn_off(app, tid),
            Err(e) => {
                log::error!("tab tear-off: the model refused ({e}) after the drop");
                self.rehome_torn_off(app, tid);
            }
        }
    }

    /// Puts a torn-off tab the model did not record into this window back
    /// where the model says it lives, so no live tab sits in an unregistered
    /// window.
    ///
    /// If the model's owner is another registered window, the page moves
    /// there and this window is destroyed. If the owner has no widget yet
    /// (the model moved the tab but named no window), this window is
    /// registered under it. A tab the model does not know at all was never
    /// modelled: closing it would kill its shells, so the window is presented
    /// unregistered.
    fn rehome_torn_off(
        &self,
        app: &crate::application::Application,
        tid: Option<tililix_core::TabId>,
    ) {
        let owner = tid.and_then(|tid| {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.windows().iter().find_map(|w| {
                let index = w.tabs.iter().position(|t| *t == tid)?;
                Some((w.id, index))
            })
        });
        let Some((wid, index)) = owner else {
            log::error!("tab tear-off: the tab is not in the model; presenting it unregistered");
            self.present();
            return;
        };
        match app.window_widget(wid) {
            Some(home) if home != *self => {
                if let Some(page) = self.imp().tab_view.selected_page() {
                    let at = (index as i32).min(home.tab_view().n_pages());
                    self.imp()
                        .tab_view
                        .transfer_page(&page, home.tab_view(), at);
                }
                log::error!("tab tear-off: returned the tab to its model window");
                // Realized before destroy(), as for a husk (GTK #8098).
                self.present();
                self.destroy();
            }
            Some(_) => self.present(),
            None => {
                log::error!("tab tear-off: registering the window under the tab's model window");
                self.set_window_id(wid);
                app.register_window(wid, self);
                self.refresh_active_tab(app);
                self.present();
            }
        }
    }

    /// Shows the window title only while the tab bar is hidden.
    ///
    /// With one tab, tabs add no value, so a centered window title takes
    /// the header instead — matching the standard single-tab header. Which of
    /// the two applies is decided from the actual tab count plus transfer
    /// state: the bar takes the header for 2+ tabs and, crucially, for the
    /// duration of a tab transfer, so a single-tab window can still be
    /// dropped onto. The title simply yields whenever the bar takes the header.
    /// Computing this from the count + transfer state rather than the autohide
    /// reveal flag is deliberate — the flag can stay stuck "revealed" after a
    /// native cross-window transfer and strand a lone tab as an undraggable tab.
    /// Keeps the tab bar and title widget mutually exclusive.
    ///
    /// Triggered solely by `tabs-revealed` — the bar's own visual state.
    /// The decision is a pure [`tililix_core::HeaderMode`] derivation:
    /// `autohide` reveals the bar for 2+ tabs or an active transfer; we
    /// just flip the title in lockstep.
    pub(crate) fn update_header_content(&self) {
        let imp = self.imp();
        let Some(tab_bar) = imp.tab_bar.borrow().clone() else {
            return;
        };
        let mode = tililix_core::HeaderMode::from_tabs_revealed(tab_bar.is_tabs_revealed());
        tab_bar.set_hexpand(mode.tab_bar_expands());
        if let Some(title_box) = imp.title_box.borrow().clone() {
            title_box.set_visible(mode.title_visible());
        }
    }

    /// Shows the single-tab context mark in `rgb`, or hides it for `None`.
    pub(crate) fn set_title_mark(&self, colors: &[((u8, u8, u8), f64)]) {
        let imp = self.imp();
        let mark = imp.title_mark.borrow().clone();
        let Some(mark) = mark else {
            return;
        };
        if colors.is_empty() {
            mark.set_visible(false);
        } else {
            *imp.title_mark_colors.borrow_mut() = colors.to_vec();
            mark.set_visible(true);
            mark.queue_draw();
        }
    }

    /// Rebuilds this window's stylesheet from its active tab's focused pane.
    ///
    /// The single entry point for a window's scheme-derived colours (header
    /// gradient and foreground, tab label zones, popover palette). It reads
    /// the selected page itself rather than taking colours from a caller, so
    /// it is idempotent and order-independent: any tab — even a background
    /// one — may ask for a refresh, and the result is still this window's
    /// active tab. A window with no tab wears the default profile.
    pub(crate) fn refresh_chrome(&self) {
        let app = self
            .application()
            .and_downcast::<crate::application::Application>()
            .or_else(|| {
                gio::Application::default().and_downcast::<crate::application::Application>()
            });
        let config = app.as_ref().map(|app| app.config()).unwrap_or_default();
        let themes = app.as_ref().map(|app| app.themes()).unwrap_or_default();
        let chrome = self
            .imp()
            .tab_view
            .selected_page()
            .and_then(|page| page.child().downcast::<crate::tab::TabWidget>().ok())
            .map(|tab| tab.window_chrome(&config, &themes))
            .unwrap_or_else(|| {
                crate::application::WindowChrome::from_default_profile(&config, &themes)
            });

        let appearance = &config.appearance;
        self.apply_chrome(
            &chrome,
            crate::application::effective_background_opacity(appearance.background_opacity),
            appearance.background_blur,
        );
    }

    /// Loads `chrome` into this window's stylesheet, skipping the restyle
    /// when the text is unchanged, and turns the compositor blur on or off
    /// for `opacity` and `blur`.
    ///
    /// Only `refresh_chrome` should call this outside tests: anything else
    /// would paint colours that are not this window's active pane's.
    pub(crate) fn apply_chrome(
        &self,
        chrome: &crate::application::WindowChrome,
        opacity: f64,
        blur: bool,
    ) {
        let imp = self.imp();
        imp.compositor_blur.set(self.upcast_ref(), blur, opacity);
        *imp.chrome_scheme.borrow_mut() = Some(chrome.scheme.clone());
        imp.chrome_accent.set(chrome.accent);
        let css = crate::application::build_window_css(chrome, opacity, &imp.chrome_css_class);
        if *imp.chrome_css_text.borrow() == css {
            return;
        }
        if let Some(ref provider) = *imp.chrome_css.borrow() {
            provider.load_from_string(&css);
        }
        *imp.chrome_css_text.borrow_mut() = css;
        *imp.gradient_stops.borrow_mut() = chrome.stops.clone();
        self.queue_tab_foreground_refresh();
    }

    /// The stylesheet text this window currently wears.
    #[cfg(test)]
    pub(crate) fn chrome_css_text(&self) -> String {
        self.imp().chrome_css_text.borrow().clone()
    }

    /// The scheme this window's stylesheet was last built from: its active
    /// tab's focused pane's. `None` before the first `refresh_chrome`.
    pub(crate) fn chrome_scheme(&self) -> Option<tililix_core::ColorScheme> {
        self.imp().chrome_scheme.borrow().clone()
    }

    /// The accent this window's stylesheet gives libadwaita; `None` under the
    /// System setting.
    pub(crate) fn chrome_accent(&self) -> Option<tililix_core::accent::Accent> {
        self.imp().chrome_accent.get()
    }

    /// Recolours every tab label from the gradient underneath it, over the next
    /// few frames.
    ///
    /// The answer depends on where each tab ends up, and everything that
    /// invalidates it — a new gradient, a tab added, removed or reordered, a
    /// resize — lands *before* GTK re-allocates the strip. An idle is not late
    /// enough: it runs on stale positions, and with several narrow tabs that is
    /// a whole tab's width of error, enough to give a tab the colour of its
    /// neighbour's patch of gradient and leave it unreadable.
    ///
    /// So this samples on the frame clock instead, for a bounded handful of
    /// frames, which spans the relayout without leaving a callback running for
    /// the life of the window. Re-arming while armed is a no-op, so a burst of
    /// triggers costs one pass.
    pub(crate) fn queue_tab_foreground_refresh(&self) {
        // Three frames: the one that carries the relayout, plus a margin for
        // the reallocation libadwaita's own tab animations schedule after it.
        self.queue_tab_foreground_refresh_for(3);
    }

    /// As [`Self::queue_tab_foreground_refresh`], but resampling for `frames`
    /// frames — for movement that outlasts a relayout, such as a kinetic scroll
    /// still decelerating after the finger has left the touchpad.
    pub(crate) fn queue_tab_foreground_refresh_for(&self, frames: u16) {
        if self.imp().tab_fg_armed.replace(true) {
            return;
        }
        let remaining = Cell::new(frames);
        self.add_tick_callback(move |window, _clock| {
            window.refresh_tab_foregrounds();
            let left = remaining.get().saturating_sub(1);
            remaining.set(left);
            if left == 0 {
                window.imp().tab_fg_armed.set(false);
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    /// Gives each tab the light or dark label colour that reads against the
    /// slice of gradient it sits on.
    ///
    /// The three-zone split the rest of the header uses is too coarse here: the
    /// tab strip is one zone, so a gradient running light-to-dark across it left
    /// the tabs at one end unreadable. Each tab is sampled at its own centre
    /// instead. With no gradient stored (a single pane, flat header) the classes
    /// are removed and the tabs fall back to the header foreground.
    pub(crate) fn refresh_tab_foregrounds(&self) {
        let imp = self.imp();
        let Some(tab_bar) = imp.tab_bar.borrow().clone() else {
            return;
        };
        let stops = imp.gradient_stops.borrow().clone();
        let width = self.width() as f64;
        crate::tab_bar::apply_tab_foregrounds(&tab_bar, |tab| {
            if stops.is_empty() || width <= 0.0 {
                return None;
            }
            let bounds = tab.compute_bounds(self)?;
            let centre = (bounds.x() + bounds.width() / 2.0) as f64;
            let (r, g, b) = crate::application::sample_stops(&stops, centre / width * 100.0);
            Some(tililix_core::color::is_dark_background(r, g, b))
        });
        // The progress pie is outlined in the label colour just chosen.
        for tab in crate::tab_bar::find_adw_tabs(tab_bar.upcast_ref()) {
            let shown = tab
                .find_property("page")
                .and_then(|_| tab.property::<Option<adw::TabPage>>("page"))
                .and_then(|page| page.child().downcast::<crate::tab::TabWidget>().ok());
            if let Some(shown) = shown {
                shown.refresh_notify_outline();
            }
        }
    }

    /// The label colour of the tab showing `page` in this window's tab bar.
    pub(crate) fn tab_foreground(&self, page: &adw::TabPage) -> Option<(u8, u8, u8)> {
        let tab_bar = self.imp().tab_bar.borrow().clone()?;
        crate::tab_bar::adw_tab_of(&tab_bar, page).map(|tab| crate::tab_bar::tab_foreground(&tab))
    }

    /// Arms or disarms this window's tab drop surface.
    ///
    /// Hidden and inert at rest: it cannot swallow pane drags, clicks or
    /// scrolling, and GTK does not rasterise a window-sized cairo node under
    /// every redraw.
    pub(crate) fn set_drop_surface_active(&self, active: bool) {
        if let Some(ref surface) = *self.imp().drop_surface.borrow() {
            surface.set_can_target(active);
            surface.set_visible(active);
            if !active {
                if let Some(ref state) = *self.imp().drop_surface_state.borrow() {
                    state.active.set(false);
                }
                surface.queue_draw();
            }
        }
    }

    /// Flashes the whole window bar in `accent` for the visual bell, under
    /// the bar's title, tabs and buttons: the bell of a lone pane, which has
    /// no header of its own.
    pub(crate) fn flash_bar(&self, accent: (u8, u8, u8)) {
        self.imp().bar_flash.show(accent, None);
    }

    /// The window bar's bell flash, for display tests.
    #[cfg(test)]
    pub(crate) fn bar_flash(&self) -> &crate::pane_status::BellFlash {
        &self.imp().bar_flash
    }

    /// Returns the tab shown by the selected page, if any.
    pub(crate) fn selected_tab(&self) -> Option<crate::tab::TabWidget> {
        self.imp()
            .tab_view
            .selected_page()?
            .child()
            .downcast::<crate::tab::TabWidget>()
            .ok()
    }

    /// Shows a toast over this window's content, the overview included.
    pub(crate) fn show_toast(
        &self,
        content: &crate::toast::ToastContent<'_>,
        position: tililix_core::notify::ToastPosition,
    ) -> Option<crate::toast::ToastWidget> {
        let layer = self.imp().toasts.borrow().clone();
        layer.map(|layer| layer.show(content, position))
    }

    /// Shows a confirmation toast over this window's content (see
    /// [`crate::toast::ToastLayer::show_confirmation`]).
    pub(crate) fn show_confirmation_toast(
        &self,
        content: &crate::toast::ToastContent<'_>,
        position: tililix_core::notify::ToastPosition,
    ) -> Option<crate::toast::ToastWidget> {
        let layer = self.imp().toasts.borrow().clone();
        layer.map(|layer| layer.show_confirmation(content, position))
    }

    /// Records that this window shows the notice `key`; false when it already did.
    pub(crate) fn note_shader_failure(&self, key: &crate::shaders::NoticeKey) -> bool {
        self.imp().shader_notices.borrow_mut().note(key)
    }

    /// Dropped reads, and the path errors of lists that changed, may notice again.
    pub(crate) fn forget_shader_notices(
        &self,
        tickets: &[tililix_core::shader_loads::LoadTicket],
        profiles: &[String],
    ) {
        self.imp()
            .shader_notices
            .borrow_mut()
            .forget(tickets, profiles);
    }

    /// Whether the tab overview covers the tabs.
    pub(crate) fn is_overview_open(&self) -> bool {
        self.imp()
            .tab_overview
            .borrow()
            .as_ref()
            .is_some_and(|o| o.is_open())
    }

    /// The toast layer and the tab overview, for display tests.
    #[cfg(test)]
    pub(crate) fn toast_layer_and_overview(&self) -> (crate::toast::ToastLayer, adw::TabOverview) {
        let imp = self.imp();
        (
            imp.toasts.borrow().clone().expect("built in constructed"),
            imp.tab_overview
                .borrow()
                .clone()
                .expect("built in constructed"),
        )
    }

    /// Closes the tab overview if it is open.
    pub(crate) fn close_overview(&self) {
        let overview = self.imp().tab_overview.borrow().clone();
        if let Some(overview) = overview.filter(|o| o.is_open()) {
            overview.set_open(false);
        }
    }

    /// Selects `tab`'s page unless it is already the selected page — the
    /// "write only on difference" half of the idle-write rule.
    pub(crate) fn select_tab_page_if_needed(&self, tab: &crate::tab::TabWidget) {
        let tab_view = self.imp().tab_view.clone();
        let Some(page) = page_of_view(&tab_view, tab.upcast_ref::<gtk4::Widget>()) else {
            return;
        };
        if tab_view.selected_page().as_ref() != Some(&page) {
            tab_view.set_selected_page(&page);
        }
    }

    /// Builds, registers, and appends an empty tab under `tid`.
    ///
    /// No shell is spawned — the following `relayout_tab` installs the
    /// panes from `workspace.tab(tid).layout`. The page is not selected
    /// here; the reconcile queues the selection of the model's `active`. It is
    /// titled with its `Tab {n}` fallback until a pane lands. Returns the
    /// new page.
    pub(crate) fn append_registered_tab(
        &self,
        app: &crate::application::Application,
        tid: tililix_core::TabId,
    ) -> adw::TabPage {
        let imp = self.imp();
        let n = NEXT_TAB_NUMBER.fetch_add(1, Ordering::Relaxed);

        let tab = crate::tab::TabWidget::new_empty();
        tab.set_tab_id(tid);
        tab.set_tab_number(n);
        app.register_tab(tid, &tab);

        let page = imp.tab_view.append(&tab);
        // Translators: [default-title] Tab bar › Tab. Title of a tab whose program set none. {n}: the tab's position, e.g. `3`. Max 30 chars.
        page.set_title(&gettext_f("Tab {n}", &[("n", &n)]));
        self.bind_page_title(&page, &tab);
        page
    }

    /// Mirrors a native libadwaita cross-window tab transfer into the model.
    ///
    /// A page can arrive in this view three ways: our own reconcile
    /// (`transfer_page`), a fresh `create_tab`, or a user's native tab drag
    /// from another window. Only the last leaves the model stale, and it is
    /// distinguished structurally: for the first two the model already lists this
    /// tab under this window (the op ran before the GTK move), so the ownership
    /// check below short-circuits; only a native transfer finds the tab still
    /// owned by a *different* window. In that case `move_tab_to_window` brings
    /// the model to match what libadwaita already did on screen, and a deferred
    /// reconcile (see below) settles both windows' tab order, `active`, and
    /// headers — a no-op for page placement, since the page is already in place.
    fn sync_native_transfer(&self, page: &adw::TabPage, position: i32) {
        let Some(app) = self
            .application()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        // Ignore attaches caused by our own model->GTK reconcile.
        if app.is_applying() {
            return;
        }
        let Some(dest_wid) = self.window_id() else {
            return; // a legacy/unregistered window is not model-owned
        };
        let Some(tab) = page.child().downcast::<crate::tab::TabWidget>().ok() else {
            return;
        };
        let Some(tid) = tab.tab_id() else {
            return; // an unregistered tab is not model-owned
        };

        // Which window does the model currently believe owns this tab?
        let model_owner = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.windows()
                .iter()
                .find(|win| win.tabs.contains(&tid))
                .map(|win| win.id)
        };
        match model_owner {
            // Model already agrees the tab lives here: our reconcile or a fresh
            // create — nothing to sync.
            Some(owner) if owner == dest_wid => return,
            // Not model-owned at all: leave it alone.
            None => return,
            // Owned by a different window: a native transfer left the model stale.
            Some(_) => {}
        }

        let index = position.max(0) as usize;
        // Mirror the move into the model now — a pure, GTK-free mutation, so a
        // later action already sees the right membership — but drop the borrow
        // (at the block's end) before touching GTK.
        let summary = {
            let ws = app.workspace();
            let mut ws = ws.borrow_mut();
            ws.move_tab_to_window(tid, dest_wid, index)
        };
        let summary = match summary {
            Ok(summary) => summary,
            Err(e) => {
                log::warn!("sync_native_transfer: move_tab_to_window refused: {e}");
                return;
            }
        };
        // Reconcile on the next idle, never synchronously: this handler runs
        // inside libadwaita's `page-attached` emission for a tab still in its
        // transfer group. If the move emptied the source window, reconciling now
        // would `close()` that sibling view from inside the emission — the same
        // mid-emission teardown `close_if_empty` defers to dodge a use-after-free.
        // The idle apply only settles the GTK strips, active tab, and the
        // emptied source's removal; the reconcile's `applying` guard suppresses
        // the `page-attached` its own `transfer_page`s would re-fire, and its
        // restrip hook queues the gated focus grab.
        let app = app.clone();
        glib::idle_add_local_once(move || {
            crate::reconcile::apply(&app, &summary);
            // The tab widget travelled intact with libadwaita's transfer_page,
            // but its terminals' pane surfaces have been reparented without a
            // size allocation in the new view. Force a repaint so every pane
            // re-measures and redraws in its new container.
            if let Some(sw) = app.tab_widget(tid) {
                sw.force_repaint_all();
            }
        });
    }

    /// Mirrors a native same-window tab reorder into the model.
    ///
    /// Fires on every `page-reordered`. Programmatic reorders from the
    /// reconciler's own restrip run under the `applying` guard and return
    /// early; for any that slip through the model already holds the correct
    /// order, so `move_tab_to_window` returns `NoOp` and no mutation
    /// occurs. Only a user-initiated drag actually updates the model.
    /// No reconcile is applied: GTK's tab strip is already in its final state.
    fn sync_native_reorder(&self, page: &adw::TabPage, position: i32) {
        let Some(app) = self
            .application()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            return;
        };
        if app.is_applying() {
            return;
        }
        let Some(wid) = self.window_id() else {
            return;
        };
        let Some(tab) = page.child().downcast::<crate::tab::TabWidget>().ok() else {
            return;
        };
        let Some(tid) = tab.tab_id() else {
            return;
        };

        let result = {
            let ws = app.workspace();
            let mut ws = ws.borrow_mut();
            ws.move_tab_to_window(tid, wid, position.max(0) as usize)
        };
        match result {
            Ok(_) => {}
            Err(tililix_core::OpError::NoOp) => {}
            Err(e) => {
                log::warn!("sync_native_reorder: move_tab_to_window refused: {e}");
            }
        }
    }

    /// Reconciles this window's tab strip to match `model_window`.
    ///
    /// Makes the `TabView`'s pages match the model's tab order and
    /// membership, then queues the selection of `active` to idle (the
    /// idle-write rule). A tab whose page lives in another
    /// window's view is moved here whole via `transfer_page` (used by
    /// cross-window whole-tab moves); a page already here is reordered in
    /// place. No page is destroyed here — a page absent from this window belongs
    /// to another window's strip. No `RefCell` borrow is held across a GTK call.
    pub(crate) fn reconcile_tab_strip(
        &self,
        model_window: &tililix_core::Window,
        app: &crate::application::Application,
    ) {
        let tab_view = self.imp().tab_view.clone();

        for (target_idx, tid) in model_window.tabs.iter().enumerate() {
            let Some(tab) = app.tab_widget(*tid) else {
                log::debug!(
                    "reconcile_tab_strip: tab {tid:?} has no registered widget yet (a later CreateTab step appends it)"
                );
                continue;
            };
            let widget = tab.upcast_ref::<gtk4::Widget>().clone();

            if let Some(page) = page_of_view(&tab_view, &widget) {
                if tab_view.page_position(&page) != target_idx as i32 {
                    tab_view.reorder_page(&page, target_idx as i32);
                }
                continue;
            }
            if let Some((source_view, page)) = find_page_in_any_view(&widget) {
                let dest = (target_idx as i32).min(tab_view.n_pages());
                source_view.transfer_page(&page, &tab_view, dest);
                continue;
            }
            log::warn!("reconcile_tab_strip: no page found for a model tab");
        }

        crate::reconcile::queue_select_page(app, model_window.id, model_window.active);
    }

    /// Decides whether a close request must wait for the user, showing the
    /// confirmation when it must. True means "stop this close".
    ///
    /// Only a window the registry holds asks: the reconcile and
    /// `close_if_empty` unregister a window before closing it, so their
    /// closes, already settled in the model, never ask. Otherwise it asks
    /// when a pane runs a job or the window holds several tabs, as far as
    /// the preferences allow; see [`crate::close_confirm::ask_window`].
    fn confirm_close(&self) -> bool {
        let gate = &self.imp().close_gate;
        match gate.get() {
            CloseGate::Asking => return true,
            CloseGate::Confirmed => return false,
            CloseGate::Ask => {}
        }
        let registered = self.window_id().is_some_and(|wid| {
            self.application()
                .and_then(|a| a.downcast::<crate::application::Application>().ok())
                .and_then(|app| app.window_widget(wid))
                .is_some_and(|w| w == *self)
        });
        if !registered {
            return false;
        }
        let weak = self.downgrade();
        let asked = crate::close_confirm::ask_window(
            self,
            &self.busy_panes(),
            self.imp().tab_view.n_pages().max(0) as u32,
            move |close| {
                let Some(window) = weak.upgrade() else {
                    return;
                };
                if close {
                    window.imp().close_gate.set(CloseGate::Confirmed);
                    window.close();
                } else {
                    window.imp().close_gate.set(CloseGate::Ask);
                }
            },
        );
        if asked {
            gate.set(CloseGate::Asking);
        }
        asked
    }

    /// This window's panes running a command, every tab included.
    pub(crate) fn busy_panes(&self) -> Vec<crate::close_confirm::BusyPane> {
        let view = &self.imp().tab_view;
        (0..view.n_pages())
            .filter_map(|i| {
                view.nth_page(i)
                    .child()
                    .downcast::<crate::tab::TabWidget>()
                    .ok()
            })
            .flat_map(|tab| tab.busy_panes())
            .collect()
    }

    /// Tears this window down for a removed window (idempotent-guarded).
    pub(crate) fn tear_down(&self) {
        self.close();
    }
}

/// How many frames a scroll keeps resampling the tab label colours for.
///
/// About a second at 60Hz, which covers a kinetic scroll's deceleration. The
/// per-frame cost is a handful of bounds lookups, and no CSS is written unless
/// an answer actually changed.
const SCROLL_RESAMPLE_FRAMES: u16 = 60;

/// The frame clock's refresh interval when it reports none (60 Hz).
const FALLBACK_REFRESH: Duration = Duration::from_micros(16_667);

/// The pacer's clock: `glib::monotonic_time()` as a Duration. Every pacer
/// call reads it at the call; the frame clock's frame time never feeds it.
pub(crate) fn pacer_now() -> Duration {
    Duration::from_micros(glib::monotonic_time() as u64)
}

/// Clears the window's "slow tick installed" flag when GTK drops the tick
/// callback: it returned `Break`, or the window was destroyed.
struct PacerTickGuard(glib::WeakRef<Window>);

impl Drop for PacerTickGuard {
    fn drop(&mut self) {
        if let Some(window) = self.0.upgrade() {
            window.imp().pacer_tick.set(false);
        }
    }
}

impl Window {
    /// Routes `pane`'s output through this window's pacer; on `Deferred`
    /// remembers the pane (weak) and installs the one slow tick. A pane whose
    /// find card has the keys counts as focused here: its output draws at once.
    pub(crate) fn route_output(&self, pane: &TerminalWidget) -> Route {
        let imp = self.imp();
        let key = pane.pane_key();
        let route = imp.pacer.borrow_mut().on_output(
            key,
            pane.is_focused_pane() || pane.search_card_focused(),
            pacer_now(),
        );
        if route == Route::Deferred {
            imp.paced_panes.borrow_mut().insert(key, pane.downgrade());
            self.ensure_pacer_tick();
        }
        route
    }

    /// `pane` is hidden, focused, moving to another window or closing: its
    /// waiting output, its animation and its echo wait are dropped here.
    pub(crate) fn pacer_forget(&self, pane: &TerminalWidget) {
        let key = pane.pane_key();
        self.imp().pacer.borrow_mut().forget(key);
        self.imp().paced_panes.borrow_mut().remove(&key);
    }

    /// The focus widget changed: when the keyboard focus moved from one pane to another (or
    /// to or from a pane), both get a `Focus` event. Window activation never moves the focus
    /// widget, so it wakes nothing here.
    fn on_pane_focus_moved(&self) {
        use crate::terminal_widget::TerminalWidget;
        let next = gtk4::prelude::GtkWindowExt::focus(self).and_then(|widget| {
            widget
                .clone()
                .downcast::<TerminalWidget>()
                .ok()
                .or_else(|| {
                    widget
                        .ancestor(TerminalWidget::static_type())
                        .and_downcast::<TerminalWidget>()
                })
        });
        let previous = self
            .imp()
            .shader_focus
            .replace(next.as_ref().map(|pane| pane.downgrade()))
            .and_then(|weak| weak.upgrade());
        if previous == next {
            return;
        }
        for pane in previous.iter().chain(next.iter()) {
            pane.note_shader_event(crate::shader_inputs::ShaderEvent::Focus);
        }
    }

    /// Input reached the focused `pane`: the next due slow tick waits for its
    /// echo (`ECHO_WAIT_MAX` at most).
    pub(crate) fn pacer_input(&self, pane: &TerminalWidget) {
        self.imp()
            .pacer
            .borrow_mut()
            .on_input(pane.pane_key(), pacer_now());
    }

    /// `pane` painted output fed after its input, or lost the focus: its echo
    /// wait ends.
    pub(crate) fn pacer_echo_painted(&self, pane: &TerminalWidget) {
        self.imp()
            .pacer
            .borrow_mut()
            .on_echo_painted(pane.pane_key());
    }

    /// Unfocused `always` shader panes: animated at every slow tick; installs
    /// the tick when needed. A pane leaving the animating set with no output
    /// waiting is forgotten here.
    pub(crate) fn pacer_set_animating(&self, pane: &TerminalWidget, animating: bool) {
        let imp = self.imp();
        let key = pane.pane_key();
        imp.pacer.borrow_mut().set_animating(key, animating);
        if animating {
            imp.paced_panes.borrow_mut().insert(key, pane.downgrade());
            self.ensure_pacer_tick();
        } else if !imp.pacer.borrow().tracks(key) {
            imp.paced_panes.borrow_mut().remove(&key);
        }
    }

    /// Installs the one slow tick when the pacer needs it and none runs.
    fn ensure_pacer_tick(&self) {
        let imp = self.imp();
        if imp.pacer_tick.get() || !imp.pacer.borrow().needs_tick() {
            return;
        }
        imp.pacer_tick.set(true);
        let guard = PacerTickGuard(self.downgrade());
        self.add_tick_callback(move |window, clock| {
            let _guard = &guard;
            window.on_pacer_tick(clock)
        });
    }

    /// One frame-clock tick of the slow tick: draws what fired, then removes
    /// itself once nothing waits or animates.
    fn on_pacer_tick(&self, clock: &gtk4::gdk::FrameClock) -> glib::ControlFlow {
        let imp = self.imp();
        // The frame time is only the base of the refresh query.
        let refresh = match clock.refresh_info(clock.frame_time()).0 {
            interval if interval > 0 => Duration::from_micros(interval as u64),
            _ => FALLBACK_REFRESH,
        };
        let draws = imp.pacer.borrow_mut().tick(pacer_now(), refresh);
        #[cfg(test)]
        {
            let (ticks, fires) = imp.pacer_counts.get();
            imp.pacer_counts
                .set((ticks + 1, fires + u64::from(!draws.is_empty())));
        }
        #[cfg(feature = "bench")]
        crate::bench::record_pacer_tick(imp.pacer_id, !draws.is_empty());
        for key in &draws.output {
            if let Some(pane) = self.paced_pane(*key) {
                pane.draw_paced();
            }
        }
        for key in &draws.animate {
            if let Some(pane) = self.paced_pane(*key) {
                #[cfg(feature = "bench")]
                crate::bench::record_pacing(
                    pane.bench_pane_number(),
                    crate::bench::PacingEvent::Animate,
                );
                pane.advance_animation();
            }
        }
        if imp.pacer.borrow().needs_tick() {
            glib::ControlFlow::Continue
        } else {
            glib::ControlFlow::Break
        }
    }

    /// The live pane behind `key`; a dropped one is forgotten.
    fn paced_pane(&self, key: PaneKey) -> Option<TerminalWidget> {
        let imp = self.imp();
        let pane = imp
            .paced_panes
            .borrow()
            .get(&key)
            .and_then(glib::WeakRef::upgrade);
        if pane.is_none() {
            imp.pacer.borrow_mut().forget(key);
            imp.paced_panes.borrow_mut().remove(&key);
        }
        pane
    }
}

#[cfg(test)]
impl Window {
    /// Whether the window still holds `pane` for its slow tick.
    pub(crate) fn tracks_paced_pane_for_test(&self, pane: &TerminalWidget) -> bool {
        self.imp()
            .paced_panes
            .borrow()
            .contains_key(&pane.pane_key())
    }

    /// Whether the slow tick callback is installed.
    pub(crate) fn pacer_tick_installed(&self) -> bool {
        self.imp().pacer_tick.get()
    }

    /// Slow ticks run, and those that fired, since the window was built.
    pub(crate) fn pacer_tick_counts(&self) -> (u64, u64) {
        self.imp().pacer_counts.get()
    }
}

/// CSS class carried by every Tililix window, and by nothing else.
///
/// The chrome stylesheet paints the terminal background by making the window
/// itself transparent. Scoping those rules on this class is what keeps the
/// transparency off GTK's own dialogs.
pub(crate) const TILILIX_WINDOW_CLASS: &str = "tililix-window";

/// CSS class of the window's own bar (header and tab strip), under which a
/// colour given to the whole active tab is drawn.
pub(crate) const WINDOW_BAR_CLASS: &str = "window-bar";

/// Fallback hold threshold when GTK has no settings object to ask.
const HOLD_MS_FALLBACK: u32 = 500;

/// The value of a cycle operation's result; `None` for the outcomes that
/// only mean there was nothing to do (no cycle, one tab, window gone), and
/// for a real refusal, which is logged.
fn settled<T>(op: &str, result: Result<T, tililix_core::OpError>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(tililix_core::OpError::NoOp) | Err(tililix_core::OpError::UnknownWindow(_)) => None,
        Err(e) => {
            log::warn!("cycle-tabs: {op} refused: {e}");
            None
        }
    }
}

/// How long a recent-use cycle's first step waits before the switcher card
/// shows, so a quick tap never flashes it.
const SWITCHER_DELAY: Duration = Duration::from_millis(200);

/// The fewest tabs a window needs for a held Ctrl+Tab to open the switcher
/// card; with fewer, there is only one other tab to go to (Firefox's rule).
const SWITCHER_MIN_TABS: usize = 3;

/// How long a press must be held before it counts as a hold.
///
/// Read from GTK's `gtk-long-press-time`, the same setting `GtkGestureLongPress`
/// uses — so holding a button and long-pressing a context dot cross the
/// threshold at the same moment, and both follow the user's own setting.
fn hold_duration() -> Duration {
    let ms = gtk4::Settings::default()
        .map(|s| s.gtk_long_press_time())
        .unwrap_or(HOLD_MS_FALLBACK);
    Duration::from_millis(u64::from(ms))
}

/// Installs hold-to-pick on a button: a capture-phase `GestureClick` (added
/// last, so it runs before the button's own capture-phase click gesture)
/// grouped with the button's own gesture, so both track the press. A
/// release within [`hold_duration`] just drops the timer and the button's own
/// gesture emits `clicked` as usual; when the timer fires, the sequence is
/// denied (a state shared by the group, which cancels the button's press
/// so no click follows) and `on_hold` runs. A cancelled sequence drops the
/// timer. The timer clears its own cell when it fires, so `SourceId::remove`
/// is never called on a consumed source.
///
/// Claiming the sequence would not stop the button: GTK cancels a claimed
/// sequence only in *other* widgets' controllers, so an ungrouped gesture on
/// the same widget would fire its click on top of ours.
pub(crate) fn install_hold_to_pick(
    button: &gtk4::Button,
    on_hold: impl Fn(&gtk4::Button) + 'static,
) {
    let gesture = gtk4::GestureClick::new();
    gesture.set_button(gdk4::BUTTON_PRIMARY);
    gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let timer: Rc<Cell<Option<glib::SourceId>>> = Rc::new(Cell::new(None));
    let on_hold: Rc<dyn Fn(&gtk4::Button)> = Rc::new(on_hold);

    let t = timer.clone();
    let hold = on_hold.clone();
    let btn_weak = button.downgrade();
    let gesture_weak = gesture.downgrade();
    gesture.connect_pressed(move |_gesture, _n, _x, _y| {
        if let Some(id) = t.take() {
            id.remove();
        }
        let t_fire = t.clone();
        let hold = hold.clone();
        let btn_weak = btn_weak.clone();
        let gesture_weak = gesture_weak.clone();
        let id = glib::timeout_add_local_once(hold_duration(), move || {
            t_fire.set(None);
            // Denying the group's sequence cancels the button's press, so
            // the release that ends the hold emits no `clicked`.
            if let Some(gesture) = gesture_weak.upgrade() {
                gesture.set_state(gtk4::EventSequenceState::Denied);
            }
            if let Some(button) = btn_weak.upgrade() {
                hold(&button);
            }
        });
        t.set(Some(id));
    });

    let t = timer.clone();
    gesture.connect_released(move |_gesture, _n, _x, _y| {
        // A short press: the button's own gesture emits `clicked`.
        if let Some(id) = t.take() {
            id.remove();
        }
    });

    let t = timer;
    gesture.connect_cancel(move |_gesture, _sequence| {
        if let Some(id) = t.take() {
            id.remove();
        }
    });

    button.add_controller(gesture.clone());
    match button_click_gesture(button, &gesture) {
        Some(own) => gesture.group_with(&own),
        None => log::debug!("hold-to-pick: the button has no click gesture to group with"),
    }
}

/// The button's own `GestureClick` (the one that emits `clicked`), skipping
/// `ours`.
fn button_click_gesture(
    button: &gtk4::Button,
    ours: &gtk4::GestureClick,
) -> Option<gtk4::GestureClick> {
    let controllers = button.observe_controllers();
    (0..controllers.n_items())
        .filter_map(|i| controllers.item(i))
        .filter_map(|c| c.downcast::<gtk4::GestureClick>().ok())
        .find(|g| g != ours)
}

/// Returns the page of `view` whose child is `widget`, if any.
///
/// Iterates the pages rather than calling `tab_view.page(widget)`, which panics
/// when the widget is not a child.
fn page_of_view(view: &adw::TabView, widget: &gtk4::Widget) -> Option<adw::TabPage> {
    for i in 0..view.n_pages() {
        let page = view.nth_page(i);
        if page.child().eq(widget) {
            return Some(page);
        }
    }
    None
}

/// Completes the user close of `page` and routes it through the model: the
/// confirmed half of the `close-page` handler.
///
/// The page removal is completed (`close_page_finish`) first, then
/// `Workspace::close_tab` + reconcile run under the origin guard, so the
/// reconcile's teardown does not `close_page` the removed page again. A tab
/// the workspace no longer lists, or an unregistered one, is only completed.
fn finish_close_page(view: &adw::TabView, page: &adw::TabPage) {
    let tid = page
        .child()
        .downcast_ref::<crate::tab::TabWidget>()
        .and_then(|s| s.tab_id());
    let app = gio::Application::default()
        .and_then(|a| a.downcast::<crate::application::Application>().ok());
    let (Some(tid), Some(app)) = (tid, app) else {
        view.close_page_finish(page, true);
        return;
    };
    // Borrow scoped to this line: still authoritative?
    let still_live = app.workspace().borrow().tab(tid).is_some();
    view.close_page_finish(page, true);
    if still_live {
        app.set_closing_from_ui(Some(tid));
        // Borrow dropped at the semicolon, before `apply`.
        let summary = app.workspace().borrow_mut().close_tab(tid);
        match summary {
            Ok(summary) => crate::reconcile::apply(&app, &summary),
            Err(e) => log::warn!("close-page: workspace refused close_tab: {e}"),
        }
        app.set_closing_from_ui(None);
    }
}

/// Whether the workspace still lists the tab `page` shows.
fn tab_is_modelled(page: &adw::TabPage) -> bool {
    let tid = page
        .child()
        .downcast_ref::<crate::tab::TabWidget>()
        .and_then(|s| s.tab_id());
    let app = gio::Application::default()
        .and_then(|a| a.downcast::<crate::application::Application>().ok());
    match (tid, app) {
        (Some(tid), Some(app)) => app.workspace().borrow().tab(tid).is_some(),
        _ => false,
    }
}

/// Closes `page` with `handler` (the view's `close-page` connection) blocked,
/// so only the default class handler runs.
fn close_page_with_blocked(
    view: &adw::TabView,
    handler: Option<&glib::SignalHandlerId>,
    page: &adw::TabPage,
) {
    if let Some(id) = handler {
        view.block_signal(id);
    }
    view.close_page(page);
    if let Some(id) = handler {
        view.unblock_signal(id);
    }
}

/// Finds the window and page hosting `widget` across every application window.
pub(crate) fn find_page_owner(widget: &gtk4::Widget) -> Option<(Window, adw::TabPage)> {
    let app = gio::Application::default()?
        .downcast::<gtk4::Application>()
        .ok()?;
    for window in app.windows() {
        let Ok(window) = window.downcast::<Window>() else {
            continue;
        };
        let view = window.tab_view().clone();
        if let Some(page) = page_of_view(&view, widget) {
            return Some((window, page));
        }
    }
    None
}

/// Finds the `TabView` and page hosting `widget` across every application
/// window, so a tab's page can be located in whichever window holds it.
///
/// Looks in the view `widget` sits in first, which also covers a window the
/// application has not registered (an unregistered application lists none).
pub(crate) fn find_page_in_any_view(widget: &gtk4::Widget) -> Option<(adw::TabView, adw::TabPage)> {
    let enclosing = widget
        .ancestor(adw::TabView::static_type())
        .and_then(|view| view.downcast::<adw::TabView>().ok());
    if let Some(view) = enclosing {
        if let Some(page) = page_of_view(&view, widget) {
            return Some((view, page));
        }
    }
    let app = gio::Application::default()?
        .downcast::<gtk4::Application>()
        .ok()?;
    for window in app.windows() {
        let Ok(window) = window.downcast::<Window>() else {
            continue;
        };
        let view = window.tab_view().clone();
        if let Some(page) = page_of_view(&view, widget) {
            return Some((view, page));
        }
    }
    None
}

/// Why the model cannot take `page` torn off into a new window, or `None`
/// when a window should be built for it.
///
/// A husk (no live pane: its drop was consumed by a pane elsewhere) is never
/// refused — its throwaway window is how it gets disposed. Nor is a page that
/// holds no tab, which the model has no say over.
fn tear_off_refusal(app: &crate::application::Application, page: &adw::TabPage) -> Option<String> {
    let tab = page.child().downcast::<crate::tab::TabWidget>().ok()?;
    if !tab.has_live_panes() {
        return None;
    }
    if app.is_applying() {
        return Some("a reconcile is in flight".to_string());
    }
    let Some(tid) = tab.tab_id() else {
        return Some("the tab has no model id".to_string());
    };
    app.workspace()
        .borrow()
        .check_tear_off(tid)
        .err()
        .map(|e| e.to_string())
}

/// Moves `page` back to `position` once libadwaita has re-attached a refused
/// tear-off, which it always does at the front of the view.
fn restore_position_soon(view: &adw::TabView, page: &adw::TabPage, position: i32) {
    let (view, page) = (view.downgrade(), page.downgrade());
    glib::idle_add_local_once(move || {
        let (Some(view), Some(page)) = (view.upgrade(), page.upgrade()) else {
            return;
        };
        let Some(current) = (0..view.n_pages()).find(|&i| view.nth_page(i) == page) else {
            return;
        };
        let target = position.clamp(0, view.n_pages() - 1);
        if current != target {
            view.reorder_page(&page, target);
        }
    });
}

/// The window title the compositor shows for a window whose selected tab is
/// titled `tab_title`; just the app name when the tab has no title of its own.
pub(crate) fn window_title_for(tab_title: &str) -> String {
    if tab_title.is_empty() {
        return "Tililix".to_owned();
    }
    // Translators: [window-title] Window › Title. Shown by window switchers (Alt+Tab) and the taskbar. Keep `Tililix` untranslated; the order of the two parts may change. {title}: the selected tab's title, e.g. `htop`.
    gettext_f("{title} — Tililix", &[("title", &tab_title)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn window_title_names_the_tab_or_just_the_app() {
        assert_eq!(window_title_for(""), "Tililix");
        assert_eq!(window_title_for("x"), "x — Tililix");
    }

    /// A page closed with the handler blocked must not re-enter it; the
    /// default class handler completes the close.
    ///
    /// GTK binds itself to the thread that initialises it and libtest runs
    /// each test on its own thread, so display tests run one per process:
    /// filter by name as the ignore reason shows.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh close_page_silently_skips_the_handler"]
    fn close_page_silently_skips_the_handler() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let view = adw::TabView::new();
        let page = view.append(&gtk4::Box::new(gtk4::Orientation::Vertical, 0));
        let hits = Rc::new(Cell::new(0u32));
        let h = hits.clone();
        let id = view.connect_close_page(move |tv, p| {
            h.set(h.get() + 1);
            tv.close_page_finish(p, true);
            glib::Propagation::Stop
        });
        close_page_with_blocked(&view, Some(&id), &page);
        assert_eq!(hits.get(), 0, "the user handler must not run");
        assert_eq!(view.n_pages(), 0, "the default handler completed the close");
    }

    /// The hold gesture must sit in the capture phase and run before the
    /// button's own click gesture, or the button claims the press first and
    /// the hold never fires.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh hold_to_pick_gesture_runs_before_the_button_click"]
    fn hold_to_pick_gesture_runs_before_the_button_click() {
        crate::test_display::init_test_display();
        let button = gtk4::Button::with_label("hold me");
        install_hold_to_pick(&button, |_| {});
        let controllers = button.observe_controllers();
        let first = controllers
            .item(0)
            .and_then(|c| c.downcast::<gtk4::GestureClick>().ok())
            .expect("the first controller is our GestureClick");
        assert_eq!(first.propagation_phase(), gtk4::PropagationPhase::Capture);
        assert!(
            controllers.n_items() >= 2,
            "the button's own click gesture is still installed after ours"
        );
        let own = button_click_gesture(&button, &first).expect("the button's own click gesture");
        assert!(
            first.group().contains(&own.upcast::<gtk4::Gesture>()),
            "our gesture is grouped with the button's own, so a hold can deny its click"
        );
    }

    /// A `close_page_silently` that re-enters itself from a `close_page`
    /// side effect (here: `page-detached`) must keep the user handler blocked
    /// for the nested close too, and must leave the handler id in its cell.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh close_page_silently_is_reentrant"]
    fn close_page_silently_is_reentrant() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let app = crate::application::Application::default();
        let window = Window::new_empty(&app);
        let view = window.tab_view().clone();
        let first = view.append(&gtk4::Box::new(gtk4::Orientation::Vertical, 0));
        let second = view.append(&gtk4::Box::new(gtk4::Orientation::Vertical, 0));
        let hits = Rc::new(Cell::new(0u32));
        let h = hits.clone();
        let id = view.connect_close_page(move |tv, p| {
            h.set(h.get() + 1);
            tv.close_page_finish(p, true);
            glib::Propagation::Stop
        });
        *window.imp().close_page_handler.borrow_mut() = Some(id);
        // The nested close: the first page's detach closes the second.
        let w = window.downgrade();
        let nested = Rc::new(Cell::new(Some(second)));
        view.connect_page_detached(move |_tv, _p, _i| {
            if let (Some(window), Some(other)) = (w.upgrade(), nested.take()) {
                window.close_page_silently(&other);
            }
        });
        window.close_page_silently(&first);
        assert_eq!(hits.get(), 0, "neither close may reach the user handler");
        assert_eq!(view.n_pages(), 0, "both pages closed");
        assert!(
            window.imp().close_page_handler.borrow().is_some(),
            "the handler id is back in its cell"
        );
        assert_eq!(window.imp().close_page_depth.get(), 0);
    }

    /// The tab drop surface is a window-sized cairo widget: visible only
    /// during a tab drag, or GTK repaints it beneath every redraw.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_tab_drop_surface_is_visible_only_while_active"]
    fn the_tab_drop_surface_is_visible_only_while_active() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let app = crate::application::Application::default();
        let window = Window::new_empty(&app);
        let surface = window
            .imp()
            .drop_surface
            .borrow()
            .clone()
            .expect("the window owns a drop surface");
        // The widget's own flag: `is_visible` also needs a presented window.
        let shown = |w: &gtk4::DrawingArea| w.property::<bool>("visible");
        assert!(!shown(&surface), "hidden on a fresh window");
        window.set_drop_surface_active(true);
        assert!(shown(&surface), "visible while a tab is dragged");
        assert!(surface.can_target(), "and it receives the drop");
        window.set_drop_surface_active(false);
        assert!(!shown(&surface), "hidden again after the drag");
    }

    /// A menu opened from a tab must wear the system theme's foreground, not
    /// the tab's label colour.
    ///
    /// A popover is parented to the widget it points at, so the tab menu is a
    /// CSS descendant of the tab, and the header's `tab.<class> *` rule painted
    /// its items the tab's label colour: black text on a dark menu for any tab
    /// sitting on the light end of the gradient. The menu belongs to the theme.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_tab_menu_wears_the_theme_not_the_tab_label"]
    fn a_tab_menu_wears_the_theme_not_the_tab_label() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        // A dark theme, so the theme's own menu foreground is light and the
        // leaked tab colour (black, from the light gradient below) is not.
        let display = gdk4::Display::default().expect("display");
        libadwaita::StyleManager::for_display(&display)
            .set_color_scheme(libadwaita::ColorScheme::ForceDark);

        let app = crate::application::Application::default();
        let window = Window::new_empty(&app);
        window
            .tab_view()
            .append(&gtk4::Box::new(gtk4::Orientation::Vertical, 0));
        window.present();
        settle();

        // A light header, which is what puts black on the tab labels.
        let white = crate::application::GradientStop {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            position: 50.0,
        };
        let default_scheme = tililix_core::color_scheme::default_scheme();
        window.apply_chrome(
            &crate::application::WindowChrome {
                stops: vec![white],
                zone_dark: [false; 3],
                focus_dark: false,
                scheme: default_scheme.clone(),
                tab_rule: None,
                accent: None,
            },
            1.0,
            false,
        );
        settle();

        let tab_bar = window.tab_bar().expect("the window has a tab bar");
        let tab = crate::tab_bar::find_adw_tabs(tab_bar.upcast_ref())
            .into_iter()
            .next()
            .expect("the page has a tab widget");
        tab.remove_css_class(crate::tab_bar::TAB_ON_DARK_CLASS);
        tab.add_css_class(crate::tab_bar::TAB_ON_LIGHT_CLASS);
        settle();

        let item = gtk4::Label::new(Some("Split Right"));
        let popover = gtk4::Popover::new();
        popover.set_child(Some(&item));
        popover.set_parent(&tab);
        popover.popup();
        settle();

        let luma = |c: gdk4::RGBA| {
            0.2126 * c.red() as f64 + 0.7152 * c.green() as f64 + 0.0722 * c.blue() as f64
        };
        let menu = luma(item.color());

        // The tab's own label must still be black: without that this test
        // would pass on a window that never got the header rules at all.
        let tab_label = first_label(&tab).expect("the tab shows a label");
        let label = luma(tab_label.color());
        popover.unparent();
        assert!(
            label < 0.3,
            "the tab label must still take the header's colour; got luma {label}"
        );
        assert!(
            menu > 0.6,
            "the menu must follow the dark theme, not the tab's black label; got luma {menu}"
        );
    }

    /// A tab's context menu opens at its full height, with nothing to scroll.
    ///
    /// The menu sizes itself at `popup()`, before its section separators
    /// exist, and only grows when its parent re-presents it on allocation.
    /// Parented to the `AdwTab` it never grew, so it scrolled on any screen.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_tab_menu_opens_without_scrolling"]
    fn a_tab_menu_opens_without_scrolling() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let app = crate::application::Application::default();
        let window = Window::new_empty(&app);
        window.set_default_size(1000, 700);
        // Two pages: the bar autohides with a single one.
        for _ in 0..2 {
            window
                .tab_view()
                .append(&gtk4::Box::new(gtk4::Orientation::Vertical, 0));
        }
        window.present();
        settle();
        // A light header over the bar puts black on everything under it; the
        // menu must still take the (dark) focused scheme's light foreground.
        let white = crate::application::GradientStop {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            position: 50.0,
        };
        let default_scheme = tililix_core::color_scheme::default_scheme();
        window.apply_chrome(
            &crate::application::WindowChrome {
                stops: vec![white],
                zone_dark: [false; 3],
                focus_dark: false,
                scheme: default_scheme.clone(),
                tab_rule: None,
                accent: None,
            },
            1.0,
            false,
        );
        settle();

        let tab_bar = window.tab_bar().expect("the window has a tab bar");
        let adw_tab = crate::tab_bar::find_adw_tabs(tab_bar.upcast_ref())
            .into_iter()
            .next()
            .expect("the page has a tab widget");
        let (anchor, x, y) = crate::tab_bar::tab_popover_anchor(&adw_tab, 8.0, 8.0);
        assert!(
            anchor.is::<adw::TabBar>(),
            "the menu is parented to the bar"
        );

        // Built as `TabWidget::show_tab_context_popover` builds it.
        let scheme = tililix_core::color_scheme::default_scheme();
        let profile = tililix_core::context::SchemeColorProfile::from_scheme(scheme);
        let active: crate::context_menu::ActiveSpec = Rc::new(|| None);
        let names = ["Default", "Other"].map(|name| crate::context_menu::MenuProfile {
            name: name.to_owned(),
            scheme: scheme.clone(),
        });
        let popover = crate::context_menu::build_chrome_popover(
            &anchor,
            &profile,
            active,
            &names,
            Some("Default"),
            "tab.profile",
            |_| {},
        );
        if let Some(menu) = popover.menu_model().and_downcast::<gio::Menu>() {
            let rename = gio::Menu::new();
            rename.append(Some("Rename Tab…"), Some("tab.rename"));
            menu.insert_section(1, None, &rename);
        }
        popover.set_halign(gtk4::Align::Start);
        popover.set_pointing_to(Some(&gdk4::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.popup();
        // The menu grows once its parent re-presents it on allocation: wait
        // for that (a bug shows in the assertion below, after the wait).
        pump_until(WAIT, || {
            first_descendant::<gtk4::ScrolledWindow>(popover.upcast_ref()).is_some_and(|s| {
                let adj = s.vadjustment();
                adj.upper() <= adj.page_size() + 0.5
            })
        });
        settle();

        let scroller = first_descendant::<gtk4::ScrolledWindow>(popover.upcast_ref())
            .expect("a PopoverMenu scrolls its items in a ScrolledWindow");
        let adj = scroller.vadjustment();
        let (upper, page) = (adj.upper(), adj.page_size());
        let item = first_label(popover.upcast_ref()).expect("the menu shows a label");
        let c = item.color();
        let luma = 0.2126 * c.red() + 0.7152 * c.green() + 0.0722 * c.blue();
        popover.popdown();
        settle();
        assert!(
            upper <= page + 0.5,
            "the menu must open tall enough for its items: content {upper}px in a {page}px view"
        );
        assert!(
            luma > 0.6,
            "the menu text must follow the dark focused scheme, not the header; got luma {luma}"
        );
    }

    /// The first `T` under `root`, depth-first, `root` included.
    fn first_descendant<T: IsA<gtk4::Widget>>(root: &gtk4::Widget) -> Option<T> {
        if let Some(found) = root.downcast_ref::<T>() {
            return Some(found.clone());
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            if let Some(found) = first_descendant::<T>(&c) {
                return Some(found);
            }
            child = c.next_sibling();
        }
        None
    }

    /// The first `GtkLabel` under `root`, depth-first.
    fn first_label(root: &gtk4::Widget) -> Option<gtk4::Label> {
        if let Some(label) = root.downcast_ref::<gtk4::Label>() {
            return Some(label.clone());
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            if let Some(found) = first_label(&c) {
                return Some(found);
            }
            child = c.next_sibling();
        }
        None
    }

    use crate::presenter::test_support::pump_until;

    /// Safety net for condition waits; only reached when a test fails.
    const WAIT: Duration = Duration::from_secs(10);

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

    /// A directory the shell reports with OSC 7 is where a split and then a
    /// new tab opened from it start: their children's `/proc` cwd says so.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh splits_and_tabs_start_in_the_reported_directory"]
    fn splits_and_tabs_start_in_the_reported_directory() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let dir = std::env::temp_dir().join(format!("tililix osc7 {}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let dir = std::fs::canonicalize(&dir).expect("temp dir exists");
        let url = format!(
            "\x1b]7;file://localhost{}\x07",
            dir.to_str().expect("utf-8 temp dir").replace(' ', "%20")
        );

        let app = crate::application::Application::default();
        crate::cli_ops::open_window(&app, None);
        settle();
        let tid = app.workspace().borrow().windows()[0].tabs[0];
        let tab = app.tab_widget(tid).expect("seed tab widget");
        let window = tab
            .root()
            .and_then(|r| r.upcast::<gtk4::Widget>().downcast::<Window>().ok())
            .expect("the seed tab's window");
        let first = tab.terminal_for(tab.focused_pane()).expect("seed terminal");
        // The VT parser keeps state across reads, so split the report in two.
        let (a, b) = url.as_bytes().split_at(5);
        first.process_output(a);
        first.process_output(b);
        assert_eq!(first.current_dir().as_deref(), Some(dir.as_path()));

        // A pane's child `chdir`s before `exec`, so its `/proc` cwd is
        // right as soon as the reconcile has built it.
        tab.split_focused(tililix_core::SplitDirection::Horizontal, None);
        settle();
        let split = tab
            .terminal_for(tab.focused_pane())
            .expect("split terminal");
        assert!(!split.eq(&first), "focus moved to the new pane");
        assert_eq!(split.child_dir().as_deref(), Some(dir.as_path()));

        window.create_tab(None);
        settle();
        let new_tab = window.selected_tab().expect("the new tab");
        let terminal = new_tab
            .terminal_for(new_tab.focused_pane())
            .expect("new tab terminal");
        assert_eq!(terminal.child_dir().as_deref(), Some(dir.as_path()));

        let _ = std::fs::remove_dir(&dir);
    }

    /// Every live `Window` the registry does not hold: windows the model can
    /// neither save, list nor address. Reads GTK's toplevels, not the app's
    /// window list, which stays empty for a display test's unregistered app.
    fn unregistered_windows(app: &crate::application::Application) -> Vec<Window> {
        gtk4::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<Window>().ok())
            .filter(|w| w.window_id().and_then(|id| app.window_widget(id)).as_ref() != Some(w))
            .collect()
    }

    /// Plays libadwaita's part of a tab drag dropped outside any window:
    /// records `page` as the dragged page (what the `page-detached` emitted
    /// at drag start does) and asks for the view `create-window` answers.
    ///
    /// Calls the handler's body rather than emitting the signal: the
    /// generated marshaller takes the returned view as an owned reference,
    /// which libadwaita's own emission balances but `emit_by_name` does not,
    /// so a test emission would unref a live view.
    fn drop_on_desktop(window: &Window, page: &adw::TabPage) -> adw::TabView {
        let position = window.tab_view().page_position(page);
        *window.imp().dragged_page.borrow_mut() = Some((page.downgrade(), position));
        window.tear_off_view()
    }

    /// Builds a one-window, one-tab app; returns it with that window.
    fn seeded_window() -> (crate::application::Application, Window) {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let app = crate::application::Application::default();
        crate::cli_ops::open_window(&app, None);
        settle();
        let wid = app.workspace().borrow().windows()[0].id;
        let window = app.window_widget(wid).expect("seed window registered");
        (app, window)
    }

    /// Builds a window with three tabs, bar order t0, t1, t2, with t2
    /// selected; `name` keys the scratch config home.
    fn three_tab_window(
        name: &str,
    ) -> (
        crate::application::Application,
        Window,
        tililix_core::WindowId,
    ) {
        let (app, window, _) = scratch_window(name);
        window.create_tab(None);
        window.create_tab(None);
        settle();
        let wid = window.window_id().expect("registered");
        assert_eq!(window.tab_view().n_pages(), 3);
        assert_eq!(selected_index(&window), 2, "the newest tab is selected");
        (app, window, wid)
    }

    /// A copy of the model window `wid`.
    fn model_of(
        app: &crate::application::Application,
        wid: tililix_core::WindowId,
    ) -> tililix_core::Window {
        app.workspace()
            .borrow()
            .windows()
            .iter()
            .find(|w| w.id == wid)
            .cloned()
            .expect("the window is in the model")
    }

    /// The position of the page the tab view shows.
    fn selected_index(window: &Window) -> i32 {
        let view = window.tab_view();
        view.page_position(&view.selected_page().expect("a selected page"))
    }

    /// Activates `win.<name>` on `window` and lets the reconcile settle.
    fn run_action(window: &Window, name: &str) {
        gtk4::prelude::WidgetExt::activate_action(window, name, None).expect(name);
        settle();
    }

    /// Every header hint is read from the live table when shown: the main
    /// menu built on opening after a reload, and the tooltips.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh keybinding_reload_refreshes_header_hints"]
    fn keybinding_reload_refreshes_header_hints() {
        let (app, window) = seeded_window();
        let menu_button = window
            .imp()
            .menu_button
            .borrow()
            .clone()
            .expect("the main menu button");
        // Opens the main menu and returns its New Tab row's combo.
        let new_tab_row = || {
            menu_button.popup();
            settle();
            let popover = menu_button.popover().expect("the main menu");
            let mut stack = vec![popover.upcast::<gtk4::Widget>()];
            let mut found = None;
            while let Some(widget) = stack.pop() {
                if let Some(row) = widget.downcast_ref::<crate::menu_row::MenuRow>() {
                    if row.label() == "New Tab" {
                        found = Some(row.combo());
                    }
                }
                stack.extend(std::iter::successors(widget.first_child(), |w| {
                    w.next_sibling()
                }));
            }
            menu_button.popdown();
            settle();
            found.expect("a New Tab row in the main menu")
        };
        let combo = |s: &str| tililix_core::KeyCombo::from_config_str(s).expect(s);
        // The caps of a tooltip's content, as their labels ("" for an icon).
        let caps = |tooltip: &crate::kbd::ShortcutTooltip| {
            let content = tooltip.content()?;
            let kbd = content.last_child()?.downcast::<crate::kbd::Kbd>().ok()?;
            Some(
                std::iter::successors(kbd.first_child(), |w| w.next_sibling())
                    .filter(|w| w.has_css_class("keycap"))
                    .map(|cap| cap.downcast::<gtk4::Label>().map(|l| l.text().to_string()))
                    .map(|text| text.unwrap_or_default())
                    .collect::<Vec<_>>(),
            )
        };
        let new_tab = crate::kbd::ShortcutTooltip::new("New Tab".to_owned(), "win.new-tab");
        let overview =
            crate::kbd::ShortcutTooltip::new("Tab Overview".to_owned(), "win.toggle-overview");
        let ctrl = crate::kbd::modifier_label(tililix_core::KeyModifiers::CTRL);

        assert_eq!(new_tab_row(), Some(combo("ctrl+shift+t")));
        assert_eq!(
            caps(&new_tab),
            Some(vec![ctrl.clone(), String::new(), "T".into()])
        );
        assert_eq!(caps(&overview), Some(vec!["F12".to_string()]));

        let mut config = app.config();
        config.keybindings = [
            ("ctrl+shift+n".to_string(), "win.new-tab".to_string()),
            ("f12".to_string(), String::new()),
        ]
        .into_iter()
        .collect();
        app.apply_config_changes(&config, tililix_core::ConfigChange::KEYBINDINGS);

        assert_eq!(new_tab_row(), Some(combo("ctrl+shift+n")));
        assert_eq!(caps(&new_tab), Some(vec![ctrl, String::new(), "N".into()]));
        assert!(overview.content().is_none(), "unbound: a plain tooltip");
        crate::keybinds::reload_keybinds(&std::collections::HashMap::new());
    }

    /// In the real app, under each window's themed CSS, keycaps wear the
    /// colour libadwaita gives accelerators: their row's foreground at the
    /// popover's `--dim-opacity`. In every menu with keycaps, light and dark.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh keycaps_dim_like_accelerators_in_every_app_menu"]
    fn keycaps_dim_like_accelerators_in_every_app_menu() {
        let (app, window) = seeded_window();
        app.set_themes_for_test(crate::theme_folder::bundled_library());
        // App-wide styling comes from `startup`, which display tests skip.
        crate::kbd::install_css(&WidgetExt::display(&window));
        window.set_default_size(1000, 700);
        // A second tab, so the tab bar and its tab menu show.
        gio::prelude::ActionGroupExt::activate_action(&window, "new-tab", None);
        settle();
        let menu_button = window
            .imp()
            .menu_button
            .borrow()
            .clone()
            .expect("the main menu button");

        // The open menu: the one visible PopoverMenu in the window.
        let open_menu = || {
            let mut stack = vec![window.clone().upcast::<gtk4::Widget>()];
            while let Some(widget) = stack.pop() {
                if let Ok(menu) = widget.clone().downcast::<gtk4::PopoverMenu>() {
                    if menu.is_visible() {
                        return menu;
                    }
                }
                stack.extend(std::iter::successors(widget.first_child(), |w| {
                    w.next_sibling()
                }));
            }
            panic!("no open menu");
        };
        // The first row with keycaps, and its first text cap.
        let row_and_cap = |menu: &gtk4::PopoverMenu| {
            let mut stack = vec![menu.clone().upcast::<gtk4::Widget>()];
            while let Some(widget) = stack.pop() {
                if let Some(row) = widget.downcast_ref::<crate::menu_row::MenuRow>() {
                    let kbd = row
                        .child()
                        .and_then(|content| content.last_child())
                        .and_downcast::<crate::kbd::Kbd>();
                    let cap = kbd.and_then(|kbd| {
                        std::iter::successors(kbd.first_child(), |w| w.next_sibling())
                            .find_map(|cap| cap.downcast::<gtk4::Label>().ok())
                    });
                    if let Some(cap) = cap {
                        return (row.clone(), cap);
                    }
                }
                stack.extend(std::iter::successors(widget.first_child(), |w| {
                    w.next_sibling()
                }));
            }
            panic!("no row with keycaps");
        };

        for scheme_name in ["solarized-light", "gruvbox-dark"] {
            let old = app.config();
            let mut config = old.clone();
            let mut profile =
                tililix_core::resolve_profile(None, &config.default_profile, &config.profiles)
                    .0
                    .clone();
            profile.color_scheme = scheme_name.to_string();
            config
                .profiles
                .insert(config.default_profile.clone(), profile);
            app.set_config_for_test(config.clone());
            app.apply_config_changes(&config, old.diff(&config));
            window.refresh_chrome();
            settle();
            let themes = app.themes();
            let (scheme, _) =
                tililix_core::color_scheme::resolve_color_scheme(scheme_name, &themes);
            let dim =
                (crate::application::scheme_ui_text(scheme).1.dim_opacity * 100.0).round() / 100.0;

            let tab = window.selected_tab().expect("a tab");
            let pane = tab.focused_pane();
            let tab_bar = window.tab_bar().expect("the tab bar");
            // A menu's name, and how the user opens it.
            type Opener = (&'static str, Box<dyn Fn()>);
            let openers: [Opener; 4] = [
                ("terminal", {
                    let tab = tab.clone();
                    Box::new(move || tab.show_terminal_context_popover(pane, 10.0, 10.0))
                }),
                ("pane header", {
                    let tab = tab.clone();
                    Box::new(move || tab.show_chrome_context_popover(pane, 10.0, 10.0))
                }),
                ("tab", {
                    let tab = tab.clone();
                    Box::new(move || {
                        let adw_tab = crate::tab_bar::find_adw_tabs(tab_bar.upcast_ref())
                            .into_iter()
                            .next()
                            .expect("an AdwTab");
                        let (anchor, x, y) = crate::tab_bar::tab_popover_anchor(&adw_tab, 8.0, 8.0);
                        tab.show_tab_context_popover(&anchor, x, y);
                    })
                }),
                ("main", {
                    let button = menu_button.clone();
                    Box::new(move || button.popup())
                }),
            ];
            for (name, open) in openers {
                open();
                settle();
                let menu = open_menu();
                let (row, cap) = row_and_cap(&menu);
                let (fg, got) = (row.color(), cap.color());
                let expected = [fg.red(), fg.green(), fg.blue(), fg.alpha() * dim as f32];
                let got = [got.red(), got.green(), got.blue(), got.alpha()];
                assert!(
                    expected.iter().zip(&got).all(|(e, g)| (e - g).abs() < 0.01),
                    "{scheme_name}, {name} menu: keycap {got:?}, expected {expected:?}"
                );
                menu.popdown();
                settle();
            }
        }
    }

    /// The terminal, pane-header and tab menus list the profiles in the
    /// user's order, unlisted ones last and alphabetical, each name once.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh context_menus_list_profiles_in_the_user_order"]
    fn context_menus_list_profiles_in_the_user_order() {
        let (app, window) = seeded_window();
        window.set_default_size(1000, 700);
        // A second tab, so the tab bar and its tab menu show.
        gio::prelude::ActionGroupExt::activate_action(&window, "new-tab", None);
        settle();

        let old = app.config();
        let mut config = old.clone();
        config.profiles = ["zulu", "alpha", "mike"]
            .into_iter()
            .map(|name| (name.to_string(), tililix_core::Profile::default()))
            .collect();
        config.default_profile = "zulu".to_string();
        config.set_profile_order(["mike", "zulu", "mike"].map(String::from).to_vec());
        app.set_config_for_test(config.clone());
        app.apply_config_changes(&config, old.diff(&config));
        settle();

        // The open menu: the one visible PopoverMenu in the window.
        let open_menu = || {
            let mut stack = vec![window.clone().upcast::<gtk4::Widget>()];
            while let Some(widget) = stack.pop() {
                if let Ok(menu) = widget.clone().downcast::<gtk4::PopoverMenu>() {
                    if menu.is_visible() {
                        return menu;
                    }
                }
                stack.extend(std::iter::successors(widget.first_child(), |w| {
                    w.next_sibling()
                }));
            }
            panic!("no open menu");
        };
        // The item labels of a menu's Profile submenu, top to bottom.
        let profile_items = |menu: &gtk4::PopoverMenu| -> Vec<String> {
            let label = |model: &gio::MenuModel, i: i32| {
                model
                    .item_attribute_value(i, "label", Some(glib::VariantTy::STRING))
                    .and_then(|v| v.get::<String>())
            };
            let model = menu.menu_model().expect("a menu model");
            let submenu = (0..model.n_items())
                .find(|&i| label(&model, i).as_deref() == Some("Profile"))
                .and_then(|i| model.item_link(i, "submenu"))
                .expect("a Profile submenu");
            (0..submenu.n_items())
                .filter_map(|i| label(&submenu, i))
                .collect()
        };

        let tab = window.selected_tab().expect("a tab");
        let pane = tab.focused_pane();
        let tab_bar = window.tab_bar().expect("the tab bar");
        // A menu's name, and how the user opens it.
        type Opener = (&'static str, Box<dyn Fn()>);
        let openers: [Opener; 3] = [
            ("terminal", {
                let tab = tab.clone();
                Box::new(move || tab.show_terminal_context_popover(pane, 10.0, 10.0))
            }),
            ("pane header", {
                let tab = tab.clone();
                Box::new(move || tab.show_chrome_context_popover(pane, 10.0, 10.0))
            }),
            ("tab", {
                let tab = tab.clone();
                Box::new(move || {
                    let adw_tab = crate::tab_bar::find_adw_tabs(tab_bar.upcast_ref())
                        .into_iter()
                        .next()
                        .expect("an AdwTab");
                    let (anchor, x, y) = crate::tab_bar::tab_popover_anchor(&adw_tab, 8.0, 8.0);
                    tab.show_tab_context_popover(&anchor, x, y);
                })
            }),
        ];
        for (name, open) in openers {
            open();
            settle();
            let menu = open_menu();
            assert_eq!(
                profile_items(&menu),
                ["mike", "zulu", "alpha"],
                "{name} menu"
            );
            menu.popdown();
            settle();
        }
    }

    /// Dragging a window's only tab out is refused: the model keeps a window
    /// for every tab, so the tab stays put and no unmodelled window appears.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh tearing_off_a_lone_tab_keeps_it_in_its_window"]
    fn tearing_off_a_lone_tab_keeps_it_in_its_window() {
        let (app, window) = seeded_window();
        let before = app.workspace().borrow().windows().to_vec();
        let page = window.tab_view().nth_page(0);

        let dest = drop_on_desktop(&window, &page);
        settle();

        assert!(
            &dest == window.tab_view(),
            "the page goes back to its own view"
        );
        assert!(
            unregistered_windows(&app).is_empty(),
            "a refused tear-off must not leave an unmodelled window"
        );
        assert_eq!(app.workspace().borrow().windows(), before.as_slice());
        assert_eq!(window.tab_view().n_pages(), 1);
        assert!(window.tab_view().nth_page(0) == page, "the same page stays");
    }

    /// Tearing one of two tabs off still builds a window, registered under
    /// the id the model minted for it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh tearing_off_one_of_two_tabs_registers_the_new_window"]
    fn tearing_off_one_of_two_tabs_registers_the_new_window() {
        let (app, window) = seeded_window();
        window.create_tab(None);
        settle();
        let page = window
            .tab_view()
            .selected_page()
            .expect("the new tab's page");
        let tid = page
            .child()
            .downcast::<crate::tab::TabWidget>()
            .ok()
            .and_then(|t| t.tab_id())
            .expect("a modelled tab");

        let dest = drop_on_desktop(&window, &page);
        assert!(
            &dest != window.tab_view(),
            "an accepted tear-off gets a new view"
        );
        // libadwaita's attach into the returned view.
        window.tab_view().transfer_page(&page, &dest, 0);
        settle();

        assert!(unregistered_windows(&app).is_empty());
        let ws = app.workspace();
        let ws = ws.borrow();
        assert_eq!(ws.windows().len(), 2);
        let owner = ws
            .windows()
            .iter()
            .find(|w| w.tabs == vec![tid])
            .expect("the torn-off tab owns a window of its own")
            .id;
        let new_window = app.window_widget(owner).expect("registered");
        assert!(
            new_window.tab_view() == &dest,
            "registered with the dropped-on view"
        );
        assert_eq!(window.tab_view().n_pages(), 1);
    }

    /// A tab dragged by its chip and dropped on a pane of another tab leaves
    /// only the target's chip in the strip.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_tab_grafted_onto_a_pane_leaves_no_chip_behind"]
    fn a_tab_grafted_onto_a_pane_leaves_no_chip_behind() {
        let (app, window) = seeded_window();
        window.create_tab(None);
        settle();
        let source_page = window.tab_view().nth_page(1);
        let target = window
            .tab_view()
            .nth_page(0)
            .child()
            .downcast::<crate::tab::TabWidget>()
            .expect("a tab widget");
        window.select_tab_page_if_needed(&target);
        settle();
        let bar = window.tab_bar().expect("the tab bar");
        let chip = crate::tab_bar::adw_tab_of(&bar, &source_page).expect("the source chip");
        let terminal = target
            .terminal_for(target.focused_pane())
            .expect("target terminal");
        let tabs_before = app.workspace().borrow().windows()[0].tabs.len();
        assert_eq!(tabs_before, 2);

        let pump = |ms| crate::presenter::test_support::pump_for(Duration::from_millis(ms));
        crate::test_display::point_at(&chip);
        pump(300);
        crate::test_display::xdotool(&["mousedown", "1"]);
        pump(200);
        for _ in 0..2 {
            crate::test_display::xdotool(&["mousemove_relative", "--", "0", "12"]);
            pump(80);
        }
        let w = f64::from(terminal.width());
        let h = f64::from(terminal.height());
        for step in 1..=30 {
            let t = f64::from(step) / 30.0;
            crate::test_display::point_at_xy(&terminal, w * (0.2 + 0.7 * t), h * 0.5);
            pump(30);
        }
        pump(600);
        crate::test_display::xdotool(&["mouseup", "1"]);
        pump(2800);
        settle();

        assert_eq!(
            app.workspace().borrow().windows()[0].tabs.len(),
            1,
            "the drop grafted the tab"
        );
        let chips = crate::tab_bar::find_adw_tabs(bar.upcast_ref());
        let shown: Vec<_> = chips
            .iter()
            .map(|c| (c.is_mapped(), c.width(), c.is_child_visible()))
            .collect();
        assert_eq!(window.tab_view().n_pages(), 1);
        assert!(
            chips
                .iter()
                .filter(|c| c.is_mapped() && c.width() > 0)
                .count()
                <= 1,
            "a second chip is still drawn: {shown:?}"
        );
    }

    /// The first `AlertDialog` under any toplevel.
    fn open_alert() -> Option<adw::AlertDialog> {
        let mut pending: Vec<gtk4::Widget> = gtk4::Window::list_toplevels();
        while let Some(widget) = pending.pop() {
            if let Ok(alert) = widget.clone().downcast::<adw::AlertDialog>() {
                return Some(alert);
            }
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                pending.push(next);
            }
        }
        None
    }

    fn modelled(app: &crate::application::Application, wid: tililix_core::WindowId) -> bool {
        app.workspace()
            .borrow()
            .windows()
            .iter()
            .any(|w| w.id == wid)
    }

    /// A one-window app reading and saving its config under a scratch
    /// `XDG_CONFIG_HOME`, so neither the user's settings nor their file are
    /// involved; returns the config file's path too. Every pane it opens
    /// (the seed one included) runs `cat`, never the user's shell: no start-up
    /// output, no prompt, no title of its own, and never busy.
    fn scratch_window(name: &str) -> (crate::application::Application, Window, std::path::PathBuf) {
        scratch_window_running(name, idle_launch())
    }

    /// [`scratch_window`] whose seed pane runs `launch`.
    fn scratch_window_running(
        name: &str,
        launch: tililix_pty::Launch,
    ) -> (crate::application::Application, Window, std::path::PathBuf) {
        let home = std::env::temp_dir().join(format!("tililix-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let config_file = crate::config_watcher::config_path();
        assert!(config_file.starts_with(&home));
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let app = crate::application::Application::default();
        let mut config = app.config();
        let profile = config.default_profile.clone();
        config.profiles.entry(profile).or_default().shell = "cat".into();
        app.set_config_for_test(config);
        crate::cli_ops::open_window(
            &app,
            Some(crate::cli_ops::NewPane {
                profile: None,
                title: None,
                launch: launch.into(),
            }),
        );
        settle();
        let wid = app.workspace().borrow().windows()[0].id;
        let window = app.window_widget(wid).expect("seed window registered");
        (app, window, config_file)
    }

    /// `cat` with the terminal's echo off: prints nothing, holds the foreground itself.
    fn idle_launch() -> tililix_pty::Launch {
        let argv = ["sh", "-c", "stty -echo; exec cat"].map(std::ffi::OsString::from);
        tililix_pty::Launch::command(&argv, std::path::Path::new("/")).expect("sh is on PATH")
    }

    /// A pane in `dir` whose foreground job is `sleep 30`, behind a shell that
    /// runs it as a job of its own (`set -m`), the way an interactive shell does.
    /// Nothing is typed anywhere; the trailing builtin keeps `sh` from
    /// exec-ing the sleep over itself.
    fn busy_launch(dir: &str) -> tililix_pty::Launch {
        let argv = ["sh", "-c", "set -m; sleep 30; true"].map(std::ffi::OsString::from);
        tililix_pty::Launch::command(&argv, std::path::Path::new(dir)).expect("sh is on PATH")
    }

    /// Splits `tab`'s focused pane; the new pane runs [`busy_launch`] in `dir`.
    fn split_busy(tab: &crate::tab::TabWidget, dir: &str) {
        let pane = tab.focused_pane();
        tab.split_pane_at(
            pane,
            tililix_core::SplitDirection::Horizontal,
            None,
            None,
            Some(busy_launch(dir).into()),
        )
        .expect("the split");
        settle();
    }

    /// Waits until `terminal`'s foreground job is the `sleep` a [`busy_launch`] runs.
    fn wait_busy(terminal: &crate::terminal_widget::TerminalWidget) {
        assert!(
            pump_until(Duration::from_secs(20), || terminal
                .foreground_job()
                .is_some_and(|job| job.name.as_deref() == Some("sleep"))),
            "the pane never ran sleep"
        );
    }

    /// Every widget at or below `root`, depth first.
    fn descendants(root: &gtk4::Widget) -> Vec<gtk4::Widget> {
        let mut found = vec![root.clone()];
        let mut child = root.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            found.extend(descendants(&next));
        }
        found
    }

    /// The (title, subtitle) of each busy-pane row of `alert`, in order.
    fn busy_rows(alert: &adw::AlertDialog) -> Vec<(String, String)> {
        use libadwaita::prelude::{ActionRowExt, AlertDialogExt, PreferencesRowExt};
        alert
            .extra_child()
            .map(|extra| descendants(&extra))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|w| w.downcast::<adw::ActionRow>().ok())
            .map(|row| {
                assert!(!row.uses_markup(), "row text is shown as markup");
                (
                    row.title().to_string(),
                    row.subtitle().map(|s| s.to_string()).unwrap_or_default(),
                )
            })
            .collect()
    }

    /// The dialog's "Don't ask again" check.
    fn dont_ask_check(alert: &adw::AlertDialog) -> gtk4::CheckButton {
        use libadwaita::prelude::AlertDialogExt;
        alert
            .extra_child()
            .map(|extra| descendants(&extra))
            .unwrap_or_default()
            .into_iter()
            .find_map(|w| w.downcast::<gtk4::CheckButton>().ok())
            .expect("the Don't ask again check")
    }

    /// The open alert, asserting its heading.
    fn alert_headed(heading: &str) -> adw::AlertDialog {
        use libadwaita::prelude::AlertDialogExt;
        assert!(
            pump_until(WAIT, || open_alert().is_some()),
            "no {heading:?} alert"
        );
        let alert = open_alert().unwrap_or_else(|| panic!("no {heading:?} alert"));
        assert_eq!(alert.heading().as_deref(), Some(heading));
        alert
    }

    /// The first `adw::SwitchRow` titled `title` under any toplevel.
    fn switch_titled(title: &str) -> adw::SwitchRow {
        use libadwaita::prelude::PreferencesRowExt;
        let mut pending: Vec<gtk4::Widget> = gtk4::Window::list_toplevels();
        while let Some(widget) = pending.pop() {
            if let Some(row) = widget
                .downcast_ref::<adw::SwitchRow>()
                .filter(|r| r.title() == title)
            {
                return row.clone();
            }
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                pending.push(next);
            }
        }
        panic!("no {title:?} switch");
    }

    /// Clicks the dialog's own Close button: libadwaita closes the dialog,
    /// then emits the response.
    fn click_close(alert: &adw::AlertDialog) {
        let mut pending: Vec<gtk4::Widget> = vec![alert.clone().upcast()];
        let mut button = None;
        while let Some(widget) = pending.pop() {
            if let Some(b) = widget
                .downcast_ref::<gtk4::Button>()
                .filter(|b| b.label().as_deref() == Some("_Close"))
            {
                button = Some(b.clone());
                break;
            }
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                pending.push(next);
            }
        }
        button.expect("the dialog's Close button").emit_clicked();
        assert!(
            pump_until(WAIT, || open_alert().is_none()),
            "the dialog never closed"
        );
        // The response is delivered as the dialog goes.
        settle();
    }

    /// What Escape does: the dialog closes with its close response, Cancel.
    fn press_escape(alert: &adw::AlertDialog) {
        use libadwaita::prelude::AdwDialogExt;
        alert.close();
        assert!(
            pump_until(WAIT, || open_alert().is_none()),
            "the dialog never closed"
        );
        // The response is delivered as the dialog goes.
        settle();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_window_running_a_job_asks_before_closing"]
    fn a_window_running_a_job_asks_before_closing() {
        use libadwaita::prelude::AlertDialogExt;
        let (app, window, _) = scratch_window_running("close-window", busy_launch("/"));
        let wid = window.window_id().expect("registered");
        let tab = window.selected_tab().expect("seed tab");
        wait_busy(&tab.terminal_for(tab.focused_pane()).expect("seed terminal"));

        window.close();
        let alert = alert_headed("Close Window?");
        assert_eq!(alert.body(), "A process is still running.");
        let rows = busy_rows(&alert);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].0, "sleep");
        assert!(window.is_visible() && modelled(&app, wid));

        // A second close while it asks dismisses the dialog (libadwaita's
        // dialog host closes it, answering Cancel) and nothing else.
        window.close();
        settle();
        assert!(open_alert().is_none(), "the dialog is still up");
        assert!(window.is_visible() && modelled(&app, wid));
        assert_eq!(window.imp().close_gate.get(), CloseGate::Ask);

        window.close();
        click_close(&alert_headed("Close Window?"));
        assert!(!modelled(&app, wid), "the model still lists the window");
        assert!(app.window_widget(wid).is_none());
        assert!(!window.is_visible());
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_window_at_its_prompt_closes_without_asking"]
    fn a_window_at_its_prompt_closes_without_asking() {
        use crate::presenter::test_support::pump_until;
        let (app, window, _) = scratch_window("close-idle");
        let wid = window.window_id().expect("registered");
        assert!(
            pump_until(Duration::from_secs(10), || window.busy_panes().is_empty()),
            "the shell never reached its prompt"
        );
        window.close();
        settle();
        assert!(open_alert().is_none(), "an idle window asked");
        assert!(!modelled(&app, wid));
        assert!(!window.is_visible());
    }

    /// The close-pane action asks for a busy pane; closing the last pane,
    /// which takes the window, asks once, as a pane.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_busy_pane_closed_by_its_action_asks_once"]
    fn a_busy_pane_closed_by_its_action_asks_once() {
        let (app, window, _) = scratch_window_running("close-pane", busy_launch("/"));
        let wid = window.window_id().expect("registered");
        let tab = window.selected_tab().expect("seed tab");
        split_busy(&tab, "/");
        assert_eq!(tab.pane_count(), 2);
        wait_busy(
            &tab.terminal_for(tab.focused_pane())
                .expect("split terminal"),
        );

        tab.activate_action("terminal.close", None)
            .expect("the close-pane action");
        press_escape(&alert_headed("Close Pane?"));
        assert_eq!(tab.pane_count(), 2, "Cancel kept the pane");

        tab.activate_action("terminal.close", None)
            .expect("the close-pane action");
        click_close(&alert_headed("Close Pane?"));
        settle();
        assert_eq!(tab.pane_count(), 1, "Close closed the pane");
        assert!(open_alert().is_none());
        assert!(window.is_visible() && modelled(&app, wid));

        wait_busy(&tab.terminal_for(tab.focused_pane()).expect("last terminal"));
        tab.activate_action("terminal.close", None)
            .expect("the close-pane action");
        click_close(&alert_headed("Close Pane?"));
        settle();
        assert!(open_alert().is_none(), "the window's close asked again");
        assert!(!modelled(&app, wid), "the last pane took the window");
        assert!(!window.is_visible());
    }

    /// A busy tab's close (its close button's `close_page`, then the
    /// close-tab action) asks: Cancel keeps the tab, Close removes it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_busy_tab_closed_by_its_button_asks_first"]
    fn a_busy_tab_closed_by_its_button_asks_first() {
        let (app, window, _) = scratch_window("close-tab");
        let wid = window.window_id().expect("registered");
        window.create_tab(None);
        settle();
        assert_eq!(window.tab_view().n_pages(), 2);
        let tab = window.selected_tab().expect("the new tab");
        let tid = tab.tab_id().expect("modelled tab");
        split_busy(&tab, "/");
        wait_busy(&tab.terminal_for(tab.focused_pane()).expect("tab terminal"));
        let page = window.tab_view().page(&tab);

        window.tab_view().close_page(&page);
        press_escape(&alert_headed("Close Tab?"));
        assert_eq!(window.tab_view().n_pages(), 2, "Cancel kept the tab");
        assert!(app.workspace().borrow().tab(tid).is_some());

        WidgetExt::activate_action(&window, "win.close-tab", None).expect("the close-tab action");
        click_close(&alert_headed("Close Tab?"));
        settle();
        assert_eq!(window.tab_view().n_pages(), 1, "Close removed the tab");
        assert!(app.workspace().borrow().tab(tid).is_none());
        assert!(open_alert().is_none());
        assert!(window.is_visible() && modelled(&app, wid));
    }

    /// "Don't ask again" with Close turns the preference off and saves it;
    /// with it off, a busy close asks nothing.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh dont_ask_again_turns_the_question_off"]
    fn dont_ask_again_turns_the_question_off() {
        use crate::presenter::test_support::pump_until;
        let (app, window, config_file) = scratch_window_running("close-dont-ask", busy_launch("/"));
        let tab = window.selected_tab().expect("seed tab");
        split_busy(&tab, "/");
        split_busy(&tab, "/");
        assert_eq!(tab.pane_count(), 3);

        // Preferences stays open meanwhile: its switch must follow.
        crate::preferences::show_preferences(&window);
        settle();
        let switch = switch_titled("Confirm Closing Running Processes");
        assert!(switch.is_active());

        wait_busy(&tab.terminal_for(tab.focused_pane()).expect("a terminal"));
        tab.activate_action("terminal.close", None)
            .expect("the close-pane action");
        let alert = alert_headed("Close Pane?");
        dont_ask_check(&alert).set_active(true);
        click_close(&alert);
        assert_eq!(tab.pane_count(), 2);
        assert!(!app.config().behavior.prompt_on_close_process);
        assert!(
            !switch.is_active(),
            "the open Preferences switch did not follow"
        );
        assert!(
            pump_until(Duration::from_secs(5), || std::fs::read_to_string(
                &config_file
            )
            .is_ok_and(|t| t.contains("prompt_on_close_process = false"))),
            "the preference was not saved"
        );

        wait_busy(&tab.terminal_for(tab.focused_pane()).expect("a terminal"));
        tab.activate_action("terminal.close", None)
            .expect("the close-pane action");
        settle();
        assert!(open_alert().is_none(), "asked with the preference off");
        assert_eq!(tab.pane_count(), 1);
    }

    /// Opens a second tab in `window` and waits until no pane runs a job.
    fn two_idle_tabs(window: &Window) {
        use crate::presenter::test_support::pump_until;
        window.create_tab(None);
        settle();
        assert_eq!(window.tab_view().n_pages(), 2);
        assert!(
            pump_until(Duration::from_secs(10), || window.busy_panes().is_empty()),
            "a shell never reached its prompt"
        );
    }

    /// An idle window of two tabs asks (Cancel keeps it, Close closes it),
    /// and its "Don't ask again" turns off only the several-tabs question.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh an_idle_window_with_two_tabs_asks_before_closing"]
    fn an_idle_window_with_two_tabs_asks_before_closing() {
        use libadwaita::prelude::AlertDialogExt;
        let (app, window, _) = scratch_window("close-two-tabs");
        let wid = window.window_id().expect("registered");
        two_idle_tabs(&window);

        window.close();
        let alert = alert_headed("Close Window?");
        assert_eq!(alert.body(), "This window has 2 tabs open.");
        assert!(busy_rows(&alert).is_empty(), "nothing runs, so no list");
        press_escape(&alert);
        assert!(
            window.is_visible() && modelled(&app, wid),
            "Cancel kept the window"
        );
        assert_eq!(window.tab_view().n_pages(), 2);

        window.close();
        let alert = alert_headed("Close Window?");
        dont_ask_check(&alert).set_active(true);
        click_close(&alert);
        assert!(!modelled(&app, wid), "Close closed the window");
        assert!(!window.is_visible());
        let behavior = app.config().behavior;
        assert!(!behavior.prompt_on_close_multiple_tabs);
        assert!(
            behavior.prompt_on_close_process,
            "only the asked question went off"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh two_tabs_close_at_once_with_their_question_off"]
    fn two_tabs_close_at_once_with_their_question_off() {
        let (app, window, _) = scratch_window("close-two-tabs-off");
        let wid = window.window_id().expect("registered");
        let mut config = app.config();
        config.behavior.prompt_on_close_multiple_tabs = false;
        app.set_config_for_test(config);
        two_idle_tabs(&window);

        window.close();
        settle();
        assert!(open_alert().is_none(), "asked with the question off");
        assert!(!modelled(&app, wid));
        assert!(!window.is_visible());
    }

    /// A busy window of two tabs asks once, the running-jobs question
    /// naming the tab count too.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_busy_window_with_two_tabs_asks_once"]
    fn a_busy_window_with_two_tabs_asks_once() {
        use libadwaita::prelude::AlertDialogExt;
        let (app, window, _) = scratch_window("close-two-tabs-busy");
        let wid = window.window_id().expect("registered");
        two_idle_tabs(&window);
        let tab = window.selected_tab().expect("a tab");
        split_busy(&tab, "/");
        wait_busy(&tab.terminal_for(tab.focused_pane()).expect("a terminal"));

        window.close();
        let alert = alert_headed("Close Window?");
        assert_eq!(alert.body(), "A process is still running.");
        let rows = busy_rows(&alert);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].0, "sleep");
        click_close(&alert);
        assert!(open_alert().is_none(), "a second question followed");
        assert!(!modelled(&app, wid));
        assert!(!window.is_visible());
    }

    /// Two busy panes in different directories give two rows, each with its
    /// own directory, in layout order.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh each_busy_pane_gets_its_own_row"]
    fn each_busy_pane_gets_its_own_row() {
        use libadwaita::prelude::AlertDialogExt;
        let (_app, window, _) = scratch_window_running("close-rows", busy_launch("/tmp"));
        let tab = window.selected_tab().expect("seed tab");
        let first = tab.terminal_for(tab.focused_pane()).expect("seed terminal");
        split_busy(&tab, "/");
        let second = tab
            .terminal_for(tab.focused_pane())
            .expect("split terminal");
        wait_busy(&first);
        wait_busy(&second);

        window.close();
        let alert = alert_headed("Close Window?");
        assert_eq!(alert.body(), "Some processes are still running.");
        assert_eq!(
            busy_rows(&alert),
            [
                ("sleep".to_owned(), "/tmp".to_owned()),
                ("sleep".to_owned(), "/".to_owned()),
            ]
        );
    }

    /// Next on the last tab goes to the first, previous on the first goes to
    /// the last; the tab view's own `select_*_page` stop at the ends.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh next_and_prev_tab_wrap_at_the_ends"]
    fn next_and_prev_tab_wrap_at_the_ends() {
        let (_app, window, _wid) = three_tab_window("wrap-ends");
        run_action(&window, "win.next-tab");
        assert_eq!(selected_index(&window), 0, "next on the last tab wraps");
        run_action(&window, "win.prev-tab");
        assert_eq!(
            selected_index(&window),
            2,
            "previous on the first tab wraps"
        );
        run_action(&window, "win.prev-tab");
        assert_eq!(selected_index(&window), 1);
        run_action(&window, "win.next-tab");
        assert_eq!(selected_index(&window), 2, "inside the bar nothing changes");
    }

    #[test]
    fn wrapped_index_wraps_both_ways() {
        assert_eq!(wrapped_index(2, 3, true), 0);
        assert_eq!(wrapped_index(0, 3, false), 2);
        assert_eq!(wrapped_index(1, 3, true), 2);
        assert_eq!(wrapped_index(1, 3, false), 0);
        assert_eq!(wrapped_index(0, 1, true), 0);
    }

    /// With Ctrl held, two steps move the candidate to the third most recent
    /// tab without touching the selection; the release commits it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh cycle_steps_leave_the_selection_until_the_commit"]
    fn cycle_steps_leave_the_selection_until_the_commit() {
        let (app, window, wid) = three_tab_window("cycle-steps");
        let tabs = model_of(&app, wid).tabs.clone();
        window.imp().held_mods.set(tililix_core::KeyModifiers::CTRL);

        run_action(&window, "win.cycle-tabs");
        let model = model_of(&app, wid);
        assert_eq!(model.cycle_candidate(), Some(tabs[1]));
        assert_eq!(model.active, tabs[2], "the active tab holds");
        assert_eq!(selected_index(&window), 2, "and so does the page");

        // Every real press records the held modifiers again before its action.
        window.imp().held_mods.set(tililix_core::KeyModifiers::CTRL);
        run_action(&window, "win.cycle-tabs");
        let model = model_of(&app, wid);
        assert_eq!(model.cycle_candidate(), Some(tabs[0]));
        assert_eq!(selected_index(&window), 2);

        window.observe_key_release(gdk4::Key::Control_L);
        settle();
        let model = model_of(&app, wid);
        assert!(!model.is_cycling());
        assert_eq!(model.active, tabs[0]);
        assert_eq!(
            model.recent()[0],
            tabs[0],
            "the candidate moved to the front"
        );
        assert_eq!(selected_index(&window), 0, "the commit selected its page");
    }

    /// Without a held modifier (D-Bus, menu, bare binding) the step is a
    /// quick tap: it commits at once and the tab becomes the most recent.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh cycle_without_a_modifier_is_a_quick_tap"]
    fn cycle_without_a_modifier_is_a_quick_tap() {
        let (app, window, wid) = three_tab_window("cycle-tap");
        let tabs = model_of(&app, wid).tabs.clone();

        run_action(&window, "win.cycle-tabs");
        let model = model_of(&app, wid);
        assert_eq!(model.active, tabs[1]);
        assert!(!model.is_cycling());
        assert_eq!(model.recent()[..2], [tabs[1], tabs[2]]);
        assert_eq!(selected_index(&window), 1);
        assert!(
            !window.imp().switcher.is_shown(),
            "a tap never shows the card"
        );

        run_action(&window, "win.cycle-tabs");
        assert_eq!(model_of(&app, wid).active, tabs[2], "a tap flips back");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh cycle_in_two_tabs_flips_at_once_without_a_card"]
    fn cycle_in_two_tabs_flips_at_once_without_a_card() {
        let (app, window, _) = scratch_window("cycle-two");
        window.create_tab(None);
        settle();
        let wid = window.window_id().expect("registered");
        let tabs = model_of(&app, wid).tabs.clone();
        assert_eq!(model_of(&app, wid).active, tabs[1]);

        for expected in [tabs[0], tabs[1]] {
            window.imp().held_mods.set(tililix_core::KeyModifiers::CTRL);
            run_action(&window, "win.cycle-tabs");
            settle();
            let model = model_of(&app, wid);
            assert_eq!(model.active, expected, "each held press flips at once");
            assert!(!model.is_cycling());
            assert_eq!(
                window.imp().cycle_mods.get(),
                tililix_core::KeyModifiers::NONE
            );
            assert!(!window.imp().switcher.is_shown(), "no card for two tabs");
        }
    }

    /// With the setting off the action is `win.next-tab`: tab-bar order,
    /// wrapping, no cycle.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh cycle_action_follows_tab_bar_order_when_the_setting_is_off"]
    fn cycle_action_follows_tab_bar_order_when_the_setting_is_off() {
        let (app, window, wid) = three_tab_window("cycle-off");
        let mut config = app.config();
        config.behavior.cycle_tabs_by_recent_use = false;
        app.set_config_for_test(config);
        let tabs = model_of(&app, wid).tabs.clone();
        window.imp().held_mods.set(tililix_core::KeyModifiers::CTRL);

        run_action(&window, "win.cycle-tabs");
        let model = model_of(&app, wid);
        assert_eq!(model.active, tabs[0], "last tab + next wraps to the first");
        assert!(!model.is_cycling());
        assert!(!window.imp().switcher.is_shown());
        run_action(&window, "win.cycle-tabs");
        assert_eq!(model_of(&app, wid).active, tabs[1]);
    }

    /// Starts a Ctrl cycle one step in, on a three-tab window.
    fn cycling_window(
        name: &str,
    ) -> (
        crate::application::Application,
        Window,
        tililix_core::WindowId,
    ) {
        let (app, window, wid) = three_tab_window(name);
        window.imp().held_mods.set(tililix_core::KeyModifiers::CTRL);
        run_action(&window, "win.cycle-tabs");
        assert!(model_of(&app, wid).is_cycling());
        (app, window, wid)
    }

    /// Releasing Ctrl commits the cycle; another modifier's release does not.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_observer_commits_the_cycle_on_the_ctrl_release"]
    fn the_observer_commits_the_cycle_on_the_ctrl_release() {
        let (app, window, wid) = cycling_window("observe-release");
        let candidate = model_of(&app, wid).cycle_candidate().expect("cycling");
        window.observe_key_release(gdk4::Key::Alt_L);
        window.observe_key_release(gdk4::Key::Shift_L);
        assert!(
            model_of(&app, wid).is_cycling(),
            "Alt and Shift do not hold it"
        );
        window.observe_key_release(gdk4::Key::Control_L);
        settle();
        let model = model_of(&app, wid);
        assert!(!model.is_cycling());
        assert_eq!(model.active, candidate);
        assert_eq!(model.recent()[0], candidate);
        assert_eq!(
            window.imp().cycle_mods.get(),
            tililix_core::KeyModifiers::NONE
        );
    }

    /// Modifier presses and the cycle key's own repeat keep the cycle and
    /// are left alone; Escape cancels and is taken; another key cancels and
    /// goes on.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_observer_cancels_on_escape_and_other_keys"]
    fn the_observer_cancels_on_escape_and_other_keys() {
        use glib::Propagation::{Proceed, Stop};
        let (app, window, wid) = cycling_window("observe-press");
        let before = model_of(&app, wid);
        let ctrl = gdk4::ModifierType::CONTROL_MASK;
        assert_eq!(
            window.observe_key_press(gdk4::Key::Shift_L, ctrl, None),
            Proceed
        );
        assert_eq!(
            window.observe_key_press(gdk4::Key::Tab, ctrl, Some("win.cycle-tabs")),
            Proceed
        );
        assert!(model_of(&app, wid).is_cycling(), "repeat of the cycle key");

        assert_eq!(
            window.observe_key_press(gdk4::Key::Escape, ctrl, None),
            Stop
        );
        let model = model_of(&app, wid);
        assert!(!model.is_cycling());
        assert_eq!(model.active, before.active, "nothing changed");
        assert_eq!(model.recent(), before.recent());
        assert_eq!(selected_index(&window), 2);
        assert!(!window.imp().switcher.is_shown());
        assert_eq!(
            window.observe_key_press(gdk4::Key::Escape, ctrl, None),
            Proceed,
            "outside a cycle Escape belongs to the terminal"
        );

        window.imp().held_mods.set(tililix_core::KeyModifiers::CTRL);
        run_action(&window, "win.cycle-tabs");
        assert!(model_of(&app, wid).is_cycling());
        assert_eq!(window.observe_key_press(gdk4::Key::a, ctrl, None), Proceed);
        assert!(!model_of(&app, wid).is_cycling(), "another key cancels");
        assert_eq!(model_of(&app, wid).active, before.active);
    }

    /// Down, Right, Up and Left walk the candidate and are taken; Home and
    /// End jump to the first and last row; Return commits at once.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh switcher_keys_walk_jump_and_commit"]
    fn switcher_keys_walk_jump_and_commit() {
        use glib::Propagation::Stop;
        let (app, window, wid) = three_tab_window("switcher-keys");
        let tabs = model_of(&app, wid).tabs.clone();
        let candidate = || model_of(&app, wid).cycle_candidate();
        // Whatever modifiers are held, Shift included.
        let mods = gdk4::ModifierType::CONTROL_MASK | gdk4::ModifierType::SHIFT_MASK;
        let press = |key| window.observe_key_press(key, mods, Some("win.new-tab"));
        step_with_ctrl(&window);
        assert_eq!(candidate(), Some(tabs[1]));
        assert_eq!(press(gdk4::Key::Down), Stop);
        assert_eq!(candidate(), Some(tabs[0]));
        assert_eq!(press(gdk4::Key::Right), Stop);
        assert_eq!(candidate(), Some(tabs[2]), "wraps to the active tab");
        assert_eq!(press(gdk4::Key::Up), Stop);
        assert_eq!(candidate(), Some(tabs[0]));
        assert_eq!(press(gdk4::Key::Left), Stop);
        assert_eq!(candidate(), Some(tabs[1]));
        assert_eq!(press(gdk4::Key::End), Stop);
        assert_eq!(candidate(), Some(tabs[0]), "the last row");
        assert_eq!(press(gdk4::Key::Home), Stop);
        assert_eq!(candidate(), Some(tabs[2]), "the first row");
        assert!(window.imp().switcher.is_shown());
        assert_eq!(window.imp().switcher.candidate(), Some(0));
        press(gdk4::Key::End);
        assert_eq!(selected_index(&window), 2, "nothing selected before Enter");

        assert_eq!(press(gdk4::Key::Return), Stop);
        settle();
        let model = model_of(&app, wid);
        assert!(!model.is_cycling());
        assert_eq!(model.active, tabs[0]);
        assert_eq!(selected_index(&window), 0);
        assert!(!window.imp().switcher.is_shown());
    }

    /// Clicking a row selects that row's tab at once, Ctrl still held.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_card_row_click_commits_that_tab"]
    fn a_card_row_click_commits_that_tab() {
        let (app, window, wid) = three_tab_window("switcher-click");
        let tabs = model_of(&app, wid).tabs.clone();
        step_with_ctrl(&window);
        step_with_ctrl(&window);
        let card = window.imp().switcher.clone();
        assert!(card.is_shown());
        // The history is t2, t1, t0: row 1 is t1. The pointer's row, not the
        // candidate, is what a click names.
        card.activate_row_for_test(1);
        settle();
        let model = model_of(&app, wid);
        assert!(!model.is_cycling());
        assert_eq!(model.active, tabs[1]);
        assert_eq!(selected_index(&window), 1);
        assert!(!card.is_shown());
        assert_eq!(
            window.imp().cycle_mods.get(),
            tililix_core::KeyModifiers::NONE
        );
    }

    /// While cycling, `win.prev-tab` steps the candidate back (wrapping) and
    /// is taken; outside a cycle it moves left in the tab bar.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh prev_tab_steps_back_while_cycling"]
    fn prev_tab_steps_back_while_cycling() {
        use glib::Propagation::{Proceed, Stop};
        let (app, window, wid) = three_tab_window("cycle-back");
        let tabs = model_of(&app, wid).tabs.clone();
        let ctrl = gdk4::ModifierType::CONTROL_MASK;
        let ctrl_shift = ctrl | gdk4::ModifierType::SHIFT_MASK;
        for _ in 0..2 {
            window.imp().held_mods.set(tililix_core::KeyModifiers::CTRL);
            run_action(&window, "win.cycle-tabs");
        }
        assert_eq!(model_of(&app, wid).cycle_candidate(), Some(tabs[0]));
        let back = window.observe_key_press(gdk4::Key::Tab, ctrl_shift, Some("win.prev-tab"));
        assert_eq!(back, Stop);
        assert_eq!(model_of(&app, wid).cycle_candidate(), Some(tabs[1]));
        let back = window.observe_key_press(gdk4::Key::Tab, ctrl_shift, Some("win.prev-tab"));
        assert_eq!(back, Stop);
        let back = window.observe_key_press(gdk4::Key::Tab, ctrl_shift, Some("win.prev-tab"));
        assert_eq!(back, Stop);
        assert_eq!(
            model_of(&app, wid).cycle_candidate(),
            Some(tabs[0]),
            "stepping back past the active tab wraps to the oldest"
        );
        assert_eq!(selected_index(&window), 2);

        window.cancel_recent_cycle();
        assert_eq!(
            window.observe_key_press(gdk4::Key::Tab, ctrl_shift, Some("win.prev-tab")),
            Proceed,
            "outside a cycle the key goes on to its action"
        );
        run_action(&window, "win.prev-tab");
        assert_eq!(selected_index(&window), 1, "tab-bar order outside a cycle");
    }

    /// The observer is one capture-phase key controller, so it runs before
    /// the focused terminal sees a press or a release.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_window_has_one_capture_phase_key_observer"]
    fn the_window_has_one_capture_phase_key_observer() {
        /// Capture-phase key controllers on `widget`.
        fn capture_keys(widget: &impl IsA<gtk4::Widget>) -> usize {
            let controllers = widget.observe_controllers();
            (0..controllers.n_items())
                .filter_map(|i| {
                    controllers
                        .item(i)
                        .and_then(|c| c.downcast::<gtk4::EventControllerKey>().ok())
                })
                .filter(|c| c.propagation_phase() == gtk4::PropagationPhase::Capture)
                .count()
        }
        let (_app, window, _wid) = three_tab_window("observe-capture");
        // GtkWindow keeps a capture controller of its own; ours is the extra one.
        let baseline = capture_keys(&gtk4::Window::new());
        assert_eq!(capture_keys(&window), baseline + 1);
    }

    /// A reload can unbind or switch off the cycle's key; the cycle is
    /// cancelled on every window instead of waiting for a release that may never match.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_keybind_reload_cancels_the_running_cycle"]
    fn a_keybind_reload_cancels_the_running_cycle() {
        let (app, window, wid) = cycling_window("cycle-reload");
        let active = model_of(&app, wid).active;
        let config = app.config();
        app.apply_config_changes(&config, tililix_core::ConfigChange::KEYBINDINGS);
        let model = model_of(&app, wid);
        assert!(!model.is_cycling());
        assert_eq!(model.active, active, "a reload cancels");
        assert_eq!(selected_index(&window), 2);
        crate::keybinds::reload_keybinds(&std::collections::HashMap::new());
    }

    /// The tab view's built-in switching shortcuts would pre-empt the keybind
    /// table; the ones we have no action for stay.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_tab_view_leaves_ctrl_tab_to_the_keybind_table"]
    fn the_tab_view_leaves_ctrl_tab_to_the_keybind_table() {
        use adw::TabViewShortcuts as S;
        let (_app, window, _wid) = three_tab_window("tab-view-shortcuts");
        let shortcuts = window.tab_view().shortcuts();
        for owned in [
            S::CONTROL_TAB,
            S::CONTROL_SHIFT_TAB,
            S::CONTROL_PAGE_UP,
            S::CONTROL_PAGE_DOWN,
            S::CONTROL_HOME,
            S::CONTROL_END,
            S::ALT_DIGITS,
        ] {
            assert!(!shortcuts.intersects(owned), "{owned:?} must be removed");
        }
        for kept in [
            S::ALT_ZERO,
            S::CONTROL_SHIFT_PAGE_UP,
            S::CONTROL_SHIFT_PAGE_DOWN,
            S::CONTROL_SHIFT_HOME,
            S::CONTROL_SHIFT_END,
        ] {
            assert!(shortcuts.contains(kept), "{kept:?} must stay");
        }
    }

    /// A held-modifier record is used once: a later activation without a key
    /// is a quick tap, not a cycle waiting for a release that never comes.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_cycle_consumes_the_held_modifiers"]
    fn a_cycle_consumes_the_held_modifiers() {
        let (app, window, wid) = three_tab_window("cycle-consume");
        window.imp().held_mods.set(tililix_core::KeyModifiers::CTRL);
        run_action(&window, "win.cycle-tabs");
        assert!(model_of(&app, wid).is_cycling());
        window.commit_recent_cycle();

        run_action(&window, "win.cycle-tabs");
        let model = model_of(&app, wid);
        assert!(!model.is_cycling(), "no key held: a quick tap");
        assert_eq!(model.recent()[0], model.active, "history committed");
    }

    /// Runs one cycle step as if Ctrl were held.
    fn step_with_ctrl(window: &Window) {
        window.imp().held_mods.set(tililix_core::KeyModifiers::CTRL);
        run_action(window, "win.cycle-tabs");
    }

    /// The card is not shown for a tap, shows on the second step listing the
    /// history by page title with the candidate highlighted, and hides on a
    /// commit or a cancel.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_card_shows_on_the_second_step_and_hides_at_the_end"]
    fn the_card_shows_on_the_second_step_and_hides_at_the_end() {
        let (app, window, wid) = three_tab_window("card-second");
        let model = model_of(&app, wid);
        let title_of = |tid| {
            let tab = app.tab_widget(tid).expect("tab widget");
            page_of_view(window.tab_view(), tab.upcast_ref())
                .expect("page")
                .title()
                .to_string()
        };
        let history: Vec<String> = model.recent().iter().map(|&t| title_of(t)).collect();
        let card = window.imp().switcher.clone();

        step_with_ctrl(&window);
        assert!(!card.is_shown(), "the first step waits for the delay");
        step_with_ctrl(&window);
        assert!(card.is_shown());
        assert_eq!(card.titles(), history);
        assert_eq!(card.candidate(), Some(2));
        step_with_ctrl(&window);
        assert_eq!(card.candidate(), Some(0), "the highlight follows the wrap");

        window.observe_key_release(gdk4::Key::Control_L);
        settle();
        assert!(!card.is_shown(), "a commit hides it");

        step_with_ctrl(&window);
        step_with_ctrl(&window);
        assert!(card.is_shown());
        window.observe_key_press(gdk4::Key::Escape, gdk4::ModifierType::CONTROL_MASK, None);
        assert!(!card.is_shown(), "a cancel hides it");
    }

    /// One step alone shows the card after the delay, not before.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_card_shows_after_the_delay_on_a_lone_step"]
    fn the_card_shows_after_the_delay_on_a_lone_step() {
        let (_app, window, _wid) = three_tab_window("card-delay");
        let card = window.imp().switcher.clone();
        step_with_ctrl(&window);
        assert!(!card.is_shown());
        assert!(
            pump_until(WAIT, || card.is_shown()),
            "still cycling after the delay"
        );
        assert_eq!(card.candidate(), Some(1));
    }

    /// A cycle that ends before the delay leaves no card behind.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_delay_is_dropped_when_the_cycle_ends_first"]
    fn the_delay_is_dropped_when_the_cycle_ends_first() {
        let (_app, window, _wid) = three_tab_window("card-timer");
        let card = window.imp().switcher.clone();
        step_with_ctrl(&window);
        assert!(window.imp().switcher_timer.borrow().is_some());
        window.observe_key_release(gdk4::Key::Control_L);
        assert!(window.imp().switcher_timer.borrow().is_none());
        settle();
        assert!(!card.is_shown(), "the delay must not show a finished cycle");
    }

    /// After a cycle the core ended itself, the window forgot it: card
    /// hidden, no modifiers recorded, Escape not taken any more.
    fn assert_cycle_forgotten(window: &Window) {
        use glib::Propagation::Proceed;
        assert!(!window.imp().switcher.is_shown(), "the card is hidden");
        assert!(window.imp().switcher_timer.borrow().is_none());
        assert_eq!(
            window.imp().cycle_mods.get(),
            tililix_core::KeyModifiers::NONE
        );
        let escape =
            window.observe_key_press(gdk4::Key::Escape, gdk4::ModifierType::CONTROL_MASK, None);
        assert_eq!(escape, Proceed, "Escape belongs to the terminal again");
    }

    /// Closing a tab mid-cycle cancels it in the core; the window follows.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh closing_a_tab_mid_cycle_ends_it_in_the_window"]
    fn closing_a_tab_mid_cycle_ends_it_in_the_window() {
        let (app, window, wid) = three_tab_window("cycle-close");
        step_with_ctrl(&window);
        step_with_ctrl(&window);
        assert!(window.imp().switcher.is_shown());
        let tabs = model_of(&app, wid).tabs.clone();
        let summary = app.workspace().borrow_mut().close_tab(tabs[0]);
        crate::reconcile::apply(&app, &summary.expect("close"));
        settle();
        assert!(!model_of(&app, wid).is_cycling());
        assert_cycle_forgotten(&window);
    }

    /// Selecting another page mid-cycle (a click on a tab) does the same.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh selecting_a_page_mid_cycle_ends_it_in_the_window"]
    fn selecting_a_page_mid_cycle_ends_it_in_the_window() {
        let (app, window, wid) = three_tab_window("cycle-click");
        step_with_ctrl(&window);
        step_with_ctrl(&window);
        assert!(window.imp().switcher.is_shown());
        let view = window.tab_view();
        view.set_selected_page(&view.nth_page(1));
        settle();
        let model = model_of(&app, wid);
        assert!(!model.is_cycling());
        assert_eq!(model.active, model.tabs[1]);
        assert_cycle_forgotten(&window);
    }

    /// A page's indicator (a bell, activity) shows on its card row too.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_card_rows_show_the_tab_indicator"]
    fn the_card_rows_show_the_tab_indicator() {
        let (app, window, wid) = three_tab_window("card-indicator");
        let model = model_of(&app, wid);
        let older = app.tab_widget(model.recent()[1]).expect("tab widget");
        page_of_view(window.tab_view(), older.upcast_ref())
            .expect("page")
            .set_indicator_icon(Some(&gio::ThemedIcon::new("dialog-warning-symbolic")));
        step_with_ctrl(&window);
        step_with_ctrl(&window);
        let card = window.imp().switcher.clone();
        assert!(card.row_has_icon(1));
        assert!(!card.row_has_icon(0));
    }

    /// Terminals and the find card run bound shortcuts themselves; other
    /// focus, such as the tab view, leaves them to the window.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh focus_dispatches_keys_only_in_a_terminal"]
    fn focus_dispatches_keys_only_in_a_terminal() {
        let (_app, window, _wid) = three_tab_window("keys-outside");
        window.present();
        settle();
        let tab = window.selected_tab().expect("a selected tab");
        let terminal = tab
            .terminal_for(tab.focused_pane())
            .expect("the focused terminal");
        terminal.grab_focus();
        settle();
        assert!(window.focus_dispatches_keys());
        window.tab_view().set_focusable(true);
        assert!(window.tab_view().grab_focus());
        settle();
        assert!(!window.focus_dispatches_keys());
    }

    /// With the focus on the tab view, a tab key reaches the window's own
    /// capture controller, which runs the bound action once.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh tab_keys_work_with_the_focus_outside_a_terminal"]
    fn tab_keys_work_with_the_focus_outside_a_terminal() {
        let (app, window, wid) = three_tab_window("keys-outside-send");
        window.present();
        settle();
        window.tab_view().set_focusable(true);
        assert!(window.tab_view().grab_focus());
        settle();
        assert!(!window.focus_dispatches_keys());
        // The press goes to the window's capture controllers: the one the
        // window installed answers true (event taken) for a tab key.
        let send = |key: gdk4::Key, mods: gdk4::ModifierType| {
            use glib::translate::IntoGlib;
            let controllers = window.observe_controllers();
            let taken = (0..controllers.n_items())
                .filter_map(|i| {
                    controllers
                        .item(i)
                        .and_then(|c| c.downcast::<gtk4::EventControllerKey>().ok())
                })
                .filter(|c| c.propagation_phase() == gtk4::PropagationPhase::Capture)
                .any(|c| c.emit_by_name::<bool>("key-pressed", &[&key.into_glib(), &0u32, &mods]));
            assert!(taken, "the window took the key");
            settle();
        };
        let ctrl = gdk4::ModifierType::CONTROL_MASK;
        send(gdk4::Key::Page_Down, ctrl);
        assert_eq!(
            selected_index(&window),
            0,
            "Ctrl+PageDown wraps from the last tab"
        );
        window.tab_view().set_focusable(true);
        assert!(window.tab_view().grab_focus());
        settle();
        send(gdk4::Key::Tab, ctrl);
        let model = model_of(&app, wid);
        assert_eq!(
            model.cycle_candidate(),
            Some(model.tabs[2]),
            "Ctrl+Tab picks the tab used before"
        );
        window.observe_key_release(gdk4::Key::Control_L);
        settle();
        let model = model_of(&app, wid);
        assert_eq!(model.active, model.tabs[2], "the release selects it");
    }
}
