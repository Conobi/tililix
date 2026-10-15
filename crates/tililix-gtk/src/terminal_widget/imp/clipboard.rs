//! Programs' clipboard requests (OSC 52, OSC 1337 Copy, OSC 5522): the deny
//! switches in tililix-vt, the ordered rule from `tililix_core::clipboard`,
//! the permission dialogs and the read answers.

use std::cell::RefCell;
use std::sync::Arc;

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::clipboard::ClipboardConfig;
use tililix_vt::clipboard::{ClipboardRead, ClipboardShared};

/// The pane's side of its programs' clipboard requests.
#[derive(Default)]
pub(in crate::terminal_widget) struct ClipboardState {
    /// The terminal's deny switches and pending-read count; set once, in
    /// `constructed`, before the parse thread starts.
    shared: RefCell<Option<Arc<ClipboardShared>>>,
}

/// The app's `[clipboard]` settings; the defaults outside an application.
fn current_config() -> ClipboardConfig {
    gio::Application::default()
        .and_then(|app| app.downcast::<crate::application::Application>().ok())
        .map(|app| app.clipboard_config())
        .unwrap_or_default()
}

/// Mirrors `config`'s Deny settings into the terminal's switches; Allow and
/// Ask are read from the config when a request is applied.
fn apply_switches(shared: &ClipboardShared, config: &ClipboardConfig) {
    shared.set_writes_denied(config.writes_denied());
    shared.set_reads_denied(config.reads_denied());
}

impl super::TerminalWidget {
    /// Keeps the terminal's switches and sets them from the config, so the
    /// first byte the parse thread feeds already follows it.
    pub(super) fn attach_clipboard(&self, shared: Arc<ClipboardShared>) {
        apply_switches(&shared, &current_config());
        *self.clip.shared.borrow_mut() = Some(shared);
    }

    /// Answers `read` with `text` as one input entry (never dropped by the
    /// reply cap, never in the debug PTY log) and frees its slot in
    /// tililix-vt's pending count.
    pub(super) fn answer_clipboard_read(&self, read: &ClipboardRead, text: &str) {
        self.send_unlogged_pty_bytes(&read.answer(text));
        if let Some(shared) = self.clip.shared.borrow().as_ref() {
            shared.read_answered();
        }
    }
}

impl crate::terminal_widget::TerminalWidget {
    /// Applies a changed `[clipboard]` config to this pane's switches.
    pub(crate) fn apply_clipboard_config(&self, config: &ClipboardConfig) {
        if let Some(shared) = self.imp().clip.shared.borrow().as_ref() {
            apply_switches(shared, config);
        }
    }
}
