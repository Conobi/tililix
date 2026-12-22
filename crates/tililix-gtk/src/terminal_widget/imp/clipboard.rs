//! Programs' clipboard requests (OSC 52, OSC 1337 Copy, OSC 5522): the deny
//! switches in the engine's policy, the ordered rule from `tililix_core::clipboard`,
//! the permission dialogs and the read answers.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use libadwaita::prelude::{AdwDialogExt, AlertDialogExt};
use tililix_core::clipboard::{decide, AllowGate, ClipboardConfig, ClipboardDecision};
use tililix_engine::clipboard::{ClipboardTarget, ClipboardWrite};
use tililix_engine::effects::{Answer, ClipboardContents, RequestId};
use tililix_i18n::{gettext, ngettext_f, pgettext};
use tililix_term::events::PendingClipboardRead;
use tililix_term::kitty_host::engine_policy;

/// How long a program's read waits for the clipboard owner's text before it
/// is answered empty: an owner that stalls mid-transfer never completes the
/// read, which would keep the pane's later reads refused without a dialog.
const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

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
    allow: Rc<AllowDelay>,
}

/// A read waiting in its dialog; whatever closes the dialog answers it.
struct ReadDialog {
    dialog: libadwaita::AlertDialog,
    read: PendingClipboardRead,
}

/// A dialog's preview (see `crate::dialog_preview`): the escaped text, then
/// the "+N more characters" line.
struct PreviewWidgets {
    root: gtk4::Box,
    text: gtk4::Label,
    more: gtk4::Label,
}

impl PreviewWidgets {
    fn new() -> Self {
        let crate::dialog_preview::PreviewBox { root, text } =
            crate::dialog_preview::preview_box("", None);
        let more = gtk4::Label::new(None);
        more.set_xalign(0.0);
        more.add_css_class("dim-label");
        root.append(&more);
        Self { root, text, more }
    }

    /// Shows `text` cut and escaped (`tililix_core::clipboard::preview`);
    /// `None` is a clear.
    fn show(&self, text: Option<&str>) {
        let Some(text) = text else {
            self.text
                // Translators: [label, security] Clipboard dialog › Preview. Shown instead of the text when the program asks to empty the clipboard.
                .set_text(&gettext("(empty: the clipboard will be cleared)"));
            self.more.set_visible(false);
            return;
        };
        let preview = tililix_core::clipboard::preview(text);
        self.text.set_text(&preview.text);
        let n: u32 = preview.hidden_chars.try_into().unwrap_or(u32::MAX);
        self.more.set_text(&ngettext_f(
            // Translators: [label] Clipboard dialog › Preview. Under a cut preview of the text. {n}: characters not shown, e.g. `120`.
            "+{n} more character",
            "+{n} more characters",
            n,
            &[("n", &n)],
        ));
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
    preview.root.append(dont_ask);
    dialog.set_extra_child(Some(&preview.root));

    // Translators: [dialog-response, security] Clipboard dialog. Refuses the program's clipboard request. Max 20 chars.
    let deny = pgettext("dialog", "Deny");
    dialog.add_response(DENY, &deny);
    // Translators: [dialog-response, security] Clipboard dialog. Lets the program set or read the clipboard this once. Max 20 chars.
    let allow = pgettext("dialog", "Allow");
    dialog.add_response(ALLOW, &allow);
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

/// A dialog's Allow, disabled for [`tililix_core::clipboard::ALLOW_DELAY_MS`]
/// after each preview is shown, so a program cannot swap the text just
/// before the user's click. Holds the dialog weakly: the dialog's handlers
/// hold this.
struct AllowDelay {
    dialog: glib::WeakRef<libadwaita::AlertDialog>,
    gate: Cell<AllowGate>,
    /// The pending delay's source; taken out when it fires, so what is left
    /// here is always live and safe to remove.
    timer: RefCell<Option<glib::SourceId>>,
}

impl AllowDelay {
    /// Starts disabled, with the first preview's delay running.
    fn new(dialog: &libadwaita::AlertDialog) -> Rc<Self> {
        let delay = Rc::new(Self {
            dialog: dialog.downgrade(),
            gate: Cell::new(AllowGate::default()),
            timer: RefCell::new(None),
        });
        delay.restart();
        delay
    }

    /// A new preview is on screen: Allow is disabled and only this
    /// preview's delay enables it again; an earlier delay is cancelled.
    fn restart(self: &Rc<Self>) {
        let mut gate = self.gate.get();
        let seq = gate.show_new();
        self.gate.set(gate);
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.set_response_enabled(ALLOW, false);
        }
        if let Some(earlier) = self.timer.take() {
            earlier.remove();
        }
        let weak = Rc::downgrade(self);
        let delay = std::time::Duration::from_millis(tililix_core::clipboard::ALLOW_DELAY_MS);
        let timer = glib::timeout_add_local_once(delay, move || {
            if let Some(this) = weak.upgrade() {
                // Fired: the source is gone, so it must not be removed later.
                this.timer.replace(None);
                this.arm(seq);
            }
        });
        *self.timer.borrow_mut() = Some(timer);
    }

    /// Enables Allow for preview `seq`, unless a newer one replaced it.
    fn arm(&self, seq: u64) {
        let mut gate = self.gate.get();
        if gate.arm(seq) {
            self.gate.set(gate);
            if let Some(dialog) = self.dialog.upgrade() {
                dialog.set_response_enabled(ALLOW, true);
            }
        }
    }

    /// The sequence number of the preview on screen.
    #[cfg(test)]
    fn shown(&self) -> u64 {
        self.gate.get().shown()
    }

    /// Allow may act on the preview on screen (checked again at click time).
    fn allows(&self) -> bool {
        self.gate.get().allows()
    }
}

/// A program's read waiting for the clipboard owner's text. Whichever of
/// the text, the timeout or the pane closing comes first takes `read`; the
/// others find it gone, so the read is answered at most once and the
/// pending count drops once.
struct PendingRead {
    read: Cell<Option<PendingClipboardRead>>,
    /// Cancels the clipboard transfer on timeout or close.
    cancel: gio::Cancellable,
    /// The timeout task, on the thread-default main context (the default
    /// one on the GTK thread; tests give their own).
    timer: RefCell<Option<glib::JoinHandle<()>>>,
}

impl PendingRead {
    /// Starts the timeout: after `timeout` without the text, `on_timeout`
    /// gets the read and the transfer is cancelled.
    fn start(
        read: PendingClipboardRead,
        timeout: std::time::Duration,
        on_timeout: impl FnOnce(PendingClipboardRead) + 'static,
    ) -> Rc<Self> {
        let pending = Rc::new(Self {
            read: Cell::new(Some(read)),
            cancel: gio::Cancellable::new(),
            timer: RefCell::new(None),
        });
        let weak = Rc::downgrade(&pending);
        let timer = glib::MainContext::ref_thread_default().spawn_local(async move {
            glib::timeout_future(timeout).await;
            let Some(this) = weak.upgrade() else {
                return;
            };
            this.timer.replace(None);
            if let Some(read) = this.read.take() {
                this.cancel.cancel();
                on_timeout(read);
            }
        });
        *pending.timer.borrow_mut() = Some(timer);
        pending
    }

    /// The text arrived: the read, unless the timeout or a close took it.
    fn take_for_text(&self) -> Option<PendingClipboardRead> {
        let read = self.read.take();
        if read.is_some() {
            self.stop_timer();
        }
        read
    }

    /// The pane closes: the read is dropped unanswered and its transfer cancelled.
    fn abandon(&self) {
        self.read.take();
        self.cancel.cancel();
        self.stop_timer();
    }

    fn stop_timer(&self) {
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
    }
}

/// The pane's side of its programs' clipboard requests.
#[derive(Default)]
pub(in crate::terminal_widget) struct ClipboardState {
    /// The pane is closing: later requests, and clipboard reads still in
    /// flight, do nothing.
    closed: Cell<bool>,
    /// The open write dialog, if any.
    write_dialog: RefCell<Option<WriteDialog>>,
    /// A read is in progress (the clipboard is being read or its dialog is
    /// open); the pane's other reads are answered empty meanwhile.
    read_busy: Cell<bool>,
    /// The read waiting for the clipboard owner's text, if any.
    pending_read: RefCell<Option<Rc<PendingRead>>>,
    /// The open read dialog, if any.
    read_dialog: RefCell<Option<ReadDialog>>,
}

impl ClipboardState {
    /// This pane's open clipboard dialogs.
    fn dialogs(&self) -> Vec<libadwaita::AlertDialog> {
        let write = self
            .write_dialog
            .borrow()
            .as_ref()
            .map(|open| open.dialog.clone());
        let read = self
            .read_dialog
            .borrow()
            .as_ref()
            .map(|open| open.dialog.clone());
        write.into_iter().chain(read).collect()
    }

    /// Takes the read dialog out if it is `dialog`; false when it is
    /// already gone, and the caller must then send nothing.
    fn take_read_dialog(&self, dialog: &libadwaita::AlertDialog) -> bool {
        let mut slot = self.read_dialog.borrow_mut();
        if slot.as_ref().is_some_and(|open| &open.dialog == dialog) {
            *slot = None;
            true
        } else {
            false
        }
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
pub(super) fn current_config() -> ClipboardConfig {
    gio::Application::default()
        .and_then(|app| app.downcast::<crate::application::Application>().ok())
        .map(|app| app.clipboard_config())
        .unwrap_or_default()
}

impl super::TerminalWidget {
    /// Answers `read` with `text` (empty text is the empty answer). The engine encodes it and
    /// the port writes it unlogged, never into the debug PTY log, and frees the read's slot.
    pub(super) fn answer_clipboard_read(&self, read: &PendingClipboardRead, text: &str) {
        self.kitty.asker.borrow_mut().resolved(read.id);
        let answer = Answer::Clipboard(
            (!text.is_empty()).then(|| ClipboardContents::new(text.as_bytes().to_vec())),
        );
        if let Some(port) = self.kitty.port.borrow().as_ref() {
            port.answer(read.id, answer);
        }
    }

    /// The engine cancelled `id` (reset, resize): its dialog closes unanswered, as the engine
    /// already resolved the read.
    pub(super) fn cancel_clipboard_read(&self, id: RequestId) {
        self.kitty.asker.borrow_mut().resolved(id);
        let open = self
            .clip
            .read_dialog
            .borrow()
            .as_ref()
            .is_some_and(|open| open.read.id == id);
        if open {
            if let Some(open) = self.clip.read_dialog.take() {
                open.dialog.force_close();
            }
            self.clip.read_busy.set(false);
        }
        let waiting = self
            .clip
            .pending_read
            .borrow()
            .as_ref()
            .is_some_and(|p| p.read.get().is_some_and(|r| r.id == id));
        if waiting {
            if let Some(pending) = self.clip.pending_read.take() {
                pending.abandon();
            }
            self.clip.read_busy.set(false);
        }
    }

    /// The asker of `id` left the foreground: the program gets the empty answer, the dialog
    /// closes and half-received Kitty transfers are dropped.
    pub(super) fn cancel_clipboard_read_by_host(&self, id: RequestId) {
        self.cancel_clipboard_read(id);
        if let Some(port) = self.kitty.port.borrow().as_ref() {
            port.cancel(id);
        }
        self.with_terminal(tililix_core::bench::LockSite::Other, |t| {
            t.engine_mut().drop_loads();
        });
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
        let clipboard = match write.location.target() {
            ClipboardTarget::Clipboard => obj.clipboard(),
            ClipboardTarget::Primary => obj.primary_clipboard(),
        };
        match &write.text {
            Some(text) => {
                clipboard.set_text(text);
                if write.location.target() == ClipboardTarget::Clipboard {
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
            open.allow.restart();
            return;
        }
        let preview = PreviewWidgets::new();
        preview.show(write.text.as_deref());
        let pending = Rc::new(RefCell::new(write));
        // Translators: [check-label] Clipboard dialog. Stops these questions for the current tab only. Max 50 chars.
        let dont_ask = gtk4::CheckButton::with_label(&gettext("Don't ask again in this tab"));
        let dialog = permission_dialog(
            // Translators: [dialog-heading, security] Clipboard dialog. The program in this pane wants to replace the clipboard's content. Max 50 chars.
            &gettext("Allow this pane to set your clipboard?"),
            &preview,
            &dont_ask,
        );
        let allow = AllowDelay::new(&dialog);

        let weak = self.obj().downgrade();
        let shown = Rc::clone(&pending);
        let armed = Rc::clone(&allow);
        dialog.connect_response(None, move |dialog, response| {
            let Some(widget) = weak.upgrade() else {
                return;
            };
            let imp = widget.imp();
            // Allow acts only on the preview whose delay ran out; anything
            // else drops the write.
            if !imp.clip.take_write_dialog(dialog) || response != ALLOW || !armed.allows() {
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
            allow,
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
        self.stop_asker_poll();
        if let Some(pending) = self.clip.pending_read.take() {
            pending.abandon();
        }
        let write = self.clip.write_dialog.take().map(|open| open.dialog);
        let read = self.clip.read_dialog.take().map(|open| open.dialog);
        for dialog in write.into_iter().chain(read) {
            dialog.force_close();
        }
    }

    /// A direction set to Deny closes its open dialog the Deny way: the
    /// pending write is dropped, the read answered empty.
    fn deny_open_dialogs(&self, config: &ClipboardConfig) {
        if config.writes_denied() {
            let open = self.clip.write_dialog.take();
            if let Some(open) = open {
                open.dialog.force_close();
            }
        }
        if config.reads_denied() {
            let open = self.clip.read_dialog.take();
            if let Some(open) = open {
                open.dialog.force_close();
                self.finish_clipboard_read(&open.read, "");
            }
        }
    }

    /// Applies a program's read by the ordered rule, one read at a time per
    /// pane: a read while another is in progress or while this pane's write
    /// dialog is open is answered empty, so answers may leave in another
    /// order than the requests (accepted).
    ///
    /// The rule runs again once the text arrives: `read_text_async` takes a
    /// while, and focus or the setting may change meanwhile. Text that has
    /// not arrived after [`READ_TIMEOUT`] is answered empty and its transfer
    /// cancelled. It loads the whole clipboard before the 8 MiB check (GTK
    /// has no size query; accepted).
    pub(super) fn apply_clipboard_read(&self, read: PendingClipboardRead) {
        if self.clip.closed.get() {
            return;
        }
        self.kitty
            .asker
            .borrow_mut()
            .ask(read.id, self.foreground_identity());
        self.arm_asker_poll();
        if self.clip.read_busy.get() || self.clip.write_dialog.borrow().is_some() {
            self.answer_clipboard_read(&read, "");
            return;
        }
        if self.read_decision() == ClipboardDecision::Refuse {
            self.answer_clipboard_read(&read, "");
            return;
        }
        self.clip.read_busy.set(true);
        let obj = self.obj();
        let clipboard = match read.location.target() {
            ClipboardTarget::Clipboard => obj.clipboard(),
            ClipboardTarget::Primary => obj.primary_clipboard(),
        };
        let weak = obj.downgrade();
        let pending = PendingRead::start(read, READ_TIMEOUT, move |read| {
            let Some(widget) = weak.upgrade() else {
                return;
            };
            let imp = widget.imp();
            imp.clip.pending_read.take();
            log::info!("the clipboard owner sent no text in {READ_TIMEOUT:?}; read answered empty");
            imp.finish_clipboard_read(&read, "");
        });
        *self.clip.pending_read.borrow_mut() = Some(Rc::clone(&pending));
        let weak = obj.downgrade();
        let cancel = pending.cancel.clone();
        clipboard.read_text_async(Some(&cancel), move |result| {
            // Timed out or closed meanwhile: that answered (or dropped) it.
            let Some(read) = pending.take_for_text() else {
                return;
            };
            let Some(widget) = weak.upgrade() else {
                return;
            };
            let imp = widget.imp();
            imp.clip.pending_read.take();
            if imp.clip.closed.get() {
                return;
            }
            let text = match result {
                Ok(text) => text.map(|t| t.to_string()).unwrap_or_default(),
                Err(e) => {
                    log::debug!("clipboard read for a program failed: {e}");
                    String::new()
                }
            };
            if !tililix_core::clipboard::shareable(&text) {
                imp.finish_clipboard_read(&read, "");
                return;
            }
            match imp.read_decision() {
                ClipboardDecision::Refuse => imp.finish_clipboard_read(&read, ""),
                ClipboardDecision::Act => imp.finish_clipboard_read(&read, &text),
                ClipboardDecision::Prompt => imp.ask_clipboard_read(read, text),
            }
        });
    }

    /// The ordered rule for a read, with the setting, focus and tab flag of now.
    fn read_decision(&self) -> ClipboardDecision {
        let policy = current_config().read;
        let in_use = self.has_clipboard_focus();
        let tab_allowed = self
            .clipboard_tab()
            .is_some_and(|tab| tab.imp().clipboard_read_allowed.get());
        let decision = decide(policy, in_use, tab_allowed);
        if decision == ClipboardDecision::Refuse {
            log::debug!("clipboard read answered empty (pane in use: {in_use}, reads: {policy:?})");
        }
        decision
    }

    /// Ends the pane's read in progress with its answer.
    fn finish_clipboard_read(&self, read: &PendingClipboardRead, text: &str) {
        self.clip.read_busy.set(false);
        self.answer_clipboard_read(read, text);
    }

    /// Asks before sharing `text`. Allow answers exactly that text, even if
    /// the focus moved since; Deny or a dismissal answers empty.
    fn ask_clipboard_read(&self, read: PendingClipboardRead, text: String) {
        let preview = PreviewWidgets::new();
        preview.show(Some(&text));
        // Translators: [check-label] Clipboard dialog. Stops these questions for the current tab only. Max 50 chars.
        let dont_ask = gtk4::CheckButton::with_label(&gettext("Don't ask again in this tab"));
        let dialog = permission_dialog(
            // Translators: [dialog-heading, security] Clipboard dialog. The program in this pane wants to read the clipboard's content. Max 50 chars.
            &gettext("Allow this pane to read your clipboard?"),
            &preview,
            &dont_ask,
        );
        let allow = AllowDelay::new(&dialog);

        let weak = self.obj().downgrade();
        dialog.connect_response(None, move |dialog, response| {
            let Some(widget) = weak.upgrade() else {
                return;
            };
            let imp = widget.imp();
            if !imp.clip.take_read_dialog(dialog) {
                return;
            }
            if response != ALLOW || !allow.allows() {
                imp.finish_clipboard_read(&read, "");
                return;
            }
            if dont_ask.is_active() {
                if let Some(tab) = imp.clipboard_tab() {
                    tab.imp().clipboard_read_allowed.set(true);
                }
            }
            imp.finish_clipboard_read(&read, &text);
        });
        let weak = self.obj().downgrade();
        dialog.connect_closed(move |dialog| {
            let (weak, dialog) = (weak.clone(), dialog.clone());
            after_response(move || {
                let Some(widget) = weak.upgrade() else {
                    return;
                };
                let imp = widget.imp();
                // Closed without a choice: the read is answered empty.
                if imp.clip.take_read_dialog(&dialog) {
                    imp.finish_clipboard_read(&read, "");
                }
            });
        });

        *self.clip.read_dialog.borrow_mut() = Some(ReadDialog {
            dialog: dialog.clone(),
            read,
        });
        let obj = self.obj();
        dialog.present(Some(&*obj));
    }
}

impl crate::terminal_widget::TerminalWidget {
    /// Applies a changed `[clipboard]` config: the switches, and a dialog of
    /// a direction now set to Deny closes the Deny way.
    pub(crate) fn apply_clipboard_config(&self, config: &ClipboardConfig) {
        let imp = self.imp();
        let policy = engine_policy(config);
        imp.with_terminal(tililix_core::bench::LockSite::Other, |t| {
            if let Err(e) = t.set_clipboard(policy) {
                log::warn!("the engine refused the clipboard policy: {e}");
            }
        });
        imp.deny_open_dialogs(config);
    }

    /// Closes this pane's clipboard dialogs; the pane is closing.
    pub(crate) fn close_clipboard_dialogs(&self) {
        self.imp().close_clipboard_dialogs();
    }
}

#[cfg(test)]
impl super::TerminalWidget {
    /// Replaces the pane's Kitty port with `port`.
    pub(in crate::terminal_widget) fn set_kitty_port_for_test(
        &self,
        port: std::sync::Arc<dyn tililix_term::kitty_host::RequestPort>,
    ) {
        *self.kitty.port.borrow_mut() = Some(port);
    }

    /// Opens the read dialog for `read` as a loaded clipboard text would.
    pub(in crate::terminal_widget) fn ask_read_for_test(&self, read: PendingClipboardRead) {
        self.clip.read_busy.set(true);
        self.ask_clipboard_read(read, "secret".to_owned());
    }

    /// Whether a read dialog is open and whether the pane counts a read in progress.
    pub(in crate::terminal_widget) fn read_state_for_test(&self) -> (bool, bool) {
        (
            self.clip.read_dialog.borrow().is_some(),
            self.clip.read_busy.get(),
        )
    }

    /// Answers `read` as the dialog or the clipboard owner would.
    pub(in crate::terminal_widget) fn answer_read_for_test(
        &self,
        read: &PendingClipboardRead,
        text: &str,
    ) {
        self.answer_clipboard_read(read, text);
    }

    /// Delivers an engine cancel of `id`.
    pub(in crate::terminal_widget) fn cancel_read_for_test(&self, id: RequestId) {
        self.cancel_clipboard_read(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dialog with the permission dialogs' two responses.
    fn dialog() -> libadwaita::AlertDialog {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let dialog = libadwaita::AlertDialog::new(None, None);
        dialog.add_response(DENY, "Deny");
        dialog.add_response(ALLOW, "Allow");
        dialog
    }

    const READ: PendingClipboardRead = PendingClipboardRead {
        id: RequestId(1),
        location: tililix_engine::clipboard::ClipboardLocation::Standard,
        terminator: tililix_engine::parser::Terminator::Bel,
    };

    /// Runs `body` on a private thread-default main context that `spin`
    /// turns, so the timers need neither a display nor the default context.
    fn on_private_context(body: impl FnOnce(&dyn Fn(std::time::Duration))) {
        let ctx = glib::MainContext::new();
        ctx.with_thread_default(|| {
            let spin = |d: std::time::Duration| {
                let end = std::time::Instant::now() + d;
                while std::time::Instant::now() < end {
                    ctx.iteration(false);
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            };
            body(&spin);
        })
        .expect("private main context");
    }

    /// Records each timeout answer.
    fn recorder() -> (Rc<Cell<usize>>, impl FnOnce(PendingClipboardRead) + 'static) {
        let count = Rc::new(Cell::new(0));
        let seen = Rc::clone(&count);
        (count, move |read| {
            assert_eq!(read, READ);
            seen.set(seen.get() + 1);
        })
    }

    const SHORT: std::time::Duration = std::time::Duration::from_millis(5);
    const PAST: std::time::Duration = std::time::Duration::from_millis(40);

    /// A read whose text never comes is answered once, by the timeout, and
    /// its transfer cancelled; a late text then finds nothing to answer.
    #[test]
    fn a_read_that_never_completes_times_out_once() {
        on_private_context(|spin| {
            let (answers, on_timeout) = recorder();
            let pending = PendingRead::start(READ, SHORT, on_timeout);
            spin(PAST);
            assert_eq!(answers.get(), 1);
            assert!(pending.cancel.is_cancelled());
            assert_eq!(pending.take_for_text(), None, "a late text answers nothing");
            spin(PAST);
            assert_eq!(answers.get(), 1);
        });
    }

    /// Text in time wins: the timeout never answers, nothing is cancelled.
    #[test]
    fn a_read_answered_in_time_does_not_time_out() {
        on_private_context(|spin| {
            let (answers, on_timeout) = recorder();
            let pending = PendingRead::start(READ, SHORT, on_timeout);
            assert_eq!(pending.take_for_text(), Some(READ));
            assert_eq!(pending.take_for_text(), None, "taken once");
            spin(PAST);
            assert_eq!(answers.get(), 0);
            assert!(!pending.cancel.is_cancelled());
        });
    }

    /// Closing the pane drops the read unanswered: neither the timeout nor
    /// a late text answers it.
    #[test]
    fn an_abandoned_read_is_never_answered() {
        on_private_context(|spin| {
            let (answers, on_timeout) = recorder();
            let pending = PendingRead::start(READ, SHORT, on_timeout);
            pending.abandon();
            assert!(pending.cancel.is_cancelled());
            spin(PAST);
            assert_eq!(answers.get(), 0);
            assert_eq!(pending.take_for_text(), None);
        });
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh clipboard_allow"]
    fn clipboard_allow_starts_disabled_and_a_replaced_preview_disables_it() {
        let dialog = dialog();
        let allow = AllowDelay::new(&dialog);
        assert!(!dialog.is_response_enabled(ALLOW) && !allow.allows());
        let first = allow.shown();
        allow.arm(first);
        assert!(dialog.is_response_enabled(ALLOW) && allow.allows());
        allow.restart();
        assert!(
            !dialog.is_response_enabled(ALLOW) && !allow.allows(),
            "replacing the preview disables Allow"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh clipboard_allow"]
    fn clipboard_allow_with_a_stale_sequence_does_nothing() {
        let dialog = dialog();
        let allow = AllowDelay::new(&dialog);
        let stale = allow.shown();
        allow.restart();
        allow.arm(stale);
        assert!(
            !dialog.is_response_enabled(ALLOW) && !allow.allows(),
            "an old delay cannot enable the newer preview"
        );
        allow.arm(allow.shown());
        assert!(dialog.is_response_enabled(ALLOW) && allow.allows());
    }
}
