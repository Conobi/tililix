//! The rename popover: a title entry under a tab, or under the window title
//! while the tab bar is hidden.
//!
//! libadwaita keeps `AdwTab`'s label private, so a title cannot be edited in
//! place; a popover anchored to the tab stands in for it. The title rules are
//! core's [`check_title`], the same the CLI and D-Bus apply.

use gtk4::prelude::*;
use tililix_core::{check_title, TabId, TitleError, MAX_TITLE_CHARS};
use tililix_i18n::{gettext, gettext_f, ngettext_f};

use crate::tab::TabWidget;

/// Opens the rename popover for `tab` under `anchor`, or, with `None`, under
/// the tab's `AdwTab` when the bar shows, else under the window title.
///
/// Deferred to a low-priority idle: a popover menu or a tab click that asks
/// for it gives the terminal its focus back on a default-priority idle, which
/// would otherwise take the focus from the entry as soon as it opened.
pub(crate) fn open(tab: &TabWidget, anchor: Option<gtk4::Widget>) {
    let tab = tab.downgrade();
    let mut anchor = anchor;
    glib::idle_add_local_full(glib::Priority::LOW, move || {
        if let Some(tab) = tab.upgrade() {
            let anchor = anchor
                .take()
                .filter(WidgetExt::is_mapped)
                .or_else(|| default_anchor(&tab));
            if let Some(anchor) = anchor {
                show(&tab, &anchor);
            }
        }
        glib::ControlFlow::Break
    });
}

/// The tab's `AdwTab` if its window's bar is revealed, else that window's title.
fn default_anchor(tab: &TabWidget) -> Option<gtk4::Widget> {
    let (window, page) = crate::window::find_page_owner(tab.upcast_ref())?;
    window
        .tab_bar()
        .filter(|bar| bar.is_tabs_revealed())
        .and_then(|bar| crate::tab_bar::adw_tab_for(&bar, &page))
        .or_else(|| window.title_widget().map(Cast::upcast))
}

/// The title the tab shows now, the "Tab N" fallback included.
fn shown_title(tab: &TabWidget) -> String {
    let title = tab.focused_title();
    if title.is_empty() {
        // Translators: [default-title] Tab bar › Tab. Title of a tab whose program set none. {n}: the tab's position, e.g. `3`. Max 30 chars.
        gettext_f("Tab {n}", &[("n", &tab.tab_number())])
    } else {
        title
    }
}

/// The entry's warning tooltip while its text breaks a title rule.
fn error_text(error: TitleError) -> String {
    match error {
        // Translators: [error] Rename Tab popover › Warning icon tooltip. The typed title holds control characters. Max 40 chars.
        TitleError::Control => gettext("No control characters"),
        TitleError::TooLong => {
            let n: u32 = MAX_TITLE_CHARS.try_into().unwrap_or(u32::MAX);
            ngettext_f(
                // Translators: [error] Rename Tab popover › Warning icon tooltip. The typed title is too long. {n}: the limit, e.g. `256`. Max 40 chars.
                "At most {n} character",
                "At most {n} characters",
                n,
                &[("n", &n)],
            )
        }
    }
}

/// Builds and pops up the popover. Enter or a click elsewhere applies (blank
/// clears the custom title); Enter does nothing while the text is invalid, and
/// a click elsewhere drops invalid text. Escape cancels. The untouched text
/// changes nothing, so it never freezes an automatic title into a custom one.
fn show(tab: &TabWidget, anchor: &gtk4::Widget) {
    let Some(tid) = tab.tab_id() else {
        return;
    };
    let current = shown_title(tab);
    let entry = gtk4::Entry::builder()
        .text(&current)
        .width_chars(28)
        .build();
    // Translators: [a11y-name] Rename Tab popover › Text field. Read by screen readers for the field holding the tab's new title. Max 30 chars.
    entry.update_property(&[gtk4::accessible::Property::Label(&gettext("Tab title"))]);
    // The error lives inside the entry (icon + tooltip), not on a line of its
    // own, which would leave a gap under a valid title.
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    content.append(&entry);
    let popover = gtk4::Popover::builder()
        .child(&content)
        .position(gtk4::PositionType::Bottom)
        .build();
    popover.set_parent(anchor);

    // The icon slot always holds something (blank while the title is valid),
    // so the warning appearing never resizes the open popover: a resize was
    // seen to close it under X11.
    let pos = gtk4::EntryIconPosition::Secondary;
    let blank = gdk4::Paintable::new_empty(16, 16);
    entry.set_icon_from_paintable(pos, Some(&blank));
    entry.connect_changed(move |entry| {
        let problem = check_title(&entry.text()).err().map(error_text);
        entry.set_icon_tooltip_text(pos, problem.as_deref());
        // Only on a change of state: resetting the icon on every keystroke
        // was seen to stop Enter from activating.
        if problem.is_some() == entry.has_css_class("error") {
            return;
        }
        let invalid = if problem.is_some() {
            entry.add_css_class("error");
            entry.set_icon_from_icon_name(pos, Some("dialog-warning-symbolic"));
            gtk4::AccessibleInvalidState::True
        } else {
            entry.remove_css_class("error");
            entry.set_icon_from_paintable(pos, Some(&blank));
            gtk4::AccessibleInvalidState::False
        };
        let state = [gtk4::accessible::State::Invalid(invalid)];
        entry.update_state(&state);
        // Screen readers see the entry's inner text widget, not the entry.
        if let Some(text) = entry.delegate() {
            text.update_state(&state);
        }
    });
    let popover_weak = popover.downgrade();
    entry.connect_activate(move |entry| {
        if check_title(&entry.text()).is_err() {
            return;
        }
        if let Some(popover) = popover_weak.upgrade() {
            popover.popdown();
        }
    });
    // Escape is the only way out that keeps the old title; it reaches the
    // entry before the popover closes on it.
    let cancelled = std::rc::Rc::new(std::cell::Cell::new(false));
    let escape = gtk4::EventControllerKey::new();
    let flag = cancelled.clone();
    escape.connect_key_pressed(move |_, key, _, _| {
        if key == gdk4::Key::Escape {
            flag.set(true);
        }
        glib::Propagation::Proceed
    });
    entry.add_controller(escape);

    // Unparented on an idle, like the context popovers: `closed` fires while
    // GTK is still handling the event that closed it. The keyboard goes back
    // to the window's selected tab, which is not the renamed one when the
    // popover came from another tab's menu or double-click.
    let window = crate::window::find_page_owner(tab.upcast_ref()).map(|(w, _)| w.downgrade());
    let entry_weak = entry.downgrade();
    popover.connect_closed(move |popover| {
        let text = entry_weak.upgrade().map(|e| e.text());
        if let Some(text) = text.filter(|t| !cancelled.get() && *t != current) {
            if let Ok(title) = check_title(&text) {
                rename(tid, title);
            }
        }
        let popover = popover.clone();
        glib::idle_add_local_once(move || {
            if popover.parent().is_some() {
                popover.unparent();
            }
        });
        let selected = window.as_ref().and_then(|w| w.upgrade()?.selected_tab());
        if let Some(selected) = selected {
            refocus(&selected);
        }
    });
    popover.popup();
    entry.grab_focus();
    entry.select_region(0, -1);
}

/// Queues the gated focus grab for `tab`'s focused terminal.
fn refocus(tab: &TabWidget) {
    let app = gio::Application::default()
        .and_then(|a| a.downcast::<crate::application::Application>().ok());
    if let (Some(app), Some(tid)) = (app, tab.tab_id()) {
        crate::reconcile::queue_focus_grab(&app, tid, tab.focused_pane());
    }
}

/// Writes the checked title (`None` clears it) into the model and re-renders.
fn rename(tid: TabId, title: Option<String>) {
    let Some(app) = gio::Application::default()
        .and_then(|a| a.downcast::<crate::application::Application>().ok())
    else {
        return;
    };
    let summary = app.workspace().borrow_mut().set_custom_title(tid, title);
    match summary {
        Ok(summary) => crate::reconcile::apply(&app, &summary),
        Err(e) => log::debug!("rename: the tab went away first: {e}"),
    }
}
