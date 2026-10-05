//! Desktop notifications through `GNotification`: GNOME Shell's
//! `org.gtk.Notifications` on the host, the notification portal in a sandbox.

use std::cell::RefCell;
use std::collections::HashMap;

use gtk4::prelude::*;
use tililix_core::notify::DesktopNotification;
use tililix_core::PaneId;

use crate::application::Application;

/// Posts each pane's notification under the id = its focus target, which
/// is the same for every post from the pane, so a newer post replaces the
/// older.
pub(super) struct GioSink {
    app: glib::WeakRef<Application>,
    /// Each pane's live notification id.
    live: RefCell<HashMap<PaneId, String>>,
}

impl GioSink {
    pub(super) fn new(app: &Application) -> Self {
        Self {
            app: app.downgrade(),
            live: RefCell::default(),
        }
    }

    /// The body is plain text on every GNotification path (GNOME Shell and
    /// the version-1 portals render no markup). Priority stays normal: urgent
    /// would bypass Do Not Disturb.
    pub(super) fn post(&self, notification: &DesktopNotification, target: &str) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.send_notification(Some(target), &build(notification, target));
        self.live
            .borrow_mut()
            .insert(notification.pane, target.to_owned());
    }

    pub(super) fn withdraw(&self, pane: PaneId) {
        let id = self.live.borrow_mut().remove(&pane);
        if let (Some(app), Some(id)) = (self.app.upgrade(), id) {
            app.withdraw_notification(&id);
        }
    }

    pub(super) fn withdraw_all(&self) {
        let ids: Vec<String> = self.live.borrow_mut().drain().map(|(_, id)| id).collect();
        if let Some(app) = self.app.upgrade() {
            for id in ids {
                app.withdraw_notification(&id);
            }
        }
    }
}

/// The notification for `notification`, activating `app.focus-pane` with
/// `target`. Its icon is the application's own, named by the constant app
/// id, never by anything a terminal sent; a theme without it shows the
/// server's default.
fn build(notification: &DesktopNotification, target: &str) -> gio::Notification {
    let n = gio::Notification::new(&notification.summary);
    if !notification.body.is_empty() {
        n.set_body(Some(&notification.body));
    }
    n.set_icon(&gio::ThemedIcon::new(tililix_core::APP_ID));
    n.set_priority(gio::NotificationPriority::Normal);
    n.set_default_action_and_target_value("app.focus-pane", Some(&target.to_variant()));
    n
}
