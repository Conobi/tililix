//! Clipboard paste: sanitising, bracketed paste and the confirmation dialogs.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;

impl super::TerminalWidget {
    /// Paste text from the system clipboard into the PTY.
    ///
    /// Sanitizes dangerous control bytes via libghostty-vt and respects
    /// bracketed paste mode (DECSET 2004). A paste that
    /// [`tililix_core::paste_risk`] finds runs a downloaded script, or sudo
    /// outside bracketed paste, asks first (unless the tab silenced that warning); otherwise one that
    /// is unsafe to send as is gets the generic confirmation.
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

            if let Some(warning) =
                RiskyPaste::for_risk(tililix_core::paste_risk::assess(&text), bracketed)
            {
                let silenced = widget
                    .ancestor(crate::tab::TabWidget::static_type())
                    .and_downcast_ref::<crate::tab::TabWidget>()
                    .is_some_and(|tab| warning.silenced(tab));
                if !silenced {
                    Self::show_risky_paste_confirmation(
                        &widget,
                        text.to_string(),
                        bracketed,
                        warning,
                    );
                    return;
                }
            }

            let is_unsafe = if bracketed {
                tililix_vt::paste::has_end_marker(&text)
            } else {
                !tililix_vt::paste::is_safe(&text)
            };

            if is_unsafe {
                Self::show_paste_confirmation(&widget, text.to_string(), bracketed);
                return;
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

    /// Show the warning for a risky paste. "Paste Anyway" confirms this
    /// paste only; the tab stops asking only when "Don't ask again in this
    /// tab" is ticked too.
    fn show_risky_paste_confirmation(
        widget: &crate::terminal_widget::TerminalWidget,
        text: String,
        bracketed: bool,
        warning: RiskyPaste,
    ) {
        use libadwaita::prelude::{AdwDialogExt, AlertDialogExt};

        // The body goes in the extra child, under the command: AlertDialog
        // always puts its own body above the extra child.
        let dialog = libadwaita::AlertDialog::new(Some(warning.heading()), None);
        dialog.set_prefer_wide_layout(true);

        let preview_label = gtk4::Label::new(Some(&text));
        preview_label.set_wrap(true);
        preview_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        preview_label.set_xalign(0.0);
        preview_label.set_margin_top(6);
        preview_label.set_margin_bottom(6);
        preview_label.set_margin_start(8);
        preview_label.set_margin_end(8);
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

        let body = gtk4::Label::new(Some(warning.body()));
        body.set_wrap(true);
        body.set_xalign(0.0);

        let dont_ask = gtk4::CheckButton::with_label("Don't ask again in this tab");

        let extra = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        extra.set_margin_start(12);
        extra.set_margin_end(12);
        // AlertDialog sizes itself to its buttons; a minimum width on the
        // content is the only way to widen it.
        extra.set_width_request(460);
        extra.append(&frame);
        extra.append(&body);
        extra.append(&dont_ask);
        dialog.set_extra_child(Some(&extra));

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

            if dont_ask.is_active() {
                if let Some(tab) = widget
                    .ancestor(crate::tab::TabWidget::static_type())
                    .and_downcast::<crate::tab::TabWidget>()
                {
                    warning.dismiss_flag(&tab).set(true);
                }
            }

            let imp = widget.imp();
            let encoded = tililix_vt::paste::encode(&text, bracketed);
            imp.send_pty_bytes(encoded);
        });

        dialog.present(Some(widget));
    }
}

/// A paste warning; each tab keeps a "don't ask again" flag for sudo and
/// one for downloaded scripts.
///
/// A downloaded script run with sudo is silenced only when both flags are
/// set, and ticking "don't ask again" on its dialog sets the download flag
/// alone: silencing one kind of warning never silences the other.
#[derive(Clone, Copy)]
enum RiskyPaste {
    Privileged,
    RemoteScript { privileged: bool },
}

impl RiskyPaste {
    /// A bracketed paste never runs on its own, so sudo alone only warns
    /// when the shell has not asked for bracketed paste.
    fn for_risk(risk: tililix_core::paste_risk::PasteRisk, bracketed: bool) -> Option<Self> {
        use tililix_core::paste_risk::PasteRisk;
        match risk {
            PasteRisk::None => None,
            PasteRisk::Privileged if bracketed => None,
            PasteRisk::Privileged => Some(Self::Privileged),
            PasteRisk::RemoteScript { privileged } => Some(Self::RemoteScript { privileged }),
        }
    }

    /// Whether the tab's flags let this paste through without asking.
    fn silenced(self, tab: &crate::tab::TabWidget) -> bool {
        let imp = tab.imp();
        let sudo = imp.sudo_paste_dismissed.get();
        let download = imp.remote_script_paste_dismissed.get();
        match self {
            Self::Privileged => sudo,
            Self::RemoteScript { privileged: false } => download,
            Self::RemoteScript { privileged: true } => sudo && download,
        }
    }

    /// The flag "Don't ask again in this tab" sets.
    fn dismiss_flag(self, tab: &crate::tab::TabWidget) -> &std::cell::Cell<bool> {
        match self {
            Self::Privileged => &tab.imp().sudo_paste_dismissed,
            Self::RemoteScript { .. } => &tab.imp().remote_script_paste_dismissed,
        }
    }

    fn heading(self) -> &'static str {
        match self {
            Self::Privileged => "Administrative Access",
            Self::RemoteScript { .. } => "Run a Downloaded Script?",
        }
    }

    fn body(self) -> &'static str {
        match self {
            Self::Privileged => {
                "This command is asking for administrative access to your computer. \
                 Copying commands from the internet can be dangerous.\n\n\
                 Be sure you understand what each part of this command does."
            }
            Self::RemoteScript { privileged: false } => {
                "This command downloads code from the internet and runs it right away, \
                 without giving you a chance to read it first. \
                 Only paste it if you absolutely trust the source."
            }
            Self::RemoteScript { privileged: true } => {
                "This command downloads code from the internet and runs it right away \
                 with administrative access, without giving you a chance to read it first. \
                 Only paste it if you absolutely trust the source."
            }
        }
    }
}
