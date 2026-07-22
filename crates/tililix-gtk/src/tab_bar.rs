//! Custom tab bar widget for Tililix.
//!
//! Replaces `adw::TabBar` with a fully controlled horizontal box of
//! tab buttons. Syncs with `adw::TabView` via GObject signals.

mod imp {
    use std::cell::RefCell;

    use glib::subclass::prelude::*;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;

    /// Inner implementation for [`super::TililixTabBar`].
    pub struct TililixTabBar {
        /// The backing TabView page model.
        pub(super) tab_view: RefCell<Option<libadwaita::TabView>>,
        /// The "+" button (always last child).
        pub(super) plus_button: gtk4::Button,
        /// Per-tab widget registry — persistent across incremental mutations.
        pub(super) tab_widgets: RefCell<Vec<super::TabEntry>>,
        /// TabView-level signal handlers (disconnected on set_view(None)).
        pub(super) view_signals: RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>,
        /// Bar-level drop controller (removed on set_view(None) to avoid accumulation).
        pub(super) bar_drop_controller: RefCell<Option<gtk4::DropTargetAsync>>,
        /// Current drag insertion index for glide animation (-1 = none).
        pub(super) drag_insert_idx: std::cell::Cell<i32>,
    }

    impl Default for TililixTabBar {
        fn default() -> Self {
            Self {
                tab_view: RefCell::new(None),
                plus_button: gtk4::Button::with_label("+"),
                tab_widgets: RefCell::new(Vec::new()),
                view_signals: RefCell::new(Vec::new()),
                bar_drop_controller: RefCell::new(None),
                drag_insert_idx: std::cell::Cell::new(-1),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TililixTabBar {
        const NAME: &'static str = "TililixTabBar";
        type Type = super::TililixTabBar;
        type ParentType = gtk4::Box;
    }

    impl ObjectImpl for TililixTabBar {
        fn constructed(&self) {
            self.parent_constructed();

            let bar = self.obj();
            bar.set_orientation(gtk4::Orientation::Horizontal);
            bar.set_spacing(2);

            self.plus_button.set_tooltip_text(Some("New Session"));
            self.plus_button.add_css_class("flat");
            self.plus_button.add_css_class("tililix-tab-new");
            self.plus_button.set_action_name(Some("win.new-session"));

            bar.append(&self.plus_button);
        }

        fn dispose(&self) {
            // Disconnect all per-tab signals.
            for entry in self.tab_widgets.borrow_mut().drain(..) {
                for (obj, id) in entry.signals {
                    obj.disconnect(id);
                }
            }
            // Disconnect all TabView-level signals.
            for (obj, id) in self.view_signals.borrow_mut().drain(..) {
                obj.disconnect(id);
            }
        }
    }

    impl WidgetImpl for TililixTabBar {}
    impl BoxImpl for TililixTabBar {}
}

use std::cell::Cell;

use glib::prelude::*;
use glib::subclass::types::ObjectSubclassIsExt;
use glib::Object;
use gtk4::prelude::*;
use libadwaita::prelude::AnimationExt;

/// Custom MIME type for tab DnD payloads.
const TAB_DND_MIME: &str = "application/x-tililix-tab";

thread_local! {
    /// Session number of the tab currently being dragged.
    /// Set on drag-begin, cleared on drag-end.
    static DRAGGING_TAB: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Finds the window, tab view, and page that own a session with the given number.
fn find_tab_source(
    session_number: u32,
) -> Option<(
    crate::window::Window,
    libadwaita::TabView,
    libadwaita::TabPage,
)> {
    let app = gio::Application::default()?;
    let gtk_app = app.downcast::<gtk4::Application>().ok()?;
    for window in gtk_app.windows() {
        let Some(window) = window.downcast_ref::<crate::window::Window>() else {
            continue;
        };
        let tab_view = window.tab_view();
        for i in 0..tab_view.n_pages() {
            let page = tab_view.nth_page(i);
            if let Some(session) = page.child().downcast_ref::<crate::session::SessionWidget>() {
                if session.session_number() == session_number {
                    return Some((window.clone(), tab_view.clone(), page));
                }
            }
        }
    }
    None
}

/// Tracks a single tab widget and its signal connections.
struct TabEntry {
    /// The session this tab represents — used to look up entries by
    /// session number during incremental sync operations.
    session_number: u32,
    tab_box: gtk4::Box,
    signals: Vec<(glib::Object, glib::SignalHandlerId)>,
    /// Active margin animation, if any — skipped before starting a new one
    /// to prevent racing TimedAnimations on the same widget.
    margin_anim: std::cell::RefCell<Option<libadwaita::TimedAnimation>>,
}

glib::wrapper! {
    /// A custom tab bar that syncs with an `adw::TabView`.
    ///
    /// Displays one button per tab page plus a "+" button. Handles
    /// tab switching, closing, hover-reveal close buttons, and DnD
    /// reorder/detach.
    pub struct TililixTabBar(ObjectSubclass<imp::TililixTabBar>)
        @extends gtk4::Box, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget, gtk4::Orientable;
}

impl TililixTabBar {
    /// Creates a new empty tab bar.
    pub fn new() -> Self {
        Object::builder().build()
    }

    /// Connects to a TabView and starts syncing, or disconnects.
    pub fn set_view(&self, view: Option<&libadwaita::TabView>) {
        let imp = self.imp();

        // Disconnect old signals and remove old bar-level drop controller.
        for (obj, id) in imp.view_signals.borrow_mut().drain(..) {
            obj.disconnect(id);
        }
        for entry in imp.tab_widgets.borrow_mut().drain(..) {
            for (obj, id) in entry.signals {
                obj.disconnect(id);
            }
        }
        if let Some(old_drop) = imp.bar_drop_controller.borrow_mut().take() {
            self.remove_controller(&old_drop);
        }

        *imp.tab_view.borrow_mut() = view.cloned();

        let Some(tab_view) = view else {
            for entry in imp.tab_widgets.borrow_mut().drain(..) {
                for (obj, id) in entry.signals {
                    obj.disconnect(id);
                }
                self.remove(&entry.tab_box);
            }
            return;
        };

        // Connect page-attached → incremental add.
        let weak = self.downgrade();
        let id = tab_view.connect_page_attached(move |_tv, page, position| {
            if let Some(bar) = weak.upgrade() {
                bar.on_page_attached(page, position);
            }
        });
        let obj: glib::Object = tab_view.clone().upcast();
        imp.view_signals.borrow_mut().push((obj, id));

        // Connect page-detached → incremental remove.
        let weak = self.downgrade();
        let id = tab_view.connect_page_detached(move |_tv, page, _position| {
            if let Some(bar) = weak.upgrade() {
                bar.on_page_detached(page);
            }
        });
        let obj: glib::Object = tab_view.clone().upcast();
        imp.view_signals.borrow_mut().push((obj, id));

        // Connect selected-page notify → update selection.
        let weak = self.downgrade();
        let id = tab_view.connect_selected_page_notify(move |_tv| {
            if let Some(bar) = weak.upgrade() {
                bar.update_selection();
            }
        });
        let obj: glib::Object = tab_view.clone().upcast();
        imp.view_signals.borrow_mut().push((obj, id));

        // Connect page-reordered → incremental move.
        let weak = self.downgrade();
        let id = tab_view.connect_page_reordered(move |_tv, page, new_position| {
            if let Some(bar) = weak.upgrade() {
                bar.on_page_reordered(page, new_position);
            }
        });
        let obj: glib::Object = tab_view.clone().upcast();
        imp.view_signals.borrow_mut().push((obj, id));

        self.rebuild();

        // DropTargetAsync on the bar for drops on empty space / "+" button.
        let formats = gdk4::ContentFormats::new(&[TAB_DND_MIME]);
        let bar_drop = gtk4::DropTargetAsync::new(Some(formats), gdk4::DragAction::MOVE);

        let weak_bar_glide = self.downgrade();
        bar_drop.connect_drag_leave(move |_target, _drop| {
            if let Some(bar) = weak_bar_glide.upgrade() {
                bar.reset_glide();
            }
        });

        let tv_weak = tab_view.downgrade();
        bar_drop.connect_drop(move |_target, drop, _x, _y| {
            let Some(source_sn) = DRAGGING_TAB.get() else {
                return false;
            };
            let Some(tv) = tv_weak.upgrade() else {
                return false;
            };

            // Check if source is in this TabView (same-window → append to end).
            let mut source_page = None;
            for i in 0..tv.n_pages() {
                let p = tv.nth_page(i);
                if let Some(session) = p.child().downcast_ref::<crate::session::SessionWidget>() {
                    if session.session_number() == source_sn {
                        source_page = Some(p);
                        break;
                    }
                }
            }

            if let Some(source_page) = source_page {
                tv.reorder_page(&source_page, tv.n_pages() - 1);
                drop.finish(gdk4::DragAction::MOVE);
                true
            } else if let Some((_, src_view, source_page)) = find_tab_source(source_sn) {
                let tv_weak_idle = tv.downgrade();
                let child = source_page.child();
                let Some(session) = child.downcast_ref::<crate::session::SessionWidget>() else {
                    return false;
                };
                let session = session.clone();
                drop.finish(gdk4::DragAction::MOVE);
                glib::idle_add_local_once(move || {
                    src_view.close_page(&source_page);
                    let Some(tv) = tv_weak_idle.upgrade() else {
                        return;
                    };
                    let new_page = tv.append(&session);
                    tv.set_selected_page(&new_page);
                    if let Some(root) = tv.root() {
                        let widget: gtk4::Widget = root.upcast();
                        if let Some(window) = widget.downcast_ref::<crate::window::Window>() {
                            window.wire_active_session_title();
                            window.update_split_sensitivity();
                        }
                    }
                });
                true
            } else {
                false
            }
        });
        self.add_controller(bar_drop.clone());
        *imp.bar_drop_controller.borrow_mut() = Some(bar_drop);
    }

    /// Returns the number of tab buttons (excludes the "+" button).
    pub fn tab_count(&self) -> i32 {
        self.imp()
            .tab_view
            .borrow()
            .as_ref()
            .map_or(0, |tv| tv.n_pages())
    }

    /// Rebuilds all tab buttons from the TabView's current pages.
    ///
    /// Disconnects stale per-page signal handlers, clears existing tab
    /// buttons, then recreates one tab `Box` per page in order, marking
    /// the active page and auto-hiding the sole tab when there is only
    /// one session. The "+" button is kept last.
    fn rebuild(&self) {
        let imp = self.imp();

        // Disconnect and clear all existing tab entries.
        for entry in imp.tab_widgets.borrow_mut().drain(..) {
            for (obj, id) in entry.signals {
                obj.disconnect(id);
            }
            self.remove(&entry.tab_box);
        }

        let tab_view = match *imp.tab_view.borrow() {
            Some(ref tv) => tv.clone(),
            None => return,
        };

        let n = tab_view.n_pages();
        let selected = tab_view.selected_page();

        for i in 0..n {
            let page = tab_view.nth_page(i);
            let (tab_box, signals) = self.create_tab_button(&tab_view, &page);

            let session_number = page
                .child()
                .downcast_ref::<crate::session::SessionWidget>()
                .map(|s| s.session_number())
                .unwrap_or(0);

            if n == 1 {
                tab_box.set_visible(false);
            }

            if selected.as_ref() == Some(&page) {
                tab_box.add_css_class("active");
            }

            // Insert before the "+" button.
            self.insert_child_after(&tab_box, self.last_non_plus_child().as_ref());

            imp.tab_widgets.borrow_mut().push(TabEntry {
                session_number,
                tab_box,
                signals,
                margin_anim: std::cell::RefCell::new(None),
            });
        }

        // Ensure "+" is last.
        if imp.plus_button.parent().is_some() {
            self.reorder_child_after(&imp.plus_button, self.last_non_plus_child().as_ref());
        } else {
            self.append(&imp.plus_button);
        }
    }

    /// Handles a single page being added to the TabView.
    ///
    /// Creates the tab button, inserts it at `position` in both the
    /// widget registry and the GTK `Box`, keeps the "+" button last,
    /// applies autohide/active-state, and plays an entrance fade-in
    /// (skipped for the very first tab, which starts hidden).
    fn on_page_attached(&self, page: &libadwaita::TabPage, position: i32) {
        let imp = self.imp();
        let tab_view = match *imp.tab_view.borrow() {
            Some(ref tv) => tv.clone(),
            None => return,
        };

        let (tab_box, signals) = self.create_tab_button(&tab_view, page);

        let session_number = page
            .child()
            .downcast_ref::<crate::session::SessionWidget>()
            .map(|s| s.session_number())
            .unwrap_or(0);

        // Compute insertion sibling.
        let sibling = if position == 0 {
            None
        } else {
            imp.tab_widgets
                .borrow()
                .get((position - 1) as usize)
                .map(|e| e.tab_box.clone().upcast::<gtk4::Widget>())
        };
        self.insert_child_after(&tab_box, sibling.as_ref());

        // Ensure "+" stays last. `last_non_plus_child()` (rather than
        // `tab_box` itself) is required here: for a mid-list insertion
        // (e.g. a cross-window tab drop landing before existing tabs),
        // pinning "+" right after the newly inserted tab would shove it
        // ahead of the tabs that already followed it.
        self.reorder_child_after(&imp.plus_button, self.last_non_plus_child().as_ref());

        let entry = TabEntry {
            session_number,
            tab_box: tab_box.clone(),
            signals,
            margin_anim: std::cell::RefCell::new(None),
        };
        imp.tab_widgets
            .borrow_mut()
            .insert(position as usize, entry);

        // Autohide logic.
        let count = imp.tab_widgets.borrow().len();
        if count == 1 {
            tab_box.set_visible(false);
        } else if count == 2 {
            if let Some(first) = imp.tab_widgets.borrow().first() {
                first.tab_box.set_visible(true);
            }
        }

        // Mark active if selected.
        if tab_view.selected_page().as_ref() == Some(page) {
            tab_box.add_css_class("active");
        }

        // Entrance animation: start invisible, fade in (only for 2+ tabs).
        if count > 1 {
            tab_box.add_css_class("tab-entering");
            let weak = tab_box.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(tb) = weak.upgrade() {
                    tb.remove_css_class("tab-entering");
                }
            });
        }
    }

    /// Handles a single page being removed from the TabView.
    ///
    /// Looks the tab up by session number, disconnects its signals,
    /// plays a fade-out exit animation, and removes the widget from
    /// the `Box` once the animation completes. Re-hides the remaining
    /// tab if the bar drops back down to a single session.
    fn on_page_detached(&self, page: &libadwaita::TabPage) {
        let imp = self.imp();

        let session_number = page
            .child()
            .downcast_ref::<crate::session::SessionWidget>()
            .map(|s| s.session_number())
            .unwrap_or(0);

        // Find and remove from registry.
        let mut tab_widgets = imp.tab_widgets.borrow_mut();
        let Some(idx) = tab_widgets
            .iter()
            .position(|e| e.session_number == session_number)
        else {
            return;
        };
        let entry = tab_widgets.remove(idx);
        let remaining = tab_widgets.len();
        drop(tab_widgets);

        // Disconnect signals.
        for (obj, id) in entry.signals {
            obj.disconnect(id);
        }

        // Exit animation: fade out, then remove.
        entry.tab_box.add_css_class("tab-leaving");
        let bar_weak = self.downgrade();
        let tab_box = entry.tab_box.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            if let Some(bar) = bar_weak.upgrade() {
                if tab_box.parent().is_some() {
                    bar.remove(&tab_box);
                }
            }
        });

        // Autohide: if one tab remains, hide it.
        if remaining == 1 {
            if let Some(last) = imp.tab_widgets.borrow().first() {
                last.tab_box.set_visible(false);
            }
        }
    }

    /// Handles a page being reordered within the TabView.
    ///
    /// Moves the corresponding registry entry to `new_position` and
    /// reorders the underlying `Box` child to match, keeping the "+"
    /// button last.
    fn on_page_reordered(&self, page: &libadwaita::TabPage, new_position: i32) {
        let imp = self.imp();

        // Reset any DnD glide margins with animation.
        imp.drag_insert_idx.set(-1);
        for entry in imp.tab_widgets.borrow().iter() {
            Self::animate_margin(entry, 0);
        }

        let session_number = page
            .child()
            .downcast_ref::<crate::session::SessionWidget>()
            .map(|s| s.session_number())
            .unwrap_or(0);

        let mut tab_widgets = imp.tab_widgets.borrow_mut();
        let Some(old_idx) = tab_widgets
            .iter()
            .position(|e| e.session_number == session_number)
        else {
            return;
        };

        // Move entry in registry.
        let entry = tab_widgets.remove(old_idx);
        let new_idx = (new_position as usize).min(tab_widgets.len());
        tab_widgets.insert(new_idx, entry);

        // Compute new sibling for Box reorder.
        let sibling = if new_idx == 0 {
            None
        } else {
            tab_widgets
                .get(new_idx - 1)
                .map(|e| e.tab_box.clone().upcast::<gtk4::Widget>())
        };
        let tab_box = tab_widgets[new_idx].tab_box.clone();
        drop(tab_widgets);

        self.reorder_child_after(&tab_box, sibling.as_ref());
        self.reorder_child_after(&imp.plus_button, self.last_non_plus_child().as_ref());
    }

    /// Creates a single tab button `Box` for a `TabPage`.
    ///
    /// Wires click-to-switch and title synchronization, returning the tab
    /// `Box` alongside the signal handlers registered on it (title sync,
    /// etc.) so the caller can track them in a [`TabEntry`] and disconnect
    /// them later.
    fn create_tab_button(
        &self,
        tab_view: &libadwaita::TabView,
        page: &libadwaita::TabPage,
    ) -> (gtk4::Box, Vec<(glib::Object, glib::SignalHandlerId)>) {
        let mut signals: Vec<(glib::Object, glib::SignalHandlerId)> = Vec::new();
        let tab_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        tab_box.add_css_class("tililix-tab");
        tab_box.set_focusable(true);
        tab_box.set_tooltip_text(Some(&page.title()));

        // Label.
        let label = gtk4::Label::new(Some(&page.title()));
        label.set_ellipsize(pango::EllipsizeMode::End);
        label.set_max_width_chars(20);
        tab_box.append(&label);

        // Click to switch tab. The page is captured directly (rather than
        // its child widget) to avoid TabView::page()'s reverse lookup,
        // which returns a null pointer (and unsound behavior) if the
        // widget is ever no longer a child of the view.
        //
        // The gesture is attached to the label (not tab_box) so it doesn't
        // overlap with the close button's own click handler: GTK4 gesture
        // propagation doesn't stop an independent parent GestureClick from
        // firing when a child button is clicked, which previously caused
        // a background tab to switch-then-close on a single × click.
        let tv_weak = tab_view.downgrade();
        let page_weak = page.downgrade();
        let click = gtk4::GestureClick::new();
        click.set_button(1);
        click.connect_released(move |_, _, _, _| {
            if let Some(tv) = tv_weak.upgrade() {
                if let Some(p) = page_weak.upgrade() {
                    tv.set_selected_page(&p);
                }
            }
        });
        label.add_controller(click);

        // Title sync: page notify::title → update label and tooltip.
        let label_weak = label.downgrade();
        let tab_box_weak_title = tab_box.downgrade();
        let id = page.connect_notify_local(Some("title"), move |page, _| {
            if let Some(label) = label_weak.upgrade() {
                label.set_text(&page.title());
            }
            if let Some(tb) = tab_box_weak_title.upgrade() {
                tb.set_tooltip_text(Some(&page.title()));
            }
        });
        let obj: glib::Object = page.clone().upcast();
        signals.push((obj, id));

        // Close button (visible on active, hover-reveal on inactive).
        let close_btn = gtk4::Button::from_icon_name("window-close-symbolic");
        close_btn.add_css_class("flat");
        close_btn.add_css_class("circular");
        close_btn.add_css_class("close");
        close_btn.set_tooltip_text(Some("Close Tab"));
        tab_box.append(&close_btn);

        // Close button click.
        let tv_weak = tab_view.downgrade();
        let page_weak = page.downgrade();
        close_btn.connect_clicked(move |_| {
            if let Some(tv) = tv_weak.upgrade() {
                if let Some(p) = page_weak.upgrade() {
                    tv.close_page(&p);
                }
            }
        });

        // Initial visibility: hidden (via CSS class, layout space reserved)
        // unless this is the active tab.
        let selected = tab_view.selected_page();
        let is_active = selected.as_ref() == Some(page);
        if !is_active {
            close_btn.add_css_class("close-hidden");
        }
        close_btn.set_can_target(is_active);

        // Hover-reveal for close button on inactive tabs.
        let motion = gtk4::EventControllerMotion::new();
        let close_weak = close_btn.downgrade();
        let hide_timeout: std::rc::Rc<std::cell::Cell<Option<glib::SourceId>>> =
            std::rc::Rc::new(std::cell::Cell::new(None));

        let ht = hide_timeout.clone();
        let cw = close_weak.clone();
        motion.connect_enter(move |_, _, _| {
            if let Some(id) = ht.take() {
                id.remove();
            }
            if let Some(btn) = cw.upgrade() {
                btn.remove_css_class("close-hidden");
                btn.set_can_target(true);
            }
        });

        let ht = hide_timeout.clone();
        let cw = close_weak.clone();
        let tv_weak_hover = tab_view.downgrade();
        let page_weak_hover = page.downgrade();
        motion.connect_leave(move |_| {
            let cw2 = cw.clone();
            let tv_w = tv_weak_hover.clone();
            let pw = page_weak_hover.clone();
            let ht_inner = ht.clone();
            let id =
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    ht_inner.set(None);
                    // Don't hide if this is the active tab.
                    if let Some(tv) = tv_w.upgrade() {
                        if let Some(p) = pw.upgrade() {
                            if tv.selected_page().as_ref() == Some(&p) {
                                return;
                            }
                        }
                    }
                    if let Some(btn) = cw2.upgrade() {
                        btn.add_css_class("close-hidden");
                        btn.set_can_target(false);
                    }
                });
            ht.set(Some(id));
        });

        tab_box.add_controller(motion);

        // Middle-click closes the tab.
        let middle_click = gtk4::GestureClick::new();
        middle_click.set_button(2);
        let tv_weak_mid = tab_view.downgrade();
        let page_weak_mid = page.downgrade();
        middle_click.connect_released(move |_, _, _, _| {
            if let Some(tv) = tv_weak_mid.upgrade() {
                if let Some(p) = page_weak_mid.upgrade() {
                    tv.close_page(&p);
                }
            }
        });
        tab_box.add_controller(middle_click);

        // Keyboard activation: Enter/Space switches, Delete closes.
        let key_ctrl = gtk4::EventControllerKey::new();
        let tv_weak_key = tab_view.downgrade();
        let page_weak_key = page.downgrade();
        key_ctrl.connect_key_pressed(move |_, keyval, _, _| match keyval {
            gdk4::Key::Return | gdk4::Key::KP_Enter | gdk4::Key::space => {
                if let Some(tv) = tv_weak_key.upgrade() {
                    if let Some(p) = page_weak_key.upgrade() {
                        tv.set_selected_page(&p);
                    }
                }
                glib::Propagation::Stop
            }
            gdk4::Key::Delete => {
                if let Some(tv) = tv_weak_key.upgrade() {
                    if let Some(p) = page_weak_key.upgrade() {
                        tv.close_page(&p);
                    }
                }
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        tab_box.add_controller(key_ctrl);

        // --- DragSource for tab reorder ---
        let drag_source = gtk4::DragSource::new();
        drag_source.set_actions(gdk4::DragAction::MOVE);

        let session_number = page
            .child()
            .downcast_ref::<crate::session::SessionWidget>()
            .map(|s| s.session_number())
            .unwrap_or(0);
        let sn_str = session_number.to_string();

        drag_source.connect_prepare(move |_src, _x, _y| {
            let bytes = glib::Bytes::from(sn_str.as_bytes());
            Some(gdk4::ContentProvider::for_bytes(TAB_DND_MIME, &bytes))
        });

        let tab_box_weak = tab_box.downgrade();
        drag_source.connect_drag_begin(move |src, _drag| {
            DRAGGING_TAB.set(Some(session_number));
            if let Some(tb) = tab_box_weak.upgrade() {
                tb.add_css_class("dragging");
                let paintable = gtk4::WidgetPaintable::new(Some(&tb));
                src.set_icon(Some(&paintable), 0, 0);
            }
        });

        let tab_box_weak = tab_box.downgrade();
        drag_source.connect_drag_end(move |_src, _drag, _delete| {
            DRAGGING_TAB.set(None);
            if let Some(tb) = tab_box_weak.upgrade() {
                tb.remove_css_class("dragging");
            }
        });

        // Drag cancelled with no drop target (or an error): detach the tab
        // into a brand-new window. This is how a tab dragged outside any
        // existing window's tab bar gets "torn off".
        let tab_box_weak_cancel = tab_box.downgrade();
        drag_source.connect_drag_cancel(move |_src, _drag, reason| {
            // Always clear dragging state on cancel, regardless of reason.
            DRAGGING_TAB.set(None);
            if let Some(tb) = tab_box_weak_cancel.upgrade() {
                tb.remove_css_class("dragging");
            }

            match reason {
                gdk4::DragCancelReason::NoTarget | gdk4::DragCancelReason::Error => {
                    let sn = session_number;
                    glib::idle_add_local_once(move || {
                        let Some((_src_window, src_view, src_page)) = find_tab_source(sn) else {
                            return;
                        };

                        let app = match gio::Application::default()
                            .and_then(|a| a.downcast::<gtk4::Application>().ok())
                        {
                            Some(a) => a,
                            None => return,
                        };

                        let child = src_page.child();
                        let session = match child.downcast_ref::<crate::session::SessionWidget>() {
                            Some(s) => s.clone(),
                            None => return,
                        };

                        // Close from source — if last tab, source window closes.
                        src_view.close_page(&src_page);

                        // Create empty window (no wasteful shell spawn).
                        let app_ref = app
                            .downcast_ref::<crate::application::Application>()
                            .expect("app is Application");
                        let new_window = crate::window::Window::new_empty(app_ref);
                        new_window.present();

                        let target_view = new_window.tab_view();
                        let new_page = target_view.append(&session);
                        target_view.set_selected_page(&new_page);
                        new_window.wire_active_session_title();
                        new_window.update_split_sensitivity();

                        log::info!("tab detach-to-new-window: session {sn}");
                    });
                    true
                }
                _ => false,
            }
        });

        tab_box.add_controller(drag_source);

        // --- DropTargetAsync for tab reorder ---
        let formats = gdk4::ContentFormats::new(&[TAB_DND_MIME]);
        let drop_target = gtk4::DropTargetAsync::new(Some(formats), gdk4::DragAction::MOVE);

        let tab_box_weak = tab_box.downgrade();
        let weak_bar_motion = self.downgrade();
        drop_target.connect_drag_motion(move |_target, _drop, x, _y| {
            let Some(tb) = tab_box_weak.upgrade() else {
                return gdk4::DragAction::empty();
            };
            let w = tb.width() as f64;
            if w <= 0.0 {
                return gdk4::DragAction::empty();
            }
            tb.remove_css_class("drop-before");
            tb.remove_css_class("drop-after");
            if x < w / 2.0 {
                tb.add_css_class("drop-before");
            } else {
                tb.add_css_class("drop-after");
            }

            if let Some(bar) = weak_bar_motion.upgrade() {
                let tab_idx = bar
                    .imp()
                    .tab_widgets
                    .borrow()
                    .iter()
                    .position(|e| e.session_number == session_number)
                    .unwrap_or(0) as i32;
                let idx = if x < w / 2.0 { tab_idx } else { tab_idx + 1 };
                let old_idx = bar.imp().drag_insert_idx.get();
                if idx != old_idx {
                    bar.imp().drag_insert_idx.set(idx);
                    let source_sn = DRAGGING_TAB.get().unwrap_or(0);
                    bar.animate_glide(idx, source_sn);
                }
            }

            gdk4::DragAction::MOVE
        });

        let tab_box_weak = tab_box.downgrade();
        let weak_bar_leave = self.downgrade();
        drop_target.connect_drag_leave(move |_target, _drop| {
            if let Some(tb) = tab_box_weak.upgrade() {
                tb.remove_css_class("drop-before");
                tb.remove_css_class("drop-after");
            }
            if let Some(bar) = weak_bar_leave.upgrade() {
                bar.reset_glide();
            }
        });

        let tv_weak_drop = tab_view.downgrade();
        let page_weak_drop = page.downgrade();
        drop_target.connect_drop(move |_target, drop, x, _y| {
            let Some(source_sn) = DRAGGING_TAB.get() else {
                return false;
            };
            let Some(tv) = tv_weak_drop.upgrade() else {
                return false;
            };
            let Some(target_page) = page_weak_drop.upgrade() else {
                return false;
            };

            // Find source page in this TabView.
            let mut source_page = None;
            for i in 0..tv.n_pages() {
                let p = tv.nth_page(i);
                if let Some(session) = p.child().downcast_ref::<crate::session::SessionWidget>() {
                    if session.session_number() == source_sn {
                        source_page = Some((p, i));
                        break;
                    }
                }
            }

            if let Some((source_page, source_pos)) = source_page {
                // Same-window reorder.
                let mut target_pos = 0i32;
                for i in 0..tv.n_pages() {
                    if tv.nth_page(i) == target_page {
                        target_pos = i;
                        break;
                    }
                }

                if source_pos == target_pos {
                    return false;
                }

                let target_w = _target.widget().map(|w| w.width() as f64).unwrap_or(0.0);
                let insert_before = target_w > 0.0 && x < target_w / 2.0;
                let insert_pos = if insert_before {
                    target_pos
                } else {
                    target_pos + 1
                };
                let adjusted = if source_pos < insert_pos {
                    insert_pos - 1
                } else {
                    insert_pos
                };
                tv.reorder_page(&source_page, adjusted);
                drop.finish(gdk4::DragAction::MOVE);
                log::info!("tab reorder: session {source_sn} to position {adjusted}");
                true
            } else {
                // Cross-window drop: source is in a different window.
                let Some((_src_window, src_view, source_page)) = find_tab_source(source_sn) else {
                    log::warn!("cross-window tab drop: source session {source_sn} not found");
                    return false;
                };

                let child = source_page.child();
                let Some(session) = child.downcast_ref::<crate::session::SessionWidget>() else {
                    return false;
                };
                let session = session.clone();

                // Compute target position.
                let target_w = _target.widget().map(|w| w.width() as f64).unwrap_or(0.0);
                let insert_before = target_w > 0.0 && x < target_w / 2.0;

                let mut target_pos = 0i32;
                for i in 0..tv.n_pages() {
                    if tv.nth_page(i) == target_page {
                        target_pos = i;
                        break;
                    }
                }
                let insert_pos = if insert_before {
                    target_pos
                } else {
                    target_pos + 1
                };

                // Defer close_page + insert to idle: rebuilding synchronously
                // here (triggered by close_page's notify::n-pages on the
                // source window) would unparent the drop target's widget
                // mid-gesture, which GTK doesn't tolerate.
                let tv_weak_idle = tv.downgrade();
                drop.finish(gdk4::DragAction::MOVE);
                glib::idle_add_local_once(move || {
                    src_view.close_page(&source_page);
                    let Some(tv) = tv_weak_idle.upgrade() else {
                        return;
                    };
                    let new_page = tv.insert(&session, insert_pos);
                    tv.set_selected_page(&new_page);
                    if let Some(root) = tv.root() {
                        let widget: gtk4::Widget = root.upcast();
                        if let Some(window) = widget.downcast_ref::<crate::window::Window>() {
                            window.wire_active_session_title();
                            window.update_split_sensitivity();
                        }
                    }
                    log::info!(
                        "cross-window tab transfer: session {source_sn} to position {insert_pos}"
                    );
                });
                true
            }
        });

        tab_box.add_controller(drop_target);

        (tab_box, signals)
    }

    /// Returns the last child that is not the "+" button, or `None`.
    fn last_non_plus_child(&self) -> Option<gtk4::Widget> {
        let imp = self.imp();
        let mut last = None;
        let mut child = self.first_child();
        while let Some(c) = child {
            if c != *imp.plus_button.upcast_ref::<gtk4::Widget>() {
                last = Some(c.clone());
            }
            child = c.next_sibling();
        }
        last
    }

    /// Updates the `.active` CSS class on tab buttons without rebuilding.
    fn update_selection(&self) {
        let imp = self.imp();
        let tab_view = match *imp.tab_view.borrow() {
            Some(ref tv) => tv.clone(),
            None => return,
        };
        let selected = tab_view.selected_page();
        let tab_widgets = imp.tab_widgets.borrow();

        for (idx, entry) in tab_widgets.iter().enumerate() {
            let page = tab_view.nth_page(idx as i32);
            let is_active = selected.as_ref() == Some(&page);
            if is_active {
                entry.tab_box.add_css_class("active");
            } else {
                entry.tab_box.remove_css_class("active");
            }
            if let Some(close_btn) = Self::find_close_button(entry.tab_box.upcast_ref()) {
                if is_active {
                    close_btn.remove_css_class("close-hidden");
                    close_btn.set_can_target(true);
                } else {
                    close_btn.add_css_class("close-hidden");
                    close_btn.set_can_target(false);
                }
            }
        }
    }

    /// Finds the close button inside a tab Box.
    fn find_close_button(tab_box: &gtk4::Widget) -> Option<gtk4::Button> {
        let mut child = tab_box.first_child();
        while let Some(c) = child {
            if let Some(btn) = c.downcast_ref::<gtk4::Button>() {
                if btn.has_css_class("close") {
                    return Some(btn.clone());
                }
            }
            child = c.next_sibling();
        }
        None
    }

    /// Animates tabs apart at the insertion point during DnD.
    ///
    /// Every tab other than the one being dragged (`source_sn`) slides by
    /// the dragged tab's width to make room at `insert_idx`: tabs at or
    /// after the insertion point gain a leading margin, tabs before it
    /// keep none.
    fn animate_glide(&self, insert_idx: i32, source_sn: u32) {
        let imp = self.imp();
        let tab_widgets = imp.tab_widgets.borrow();

        let source_width = tab_widgets
            .iter()
            .find(|e| e.session_number == source_sn)
            .map(|e| e.tab_box.width())
            .unwrap_or(80);

        for (i, entry) in tab_widgets.iter().enumerate() {
            if entry.session_number == source_sn {
                continue;
            }
            let target_margin = if (i as i32) >= insert_idx {
                source_width
            } else {
                0
            };
            Self::animate_margin(entry, target_margin);
        }
    }

    /// Resets all tab margins to 0 (end of drag).
    fn reset_glide(&self) {
        let imp = self.imp();
        imp.drag_insert_idx.set(-1);
        for entry in imp.tab_widgets.borrow().iter() {
            Self::animate_margin(entry, 0);
        }
    }

    /// Animates a tab's margin-start to the given value using `adw::TimedAnimation`.
    ///
    /// Skips any in-flight animation on the same tab before starting a new
    /// one, preventing racing `TimedAnimation`s from jittering the margin.
    fn animate_margin(entry: &TabEntry, target_px: i32) {
        let tab_box = &entry.tab_box;
        let current = tab_box.margin_start();
        if current == target_px {
            return;
        }

        // Cancel any in-flight animation on this tab.
        if let Some(old) = entry.margin_anim.borrow_mut().take() {
            old.skip();
        }

        let weak = tab_box.downgrade();
        let target = libadwaita::CallbackAnimationTarget::new(move |value| {
            if let Some(tb) = weak.upgrade() {
                tb.set_margin_start(value as i32);
            }
        });
        let animation =
            libadwaita::TimedAnimation::new(tab_box, current as f64, target_px as f64, 150, target);
        animation.set_easing(libadwaita::Easing::EaseOutCubic);
        animation.play();
        *entry.margin_anim.borrow_mut() = Some(animation);
    }
}

impl Default for TililixTabBar {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    /// The DnD MIME type must NOT be a standard text type to prevent the
    /// terminal from auto-accepting the payload as text input.
    #[test]
    fn tab_dnd_mime_type_is_not_standard_text() {
        assert_ne!(TAB_DND_MIME, "text/plain");
        assert_ne!(TAB_DND_MIME, "text/plain;charset=utf-8");
        assert_ne!(TAB_DND_MIME, "UTF8_STRING");
        assert_ne!(TAB_DND_MIME, "STRING");
        assert!(
            TAB_DND_MIME.starts_with("application/"),
            "MIME type should use application/ prefix"
        );
    }

    /// The DRAGGING_TAB thread-local must follow the set → get → clear
    /// lifecycle exactly.
    #[test]
    fn dragging_tab_global_lifecycle() {
        DRAGGING_TAB.set(None);
        assert_eq!(DRAGGING_TAB.get(), None);

        DRAGGING_TAB.set(Some(42));
        assert_eq!(DRAGGING_TAB.get(), Some(42));

        DRAGGING_TAB.set(None);
        assert_eq!(DRAGGING_TAB.get(), None);
    }

    /// Two consecutive drags must not leak state between them.
    #[test]
    fn dragging_tab_global_no_stale_leak() {
        let a: u32 = 100;
        let b: u32 = 200;

        DRAGGING_TAB.set(Some(a));
        assert_eq!(DRAGGING_TAB.get(), Some(a));
        DRAGGING_TAB.set(None);

        DRAGGING_TAB.set(Some(b));
        assert_eq!(DRAGGING_TAB.get(), Some(b));
        assert_ne!(DRAGGING_TAB.get(), Some(a));
        DRAGGING_TAB.set(None);
    }

    /// Global session counter must produce unique values.
    #[test]
    fn global_session_counter_is_unique() {
        let a = crate::window::NEXT_SESSION_NUMBER.fetch_add(1, Ordering::Relaxed);
        let b = crate::window::NEXT_SESSION_NUMBER.fetch_add(1, Ordering::Relaxed);
        assert_ne!(a, b);
        assert_eq!(b, a + 1);
    }
}
