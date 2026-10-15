//! Programs' clipboard requests (OSC 52, OSC 1337 Copy, OSC 5522): the deny
//! switches in tililix-vt, the ordered rule from `tililix_core::clipboard`,
//! the permission dialogs and the read answers.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use libadwaita::prelude::{AdwDialogExt, AlertDialogExt};
use tililix_core::clipboard::{decide, ClipboardConfig, ClipboardDecision};
use tililix_vt::clipboard::{ClipboardRead, ClipboardShared, ClipboardTarget, ClipboardWrite};

/// The dialogs' default and close response.
const DENY: &str = "deny";
/// The response that acts.
const ALLOW: &str = "allow";

/// A write waiting in its dialog; a later write replaces `pending` and the
/// preview, so Allow applies only what was shown.
struct WriteDialog {
    dialog: libadwaita::AlertDialog,
    preview: PreviewWidgets,
    pending: Rc<RefCell<ClipboardWrite>>,
}

/// A dialog's preview: the escaped text and the "+N more characters" line.
struct PreviewWidgets {
    text: gtk4::Label,
    more: gtk4::Label,
}

impl PreviewWidgets {
    /// The text label is selectable for copying by hand but never
    /// focusable: focus landing in it would select the text, which sets the
    /// primary selection to untrusted content.
    fn new() -> Self {
        let text = gtk4::Label::new(None);
        text.set_wrap(true);
        text.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        text.set_xalign(0.0);
        text.set_margin_top(6);
        text.set_margin_bottom(6);
        text.set_margin_start(8);
        text.set_margin_end(8);
        text.set_selectable(true);
        text.set_focusable(false);
        text.add_css_class("monospace");
        let more = gtk4::Label::new(None);
        more.set_xalign(0.0);
        more.add_css_class("dim-label");
        Self { text, more }
    }

    /// Shows `text` cut and escaped (`tililix_core::clipboard::preview`);
    /// `None` is a clear.
    fn show(&self, text: Option<&str>) {
        let Some(text) = text else {
            self.text.set_text("(empty: the clipboard will be cleared)");
            self.more.set_visible(false);
            return;
        };
        let preview = tililix_core::clipboard::preview(text);
        self.text.set_text(&preview.text);
        self.more
            .set_text(&format!("+{} more characters", preview.hidden_chars));
        self.more.set_visible(preview.hidden_chars > 0);
    }
}

/// An `AlertDialog` in the style of the paste warnings: the preview in a
/// scrolled frame, its "+N more" line, then "Don't ask again in this tab";
/// Deny is the default and the close response.
fn permission_dialog(
    heading: &str,
    preview: &PreviewWidgets,
    dont_ask: &gtk4::CheckButton,
) -> libadwaita::AlertDialog {
    let dialog = libadwaita::AlertDialog::new(Some(heading), None);
    dialog.set_prefer_wide_layout(true);

    let scrolled = gtk4::ScrolledWindow::new();
    scrolled.set_child(Some(&preview.text));
    scrolled.set_max_content_height(200);
    scrolled.set_propagate_natural_height(true);
    scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    let frame = gtk4::Frame::new(None);
    frame.set_child(Some(&scrolled));

    let extra = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    extra.set_margin_start(12);
    extra.set_margin_end(12);
    // AlertDialog sizes itself to its buttons; a minimum width on the
    // content is the only way to widen it.
    extra.set_width_request(460);
    extra.append(&frame);
    extra.append(&preview.more);
    extra.append(dont_ask);
    dialog.set_extra_child(Some(&extra));

    dialog.add_response(DENY, "Deny");
    dialog.add_response(ALLOW, "Allow");
    dialog.set_default_response(Some(DENY));
    dialog.set_close_response(DENY);
    dialog
}

/// Runs `then` once the current signal emission is over.
///
/// libadwaita (1.9) emits `closed` before `response`: a button click closes
/// the dialog and only then emits its response, and Escape's close response
/// is emitted by `closed`'s own class handler, after the connected ones. A
/// `closed` handler that acted at once would take the dialog before its
/// response could, so an Allow click would be lost. Deferred, the response
/// always wins and the `closed` handler only catches a close without one.
fn after_response(then: impl FnOnce() + 'static) {
    glib::idle_add_local_once(then);
}

/// The pane's side of its programs' clipboard requests.
#[derive(Default)]
pub(in crate::terminal_widget) struct ClipboardState {
    /// The terminal's deny switches and pending-read count; set once, in
    /// `constructed`, before the parse thread starts.
    shared: RefCell<Option<Arc<ClipboardShared>>>,
    /// The pane is closing: later requests, and clipboard reads still in
    /// flight, do nothing.
    closed: Cell<bool>,
    /// The open write dialog, if any.
    write_dialog: RefCell<Option<WriteDialog>>,
}

impl ClipboardState {
    /// This pane's open clipboard dialogs.
    fn dialogs(&self) -> Vec<libadwaita::AlertDialog> {
        self.write_dialog
            .borrow()
            .iter()
            .map(|open| open.dialog.clone())
            .collect()
    }

    /// Takes the write dialog out if it is `dialog`; false when it is
    /// already gone (answered, dismissed, closed with its pane or by Deny),
    /// and the caller must then do nothing.
    fn take_write_dialog(&self, dialog: &libadwaita::AlertDialog) -> bool {
        let mut slot = self.write_dialog.borrow_mut();
        if slot.as_ref().is_some_and(|open| &open.dialog == dialog) {
            *slot = None;
            true
        } else {
            false
        }
    }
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

    /// The tab this pane is in now, whose "Don't ask again" flags apply.
    fn clipboard_tab(&self) -> Option<crate::tab::TabWidget> {
        self.obj()
            .ancestor(crate::tab::TabWidget::static_type())
            .and_downcast::<crate::tab::TabWidget>()
    }

    /// Rule 1's "in use": the pane has the keyboard in the active window,
    /// or the active window's focus is inside one of its own clipboard
    /// dialogs.
    fn has_clipboard_focus(&self) -> bool {
        if self.is_focused_pane() {
            return true;
        }
        let Some(window) = self.obj().root().and_downcast::<gtk4::Window>() else {
            return false;
        };
        if !window.is_active() {
            return false;
        }
        let Some(focus) = GtkWindowExt::focus(&window) else {
            return false;
        };
        self.clip.dialogs().iter().any(|dialog| {
            &focus == dialog.upcast_ref::<gtk4::Widget>() || focus.is_ancestor(dialog)
        })
    }

    /// Applies a program's write by the ordered rule.
    pub(super) fn apply_clipboard_write(&self, write: ClipboardWrite) {
        if self.clip.closed.get() {
            return;
        }
        let policy = current_config().write;
        let in_use = self.has_clipboard_focus();
        let tab_allowed = self
            .clipboard_tab()
            .is_some_and(|tab| tab.imp().clipboard_write_allowed.get());
        match decide(policy, in_use, tab_allowed) {
            ClipboardDecision::Refuse => {
                log::info!("dropped a clipboard write (pane in use: {in_use}, writes: {policy:?})")
            }
            ClipboardDecision::Act => self.set_clipboard(&write),
            ClipboardDecision::Prompt => self.ask_clipboard_write(write),
        }
    }

    /// Sets or clears the write's clipboard. Text on the clipboard emits
    /// `copied`, whose tab handler shows the copy toast when "Confirm
    /// Copies" is on; the primary selection changes silently, as it does
    /// when text is selected.
    fn set_clipboard(&self, write: &ClipboardWrite) {
        let obj = self.obj();
        let clipboard = match write.target {
            ClipboardTarget::Clipboard => obj.clipboard(),
            ClipboardTarget::Primary => obj.primary_clipboard(),
        };
        match &write.text {
            Some(text) => {
                clipboard.set_text(text);
                if write.target == ClipboardTarget::Clipboard {
                    obj.emit_by_name::<()>("copied", &[]);
                }
            }
            None => {
                if let Err(e) = clipboard.set_content(None::<&gtk4::gdk::ContentProvider>) {
                    log::warn!("could not clear the clipboard: {e}");
                }
            }
        }
    }

    /// Asks before applying `write`; with the dialog already open, `write`
    /// replaces the pending one and its preview. A dismissal drops it.
    fn ask_clipboard_write(&self, write: ClipboardWrite) {
        if let Some(open) = self.clip.write_dialog.borrow().as_ref() {
            open.preview.show(write.text.as_deref());
            *open.pending.borrow_mut() = write;
            return;
        }
        let preview = PreviewWidgets::new();
        preview.show(write.text.as_deref());
        let pending = Rc::new(RefCell::new(write));
        let dont_ask = gtk4::CheckButton::with_label("Don't ask again in this tab");
        let dialog = permission_dialog(
            "Allow this pane to set your clipboard?",
            &preview,
            &dont_ask,
        );

        let weak = self.obj().downgrade();
        let shown = Rc::clone(&pending);
        dialog.connect_response(None, move |dialog, response| {
            let Some(widget) = weak.upgrade() else {
                return;
            };
            let imp = widget.imp();
            if !imp.clip.take_write_dialog(dialog) || response != ALLOW {
                return;
            }
            if dont_ask.is_active() {
                if let Some(tab) = imp.clipboard_tab() {
                    tab.imp().clipboard_write_allowed.set(true);
                }
            }
            imp.set_clipboard(&shown.borrow());
        });
        let weak = self.obj().downgrade();
        dialog.connect_closed(move |dialog| {
            let (weak, dialog) = (weak.clone(), dialog.clone());
            after_response(move || {
                if let Some(widget) = weak.upgrade() {
                    // Closed without a choice: the write is dropped.
                    widget.imp().clip.take_write_dialog(&dialog);
                }
            });
        });

        *self.clip.write_dialog.borrow_mut() = Some(WriteDialog {
            dialog: dialog.clone(),
            preview,
            pending,
        });
        let obj = self.obj();
        dialog.present(Some(&*obj));
    }

    /// Closes this pane's clipboard dialogs without acting on them and
    /// stops its later requests: a pending write is dropped, a pending read
    /// gets no answer. The state lets go before `force_close`, so whatever
    /// the dialogs emit while closing does nothing.
    pub(super) fn close_clipboard_dialogs(&self) {
        self.clip.closed.set(true);
        let write = self.clip.write_dialog.take();
        if let Some(open) = write {
            open.dialog.force_close();
        }
    }

    /// A direction set to Deny closes its open dialog the Deny way: the
    /// pending write is dropped.
    fn deny_open_dialogs(&self, config: &ClipboardConfig) {
        if config.writes_denied() {
            let open = self.clip.write_dialog.take();
            if let Some(open) = open {
                open.dialog.force_close();
            }
        }
    }
}

impl crate::terminal_widget::TerminalWidget {
    /// Applies a changed `[clipboard]` config: the switches, and a dialog of
    /// a direction now set to Deny closes the Deny way.
    pub(crate) fn apply_clipboard_config(&self, config: &ClipboardConfig) {
        let imp = self.imp();
        if let Some(shared) = imp.clip.shared.borrow().as_ref() {
            apply_switches(shared, config);
        }
        imp.deny_open_dialogs(config);
    }

    /// Closes this pane's clipboard dialogs; the pane is closing.
    pub(crate) fn close_clipboard_dialogs(&self) {
        self.imp().close_clipboard_dialogs();
    }
}
