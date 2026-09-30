//! The rename popover: a title entry under a tab, or under the window title
//! while the tab bar is hidden.
//!
//! libadwaita keeps `AdwTab`'s label private, so a title cannot be edited in
//! place; a popover anchored to the tab stands in for it. The title rules are
//! core's [`check_title`], the same the CLI and D-Bus apply.

use gtk4::prelude::*;
use tililix_core::{check_title, TabId, TitleError, MAX_TITLE_CHARS};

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
        format!("Tab {}", tab.tab_number())
    } else {
        title
    }
}

/// The line shown under the entry while its text breaks a title rule.
fn error_text(error: TitleError) -> String {
    match error {
        TitleError::Control => "No control characters".into(),
        TitleError::TooLong => format!("At most {MAX_TITLE_CHARS} characters"),
    }
}

/// Builds and pops up the popover. Enter applies (blank clears the custom
/// title) and does nothing while the text is invalid; Escape and a click
/// elsewhere cancel. Enter on the untouched text changes nothing, so it never
/// freezes an automatic title into a custom one.
fn show(tab: &TabWidget, anchor: &gtk4::Widget) {
    let Some(tid) = tab.tab_id() else {
        return;
    };
    let current = shown_title(tab);
    let entry = gtk4::Entry::builder()
        .text(&current)
        .width_chars(28)
        .build();
    entry.update_property(&[gtk4::accessible::Property::Label("Tab title")]);
    // Always shown, empty while the text is valid: showing or hiding it
    // resizes the popover, and an open popover resized under X11 was seen
    // to close.
    let error = gtk4::Label::builder().xalign(0.0).build();
    error.add_css_class("error");
    error.add_css_class("caption");
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    content.append(&entry);
    content.append(&error);
    let popover = gtk4::Popover::builder()
        .child(&content)
        .position(gtk4::PositionType::Bottom)
        .build();
    popover.set_parent(anchor);

    entry.connect_changed(move |entry| match check_title(&entry.text()) {
        Ok(_) => {
            entry.remove_css_class("error");
            error.set_text("");
        }
        Err(e) => {
            entry.add_css_class("error");
            error.set_text(&error_text(e));
        }
    });
    let popover_weak = popover.downgrade();
    entry.connect_activate(move |entry| {
        let text = entry.text();
        let Ok(title) = check_title(&text) else {
            return;
        };
        if text != current {
            rename(tid, title);
        }
        if let Some(popover) = popover_weak.upgrade() {
            popover.popdown();
        }
    });

    // Unparented on an idle, like the context popovers: `closed` fires while
    // GTK is still handling the event that closed it. The keyboard goes back
    // to the window's selected tab, which is not the renamed one when the
    // popover came from another tab's menu or double-click.
    let window = crate::window::find_page_owner(tab.upcast_ref()).map(|(w, _)| w.downgrade());
    popover.connect_closed(move |popover| {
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
