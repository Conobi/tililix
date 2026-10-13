//! Per-tab context tint for adw::TabBar.
//!
//! Walks the internal widget tree to find `AdwTab` widgets and applies the
//! CSS class of the `TabWidget` each one shows, so its context tint follows
//! the model (the `TabWidget`'s own provider carries the rule). This relies on
//! `AdwTabBar`'s internal structure — classes are re-applied on every tab
//! mutation to stay in sync.

use gtk4::prelude::*;
use libadwaita as adw;

/// Recursively collects all internal `AdwTab` widgets inside an `adw::TabBar`.
pub(crate) fn find_adw_tabs(root: &gtk4::Widget) -> Vec<gtk4::Widget> {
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

/// Tags a single `AdwTab` with the CSS class of the `TabWidget` it displays,
/// so that widget's own provider (see `TabWidget::css_class`) tints it from
/// `Tab::context`. Resolved through the `AdwTab`'s `page` property, so it stays
/// correct while `AdwTabBox` shuffles children during a reorder drag.
fn apply_color(tab_widget: &gtk4::Widget) {
    for class in tab_widget.css_classes() {
        if class.starts_with(crate::tab::TAB_CSS_PREFIX) {
            tab_widget.remove_css_class(&class);
        }
    }

    // `AdwTab` is private, but its `page` property is a readable part of
    // the GObject surface. A tab is briefly page-less while recycled.
    if tab_widget.find_property("page").is_none() {
        return;
    }
    let Some(page) = tab_widget.property::<Option<adw::TabPage>>("page") else {
        return;
    };
    if let Some(tab) = page.child().downcast_ref::<crate::tab::TabWidget>() {
        tab_widget.add_css_class(&tab.css_class());
    }
}

/// Class put on a tab whose slice of the header gradient is dark: white label.
pub(crate) const TAB_ON_DARK_CLASS: &str = "tililix-tab-on-dark";

/// Class put on a tab whose slice of the header gradient is light: black label.
pub(crate) const TAB_ON_LIGHT_CLASS: &str = "tililix-tab-on-light";

/// The colour `adw_tab`'s label is drawn in: white or black when its slice of
/// the header gradient set one, else its computed CSS foreground.
pub(crate) fn tab_foreground(adw_tab: &gtk4::Widget) -> (u8, u8, u8) {
    if adw_tab.has_css_class(TAB_ON_DARK_CLASS) {
        return (255, 255, 255);
    }
    if adw_tab.has_css_class(TAB_ON_LIGHT_CLASS) {
        return (0, 0, 0);
    }
    let c = adw_tab.color();
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    (byte(c.red()), byte(c.green()), byte(c.blue()))
}

/// The `AdwTab` under `tab_bar` showing `page`, if one is allocated.
pub(crate) fn adw_tab_of(tab_bar: &adw::TabBar, page: &adw::TabPage) -> Option<gtk4::Widget> {
    find_adw_tabs(tab_bar.upcast_ref())
        .into_iter()
        .find(|tab| page_of(tab).as_ref() == Some(page))
}

/// Asks `sample` what sits under each tab and sets the matching label colour.
///
/// `sample` returns `true` for a dark background (white label), `false` for a
/// light one, and `None` when there is nothing to sample — no gradient, or a
/// tab GTK has not allocated yet. `None` removes both classes so the tab falls
/// back to the header foreground rather than keeping a stale answer.
pub(crate) fn apply_tab_foregrounds(
    tab_bar: &adw::TabBar,
    sample: impl Fn(&gtk4::Widget) -> Option<bool>,
) {
    for tab in find_adw_tabs(tab_bar.upcast_ref()) {
        tab.remove_css_class(TAB_ON_DARK_CLASS);
        tab.remove_css_class(TAB_ON_LIGHT_CLASS);
        match sample(&tab) {
            Some(true) => tab.add_css_class(TAB_ON_DARK_CLASS),
            Some(false) => tab.add_css_class(TAB_ON_LIGHT_CLASS),
            None => {}
        }
    }
}

/// Calls `on_scroll` for every scroll gesture over the tab strip.
///
/// Scrolling slides the tabs across the header without firing any of the
/// signals that mean "the tabs changed" — no page is attached, removed or
/// reordered, and the window is not resized. Anything derived from where a tab
/// sits therefore goes stale silently, which is what left scrolled tabs holding
/// the label colour of the patch of gradient they used to be over.
///
/// The gesture is watched directly rather than the scrolled window's
/// adjustment. `AdwTabBar` does hold one internally, but it moves its tabs
/// without that adjustment ever emitting `value-changed`, so a listener on it
/// never fires — verified before this was written. A capture-phase controller
/// sees the event on its way down and proceeds, leaving the bar's own handling
/// untouched.
pub(crate) fn connect_scroll_signal(tab_bar: &adw::TabBar, on_scroll: impl Fn() + 'static) {
    let controller = gtk4::EventControllerScroll::new(
        gtk4::EventControllerScrollFlags::BOTH_AXES | gtk4::EventControllerScrollFlags::KINETIC,
    );
    controller.set_propagation_phase(gtk4::PropagationPhase::Capture);
    controller.connect_scroll(move |_, _, _| {
        on_scroll();
        glib::Propagation::Proceed
    });
    tab_bar.add_controller(controller);
}

thread_local! {
    /// Tab widgets that already have their `notify::page` hook and click
    /// gestures connected, so repeated bar-wide passes don't stack duplicate
    /// handlers. Weak, so a finalized tab drops out instead of being kept
    /// alive, and a new widget at a reused address is not mistaken for it.
    static HOOKED_TABS: std::cell::RefCell<Vec<glib::WeakRef<gtk4::Widget>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Records `tab_widget` as hooked; `false` if it already was. Forgets
/// finalized widgets on the way.
fn mark_hooked(tab_widget: &gtk4::Widget) -> bool {
    HOOKED_TABS.with_borrow_mut(|hooked| {
        hooked.retain(|weak| weak.upgrade().is_some());
        if hooked
            .iter()
            .any(|weak| weak.upgrade().as_ref() == Some(tab_widget))
        {
            return false;
        }
        hooked.push(tab_widget.downgrade());
        true
    })
}

/// The page an `AdwTab` shows right now; `None` while it is recycled.
fn page_of(adw_tab: &gtk4::Widget) -> Option<adw::TabPage> {
    adw_tab.find_property("page")?;
    adw_tab.property::<Option<adw::TabPage>>("page")
}

/// The `TabWidget` an `AdwTab` shows right now.
fn shown_tab(adw_tab: &gtk4::Widget) -> Option<crate::tab::TabWidget> {
    page_of(adw_tab)?
        .child()
        .downcast::<crate::tab::TabWidget>()
        .ok()
}

/// The `AdwTab` showing `page` in `tab_bar`, if the bar has built one.
pub(crate) fn adw_tab_for(tab_bar: &adw::TabBar, page: &adw::TabPage) -> Option<gtk4::Widget> {
    find_adw_tabs(tab_bar.upcast_ref())
        .into_iter()
        .find(|tab| page_of(tab).as_ref() == Some(page))
}

/// The widget a popover opened at `(x, y)` on `adw_tab` should be parented
/// to, and that point in its coordinates.
///
/// A popover only resizes when its parent re-presents it on allocation.
/// `AdwTab` never does, so a menu parented to it keeps the size it measured at
/// `popup()` — before `GtkPopoverMenu` has added its section separators — and
/// scrolls its last items however tall the screen is. `AdwTabBar` allocates
/// through a layout that re-presents native children, which is also where
/// libadwaita parents its own tab menu. Falls back to the tab itself when it
/// is not inside a bar.
pub(crate) fn tab_popover_anchor(
    adw_tab: &gtk4::Widget,
    x: f64,
    y: f64,
) -> (gtk4::Widget, f64, f64) {
    let bar = adw_tab.ancestor(adw::TabBar::static_type());
    let converted = bar.and_then(|bar| {
        let point = adw_tab.compute_point(&bar, &gtk4::graphene::Point::new(x as f32, y as f32))?;
        Some((bar, f64::from(point.x()), f64::from(point.y())))
    });
    converted.unwrap_or_else(|| (adw_tab.clone(), x, y))
}

/// Attaches the right-click gesture that opens the tab-scope context
/// popover on an `AdwTab`. Resolved through its `page` property at click
/// time, so it follows whichever `TabWidget` the recycled `AdwTab` shows.
fn install_tab_context_gesture(tab_widget: &gtk4::Widget) {
    let gesture = gtk4::GestureClick::new();
    gesture.set_button(gdk4::BUTTON_SECONDARY);
    let tab_weak = tab_widget.downgrade();
    gesture.connect_pressed(move |gesture, _n_press, x, y| {
        gesture.set_state(gtk4::EventSequenceState::Claimed);
        let Some(adw_tab) = tab_weak.upgrade() else {
            return;
        };
        if let Some(tab) = shown_tab(&adw_tab) {
            let (anchor, x, y) = tab_popover_anchor(&adw_tab, x, y);
            tab.show_tab_context_popover(&anchor, x, y);
        }
    });
    tab_widget.add_controller(gesture);
}

/// Attaches the double-click gesture that opens the rename popover under an
/// `AdwTab`. A single click is left alone, so selecting and dragging a tab
/// work as before.
fn install_tab_rename_gesture(tab_widget: &gtk4::Widget) {
    let gesture = gtk4::GestureClick::new();
    gesture.set_button(gdk4::BUTTON_PRIMARY);
    let tab_weak = tab_widget.downgrade();
    gesture.connect_pressed(move |gesture, n_press, _, _| {
        if n_press != 2 {
            return;
        }
        gesture.set_state(gtk4::EventSequenceState::Claimed);
        let Some(adw_tab) = tab_weak.upgrade() else {
            return;
        };
        if let Some(tab) = shown_tab(&adw_tab) {
            crate::tab_rename::open(&tab, Some(adw_tab));
        }
    });
    tab_widget.add_controller(gesture);
}

/// Colors every `AdwTab` currently in the bar, and hooks each one so it
/// keeps itself colored from then on.
///
/// libadwaita recycles `AdwTab` widgets across pages rather than creating
/// one per page, so each tab is subscribed to `notify::page` — after that
/// a tab repaints itself whenever it changes page, with no bar-wide
/// pass and no dependence on ordering.
pub(crate) fn apply_tab_colors(tab_bar: &adw::TabBar) {
    for tab_widget in find_adw_tabs(tab_bar.upcast_ref()) {
        apply_color(&tab_widget);

        if mark_hooked(&tab_widget) {
            tab_widget.connect_notify_local(Some("page"), |w, _| apply_color(w));
            // Right-click on a tab → tab-scope context popover;
            // double-click → rename popover.
            install_tab_context_gesture(&tab_widget);
            install_tab_rename_gesture(&tab_widget);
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

    /// Global tab counter must produce unique values.
    #[test]
    fn global_tab_counter_is_unique() {
        let a = crate::window::NEXT_TAB_NUMBER.fetch_add(1, Ordering::Relaxed);
        let b = crate::window::NEXT_TAB_NUMBER.fetch_add(1, Ordering::Relaxed);
        assert_ne!(a, b);
        assert_eq!(b, a + 1);
    }
}
