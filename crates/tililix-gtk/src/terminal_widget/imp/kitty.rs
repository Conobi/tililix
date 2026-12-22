//! The pane's Kitty host: the request sink that serves file reads and image decodes, the file
//! media switch, and the guard that cancels a clipboard read when its asker leaves the foreground.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use glib::subclass::prelude::*;
use tililix_core::bench::LockSite;
use tililix_engine::effects::RequestId;
use tililix_engine::graphics::request::FileMediums;
use tililix_pty::eventfd::EventFd;
use tililix_pty::writer::PtyWriter;
use tililix_pty::PtyProcess;
use tililix_term::asker_guard::{AskerGuard, Identity};
use tililix_term::kitty_host::{KittyHost, RequestPort};
use tililix_term::medium_gate::{gather, MediumGate};
use tililix_term::pane_port::PanePort;
use tililix_term::shared::TerminalShared;
use tililix_term::wake::WakeSink;

/// How often a pending clipboard read re-checks who holds the foreground.
const ASKER_POLL: Duration = Duration::from_secs(1);

/// What the pane keeps of its Kitty host.
#[derive(Default)]
pub(in crate::terminal_widget) struct KittyState {
    /// How answers reach the terminal; set once the PTY starts.
    pub(super) port: RefCell<Option<Arc<dyn RequestPort>>>,
    /// The file media decision, read by the host when it serves a request.
    mediums: Arc<AtomicBool>,
    /// The clipboard reads waiting on a dialog and who asked each.
    pub(super) asker: RefCell<AskerGuard>,
    /// The poll that runs while `asker` is not empty.
    asker_timer: RefCell<Option<glib::SourceId>>,
}

impl super::TerminalWidget {
    /// Installs the pane's request sink: a [`KittyHost`] answering through a [`PanePort`].
    pub(super) fn start_kitty_host(
        &self,
        shared: &Arc<TerminalShared>,
        writer: &Arc<PtyWriter>,
        wakeup: &Arc<EventFd>,
        wake: &Arc<dyn WakeSink>,
    ) {
        let port = Arc::new(PanePort::new(
            shared,
            Arc::clone(writer),
            Arc::clone(wakeup),
            Arc::clone(wake),
        ));
        let mediums = Arc::clone(&self.kitty.mediums);
        let host = KittyHost::new(
            port.clone(),
            Arc::new(move || {
                if mediums.load(Ordering::Relaxed) {
                    FileMediums::On
                } else {
                    FileMediums::Off
                }
            }),
        );
        self.with_terminal(LockSite::Other, |t| {
            t.set_request_sink(Box::new(move |id, request| host.dispatch(id, request)));
        });
        *self.kitty.port.borrow_mut() = Some(port);
    }

    /// Decides whether programs may name local files in this pane and tells the engine.
    pub(super) fn apply_file_mediums(&self, process: &PtyProcess, setting: bool) {
        let decision = MediumGate::decide(&gather(process, setting));
        self.kitty
            .mediums
            .store(decision == FileMediums::On, Ordering::Relaxed);
        let pushed = self.with_terminal(LockSite::Other, |t| t.set_file_mediums(decision));
        if let Some(Err(e)) = pushed {
            log::warn!("the engine refused the file media switch: {e}");
        }
    }

    /// The identity of whoever holds the pane's foreground now; `None` when unreadable.
    pub(super) fn foreground_identity(&self) -> Option<Identity> {
        let process = self.io.pty_process.borrow();
        Identity::of(&process.as_ref()?.foreground_state())
    }

    /// Starts the poll that cancels a read whose asker left the foreground; a no-op while armed.
    pub(super) fn arm_asker_poll(&self) {
        if self.kitty.asker_timer.borrow().is_some() {
            return;
        }
        let weak = self.obj().downgrade();
        let id = glib::timeout_add_local(ASKER_POLL, move || {
            let Some(widget) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let imp = widget.imp();
            imp.check_clipboard_asker();
            if imp.kitty.asker.borrow().is_empty() {
                imp.kitty.asker_timer.borrow_mut().take();
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        *self.kitty.asker_timer.borrow_mut() = Some(id);
    }

    /// Cancels the pending reads whose asker no longer holds the foreground: the dialog closes
    /// and the program gets the empty answer.
    pub(super) fn check_clipboard_asker(&self) {
        if self.kitty.asker.borrow().is_empty() {
            return;
        }
        let now = self.foreground_identity();
        let gone: Vec<RequestId> = self
            .kitty
            .asker
            .borrow_mut()
            .foreground_changed(now.as_ref());
        for id in gone {
            self.cancel_clipboard_read_by_host(id);
        }
    }

    /// Stops the asker poll with the pane.
    pub(super) fn stop_asker_poll(&self) {
        if let Some(id) = self.kitty.asker_timer.take() {
            id.remove();
        }
    }
}

impl crate::terminal_widget::TerminalWidget {
    /// A hot reload of the profile's `kitty_file_mediums`.
    pub(crate) fn apply_kitty_file_mediums(&self, setting: bool) {
        let imp = self.imp();
        if let Some(process) = imp.io.pty_process.borrow().as_ref() {
            imp.apply_file_mediums(process, setting);
        }
    }
}
