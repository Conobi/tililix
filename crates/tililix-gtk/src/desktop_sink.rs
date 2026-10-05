//! The seam between in-app attention and desktop notification backends.

use tililix_core::notify::DesktopNotification;
use tililix_core::PaneId;

/// Where `Desktop` deliveries go.
///
/// Called on the GTK main thread, never re-entrantly, with no `RefCell`
/// borrow of the application held, so an implementation may call back into
/// `Application`. Text is already sanitised plain text. A backend that
/// renders markup must escape it. The core has already rate-limited and
/// deduplicated: a backend must not drop or delay posts on its own account.
pub(crate) trait DesktopSink {
    /// Shows `notification`, replacing the pane's previous one if still live.
    ///
    /// `target` is the `app.focus-pane` parameter for the pane: wire it as
    /// the default action. A backend that receives an activation token must
    /// call `gtk::Window::set_startup_id` on
    /// [`crate::notifications::window_for_target`]'s window before
    /// activating the action. `window` is the pane's window at post time.
    fn post(
        &self,
        notification: &DesktopNotification,
        target: &str,
        window: Option<&crate::window::Window>,
    );

    /// Whether a notification server can show posts now. A server that the
    /// bus starts on the first post counts. Routing reads this.
    fn available(&self) -> bool;

    /// Withdraws the pane's live notification. A no-op when there is none.
    fn withdraw(&self, pane: PaneId);

    /// Withdraws every live notification (clean shutdown).
    fn withdraw_all(&self);
}

/// The sink until a backend is installed: drops every post.
pub(crate) struct NullDesktopSink;

impl DesktopSink for NullDesktopSink {
    fn post(
        &self,
        notification: &DesktopNotification,
        _target: &str,
        _window: Option<&crate::window::Window>,
    ) {
        log::debug!(
            "no desktop notification backend; dropped one from pane {}",
            notification.pane
        );
    }

    fn available(&self) -> bool {
        false
    }

    fn withdraw(&self, _pane: PaneId) {}

    fn withdraw_all(&self) {}
}
