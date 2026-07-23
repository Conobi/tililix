//! Per-tab color injection for adw::TabBar.
//!
//! Walks the internal widget tree to find `AdwTab` widgets and applies
//! CSS classes for per-tab background color customization. This relies
//! on `AdwTabBar`'s internal structure — colors are re-applied on every
//! tab mutation to stay in sync.

use gtk4::prelude::*;
use libadwaita as adw;

/// Number of colors in the per-tab palette.
const PALETTE_SIZE: u32 = 8;

/// Recursively collects all internal `AdwTab` widgets inside an `adw::TabBar`.
fn find_adw_tabs(root: &gtk4::Widget) -> Vec<gtk4::Widget> {
    let mut tabs = Vec::new();
    collect_tabs(root, &mut tabs);
    tabs
}

/// Walks the widget tree depth-first, collecting widgets whose GType
/// name is `"AdwTab"`.
fn collect_tabs(widget: &gtk4::Widget, tabs: &mut Vec<gtk4::Widget>) {
    let mut child = widget.first_child();
    while let Some(c) = child {
        if c.type_().name() == "AdwTab" {
            tabs.push(c.clone());
        } else {
            collect_tabs(&c, tabs);
        }
        child = c.next_sibling();
    }
}

/// Applies the color CSS class for a single `AdwTab`, derived from the
/// session it displays.
///
/// The color is resolved through the tab's own `page` property rather
/// than its position in the bar, so it stays correct while `AdwTabBox`
/// shuffles its children during a reorder drag.
fn apply_color(tab_widget: &gtk4::Widget) {
    for c in 0..PALETTE_SIZE {
        tab_widget.remove_css_class(&format!("tab-color-{c}"));
    }

    // `AdwTab` is private, but its `page` property is a readable part of
    // the GObject surface. A tab is briefly page-less while recycled.
    if tab_widget.find_property("page").is_none() {
        return;
    }
    let Some(page) = tab_widget.property::<Option<adw::TabPage>>("page") else {
        return;
    };

    if let Some(session) = page.child().downcast_ref::<crate::session::SessionWidget>() {
        let color_idx = session.session_number() % PALETTE_SIZE;
        tab_widget.add_css_class(&format!("tab-color-{color_idx}"));
    }
}

/// Marker recording that a tab widget already has its `notify::page` hook
/// connected, so repeated bar-wide passes don't stack duplicate handlers.
const COLOR_HOOK_KEY: &str = "tililix-color-hook";

/// Colors every `AdwTab` currently in the bar, and hooks each one so it
/// keeps itself colored from then on.
///
/// libadwaita recycles `AdwTab` widgets across pages rather than creating
/// one per page, so each tab is subscribed to `notify::page` — after that
/// a tab repaints itself whenever it changes session, with no bar-wide
/// pass and no dependence on ordering.
pub(crate) fn apply_tab_colors(tab_bar: &adw::TabBar) {
    for tab_widget in find_adw_tabs(tab_bar.upcast_ref()) {
        apply_color(&tab_widget);

        // SAFETY: the key is private to this module and always paired with
        // the `()` type, so the read below can never mistype the value.
        unsafe {
            if tab_widget.data::<()>(COLOR_HOOK_KEY).is_none() {
                tab_widget.set_data(COLOR_HOOK_KEY, ());
                tab_widget.connect_notify_local(Some("page"), |w, _| apply_color(w));
            }
        }
    }
}

/// Connects the one `TabView` signal that can introduce a tab widget the
/// bar has not seen before.
///
/// Reorder and detach need no handler: color is derived from each tab's
/// own page, so it survives both without a repaint.
pub(crate) fn connect_color_signals(tab_bar: &adw::TabBar, tab_view: &adw::TabView) {
    let bar_weak = tab_bar.downgrade();
    tab_view.connect_page_attached(move |_, _, _| {
        let bar_weak = bar_weak.clone();
        // Deferred: AdwTabBox builds the AdwTab widget after this signal.
        glib::idle_add_local_once(move || {
            if let Some(bar) = bar_weak.upgrade() {
                apply_tab_colors(&bar);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    /// Global session counter must produce unique values.
    #[test]
    fn global_session_counter_is_unique() {
        let a = crate::window::NEXT_SESSION_NUMBER.fetch_add(1, Ordering::Relaxed);
        let b = crate::window::NEXT_SESSION_NUMBER.fetch_add(1, Ordering::Relaxed);
        assert_ne!(a, b);
        assert_eq!(b, a + 1);
    }
}
