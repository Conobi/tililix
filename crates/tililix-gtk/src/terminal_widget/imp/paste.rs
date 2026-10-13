//! Clipboard paste: sanitising, bracketed paste and the confirmation dialogs.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;

impl super::TerminalWidget {
    /// Paste text from the system clipboard into the PTY.
    ///
    /// Sanitizes dangerous control bytes via libghostty-vt, respects
    /// bracketed paste mode (DECSET 2004), and shows a confirmation
    /// dialog when the paste content is unsafe.
    pub(crate) fn paste_from_clipboard(&self, widget: &crate::terminal_widget::TerminalWidget) {
        let clipboard = widget.clipboard();
        let weak: glib::SendWeakRef<crate::terminal_widget::TerminalWidget> =
            glib::SendWeakRef::from(widget.downgrade());
        clipboard.read_text_async(gio::Cancellable::NONE, move |result| {
            let text = match result {
                Ok(Some(text)) => text,
                Ok(None) => {
                    log::trace!("clipboard is empty");
                    return;
                }
                Err(e) => {
                    log::warn!("clipboard read failed: {e}");
                    return;
                }
            };

            let Some(widget) = weak.upgrade() else {
                return;
            };
            let imp = widget.imp();

            let bracketed = imp
                .with_terminal(LockSite::Other, |t| t.is_bracketed_paste())
                .unwrap_or(false);

            let is_unsafe = if bracketed {
                tililix_vt::paste::has_end_marker(&text)
            } else {
                !tililix_vt::paste::is_safe(&text)
            };

            if is_unsafe {
                Self::show_paste_confirmation(&widget, text.to_string(), bracketed);
                return;
            }

            if tililix_core::paste_risk::is_privileged_paste(&text) {
                let dismissed = widget
                    .ancestor(crate::tab::TabWidget::static_type())
                    .and_downcast_ref::<crate::tab::TabWidget>()
                    .is_some_and(|s| s.imp().sudo_paste_dismissed.get());

                if !dismissed {
                    Self::show_privileged_paste_confirmation(&widget, text.to_string(), bracketed);
                    return;
                }
            }

            let encoded = tililix_vt::paste::encode(&text, bracketed);
            imp.send_pty_bytes(encoded);
        });
    }

    /// Show a confirmation dialog for unsafe paste content.
    fn show_paste_confirmation(
        widget: &crate::terminal_widget::TerminalWidget,
        text: String,
        bracketed: bool,
    ) {
        use libadwaita::prelude::{AdwDialogExt, AlertDialogExt};

        let dialog = libadwaita::AlertDialog::new(
            Some("Confirm Paste"),
            Some("This content may be unsafe to paste. Review it before proceeding."),
        );

        let preview_label = gtk4::Label::new(Some(&text));
        preview_label.set_wrap(true);
        preview_label.set_xalign(0.0);
        preview_label.set_selectable(true);
        preview_label.add_css_class("monospace");
        preview_label.add_css_class("dim-label");

        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_child(Some(&preview_label));
        scrolled.set_max_content_height(200);
        scrolled.set_propagate_natural_height(true);
        scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);

        let frame = gtk4::Frame::new(None);
        frame.set_child(Some(&scrolled));
        frame.set_margin_start(12);
        frame.set_margin_end(12);
        dialog.set_extra_child(Some(&frame));

        dialog.add_response("cancel", "Cancel");
        dialog.add_response("paste", "Paste");
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.set_response_appearance("paste", libadwaita::ResponseAppearance::Destructive);

        let weak = widget.downgrade();
        dialog.connect_response(None, move |_, response| {
            if response != "paste" {
                return;
            }
            let Some(widget) = weak.upgrade() else {
                return;
            };
            let imp = widget.imp();
            let encoded = tililix_vt::paste::encode(&text, bracketed);
            imp.send_pty_bytes(encoded);
        });

        dialog.present(Some(widget));
    }

    /// Show a confirmation dialog for pastes containing privilege escalation commands.
    fn show_privileged_paste_confirmation(
        widget: &crate::terminal_widget::TerminalWidget,
        text: String,
        bracketed: bool,
    ) {
        use libadwaita::prelude::{AdwDialogExt, AlertDialogExt};

        let dialog = libadwaita::AlertDialog::new(
            Some("Administrative Access"),
            Some(
                "This command is asking for administrative access to your computer. \
                 Copying commands from the internet can be dangerous.\n\n\
                 Be sure you understand what each part of this command does.",
            ),
        );

        let preview_label = gtk4::Label::new(Some(&text));
        preview_label.set_wrap(true);
        preview_label.set_xalign(0.0);
        preview_label.set_selectable(true);
        preview_label.add_css_class("monospace");
        preview_label.add_css_class("dim-label");

        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_child(Some(&preview_label));
        scrolled.set_max_content_height(200);
        scrolled.set_propagate_natural_height(true);
        scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);

        let frame = gtk4::Frame::new(None);
        frame.set_child(Some(&scrolled));
        frame.set_margin_start(12);
        frame.set_margin_end(12);
        dialog.set_extra_child(Some(&frame));

        dialog.add_response("cancel", "Don't Paste");
        dialog.add_response("paste", "Paste Anyway");
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.set_response_appearance("paste", libadwaita::ResponseAppearance::Destructive);

        let weak = widget.downgrade();
        dialog.connect_response(None, move |_, response| {
            if response != "paste" {
                return;
            }
            let Some(widget) = weak.upgrade() else {
                return;
            };

            if let Some(tab) = widget.ancestor(crate::tab::TabWidget::static_type()) {
                tab.downcast_ref::<crate::tab::TabWidget>()
                    .unwrap()
                    .imp()
                    .sudo_paste_dismissed
                    .set(true);
            }

            let imp = widget.imp();
            let encoded = tililix_vt::paste::encode(&text, bracketed);
            imp.send_pty_bytes(encoded);
        });

        dialog.present(Some(widget));
    }
}
