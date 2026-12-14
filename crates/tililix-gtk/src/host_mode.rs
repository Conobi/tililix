//! The app's one `HostMode`: whether panes run through the host agent.
//!
//! The decision is made by the first pane spawn, but the agent start is kicked
//! off at application start-up on a background thread so the first pane usually
//! finds it ready (the two take the same lock; the handshake is capped at 2 s).

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use gtk4::prelude::*;
use tililix_i18n::gettext;
use tililix_pty::client::AgentClient;
use tililix_pty::mode::{FallbackReason, HostMode};

static MODE: OnceLock<HostMode> = OnceLock::new();

fn mode() -> &'static HostMode {
    MODE.get_or_init(HostMode::detect)
}

/// The agent a pane spawned now runs on, or `None` for a local child. The call
/// that falls back schedules the one-time notice on the main loop. Any thread.
pub(crate) fn select() -> Option<Arc<AgentClient>> {
    let selection = mode().select();
    if let Some(reason) = selection.fallback {
        report(reason);
    }
    selection.client
}

/// Reports why a pane runs in the sandbox although the agent was wanted. Only
/// the first report of the app instance shows a notice. Any thread.
pub(crate) fn report(reason: FallbackReason) {
    if lock_notice().raise(reason) {
        glib::MainContext::default().invoke(|| {
            glib::timeout_add_local_once(NOTICE_DELAY, show_pending);
        });
    }
}

/// The notice's one-time bookkeeping, apart from the widgets so it is testable.
#[derive(Default)]
struct NoticeState {
    raised: bool,
    pending: Option<FallbackReason>,
    waiting_for_window: bool,
}

impl NoticeState {
    /// Records `reason` as the notice to show; `false` when one was raised before.
    fn raise(&mut self, reason: FallbackReason) -> bool {
        if self.raised {
            return false;
        }
        self.raised = true;
        self.pending = Some(reason);
        true
    }

    /// The notice not shown yet, if any.
    fn take(&mut self) -> Option<FallbackReason> {
        self.pending.take()
    }

    /// Puts back a notice no window could show.
    fn keep(&mut self, reason: FallbackReason) {
        self.pending = Some(reason);
    }

    /// Whether the caller must start watching for a window (once at a time).
    fn start_waiting(&mut self) -> bool {
        !std::mem::replace(&mut self.waiting_for_window, true)
    }

    fn stop_waiting(&mut self) {
        self.waiting_for_window = false;
    }
}

static NOTICE: std::sync::Mutex<NoticeState> = std::sync::Mutex::new(NoticeState {
    raised: false,
    pending: None,
    waiting_for_window: false,
});

fn lock_notice() -> std::sync::MutexGuard<'static, NoticeState> {
    NOTICE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts the agent in the background, so the first pane does not wait for the
/// whole handshake. A no-op outside a Flatpak. Call once from `startup`.
pub(crate) fn warm_up() {
    let spawned = std::thread::Builder::new()
        .name("tililix-agent-start".into())
        .spawn(|| {
            let _ = select();
        });
    if let Err(e) = spawned {
        log::warn!("cannot start the agent warm-up thread: {e}");
    }
}

/// How long to wait for a window before showing the notice: the first pane is
/// built while its window is still being created.
const NOTICE_DELAY: Duration = Duration::from_millis(500);

/// Shows the pending notice on the main loop. With no window to show it in, it
/// stays pending and shows when the next window is added.
fn show_pending() {
    let Some(reason) = lock_notice().take() else {
        return;
    };
    let app = gio::Application::default().and_downcast::<crate::application::Application>();
    let shown = app
        .as_ref()
        .is_some_and(|app| app.toast_host_notice(&notice_title(), &notice_body(&reason)));
    if shown {
        return;
    }
    lock_notice().keep(reason);
    let Some(app) = app else {
        return;
    };
    if lock_notice().start_waiting() {
        let handler = std::rc::Rc::new(std::cell::Cell::new(None::<glib::SignalHandlerId>));
        let id = app.connect_window_added({
            let handler = std::rc::Rc::clone(&handler);
            move |app, _| {
                if let Some(id) = handler.take() {
                    app.disconnect(id);
                }
                lock_notice().stop_waiting();
                glib::timeout_add_local_once(NOTICE_DELAY, show_pending);
            }
        });
        handler.set(Some(id));
    }
}

fn notice_title() -> String {
    // Translators: [toast] Sandbox shell notification › Title. Shown once when Tililix, running as a Flatpak, cannot use the host shell: new panes run inside its sandbox, where the user's own shell (zsh, fish…) and installed programs are missing. Max 40 chars.
    gettext("Your shell and programs are unavailable")
}

fn notice_body(reason: &FallbackReason) -> String {
    match reason {
        FallbackReason::CannotStart(_) => {
            // Translators: [toast] Sandbox shell notification › Body. The helper that starts host shells could not be started, most likely because Tililix lost its permission to talk to org.freedesktop.Flatpak; keep that name as written.
            gettext("Panes run inside the Flatpak sandbox because the host helper did not start. Check that Tililix may talk to org.freedesktop.Flatpak.")
        }
        FallbackReason::NoAnswer => {
            // Translators: [toast] Sandbox shell notification › Body. The helper that starts host shells did not answer in time.
            gettext("Panes run inside the Flatpak sandbox because the host helper did not answer in time.")
        }
        FallbackReason::VersionMismatch => {
            gettext(
                // Translators: [toast] Sandbox shell notification › Body. The helper that starts host shells belongs to another Tililix version than the app.
                "Panes run inside the Flatpak sandbox because the host helper is from another Tililix version.",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notice_is_raised_once_and_stays_pending_until_a_window_shows_it() {
        let mut state = NoticeState::default();
        assert!(state.raise(FallbackReason::NoAnswer));
        assert!(!state.raise(FallbackReason::VersionMismatch), "once only");
        let reason = state.take().expect("pending");
        assert_eq!(reason, FallbackReason::NoAnswer, "the first reason wins");
        assert!(state.take().is_none());
        state.keep(reason);
        assert!(state.take().is_some(), "kept for the next window");
        assert!(!state.raise(FallbackReason::NoAnswer), "still only once");
    }

    #[test]
    fn only_one_window_watch_runs_at_a_time() {
        let mut state = NoticeState::default();
        assert!(state.start_waiting());
        assert!(!state.start_waiting());
        state.stop_waiting();
        assert!(state.start_waiting());
    }

    #[test]
    fn every_reason_has_its_own_short_body_and_the_title_fits_a_toast() {
        let bodies = [
            notice_body(&FallbackReason::CannotStart("x".into())),
            notice_body(&FallbackReason::NoAnswer),
            notice_body(&FallbackReason::VersionMismatch),
        ];
        assert_eq!(
            bodies
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            3
        );
        assert!(bodies[0].contains("org.freedesktop.Flatpak"));
        assert!(notice_title().chars().count() <= 40);
        assert!(
            bodies.iter().all(|b| !b.contains('\n')),
            "only the first line of a toast shows"
        );
    }
}
