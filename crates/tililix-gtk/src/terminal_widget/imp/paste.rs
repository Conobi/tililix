//! Clipboard paste: sanitising, bracketed paste and the confirmation dialogs.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;
use tililix_i18n::{gettext, pgettext};

impl super::TerminalWidget {
    /// Pastes the text of `clipboard` (the clipboard, or PRIMARY for a middle click) into the PTY.
    ///
    /// Sanitizes dangerous control bytes through the engine's paste encoder and
    /// respects bracketed paste mode (DECSET 2004). A paste that
    /// [`tililix_core::paste_risk`] finds runs a downloaded script, or sudo
    /// outside bracketed paste, asks first (unless the tab silenced that warning); otherwise one that
    /// is unsafe to send as is gets the generic confirmation. Every write goes through
    /// `send_paste_bytes`, which opens the paste window for cell ages.
    pub(crate) fn paste_from_clipboard(
        &self,
        widget: &crate::terminal_widget::TerminalWidget,
        clipboard: &gdk4::Clipboard,
    ) {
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

            imp.paste_text(&widget, &text);
        });
    }

    /// Runs `text` through the paste policy and writes it: the sudo and downloaded-script
    /// warnings, the confirmation for text that is unsafe to send as is, then bracketed or plain
    /// encoding. Returns whether the bytes were written before returning (`false`: a dialog
    /// holds the text, and a modal dialog takes later key events, so the order is kept).
    pub(crate) fn paste_text(
        &self,
        widget: &crate::terminal_widget::TerminalWidget,
        text: &str,
    ) -> bool {
        let bracketed = self
            .with_terminal(LockSite::Other, |t| t.engine().is_bracketed_paste())
            .unwrap_or(false);

        if let Some(warning) =
            RiskyPaste::for_risk(tililix_core::paste_risk::assess(text), bracketed)
        {
            let silenced = widget
                .ancestor(crate::tab::TabWidget::static_type())
                .and_downcast_ref::<crate::tab::TabWidget>()
                .is_some_and(|tab| warning.silenced(tab));
            if !silenced {
                Self::show_risky_paste_confirmation(widget, text.to_string(), bracketed, warning);
                return false;
            }
        }

        let is_unsafe = if bracketed {
            tililix_engine::input::paste::has_end_marker(text)
        } else {
            !tililix_engine::input::paste::is_safe(text)
        };
        if is_unsafe {
            Self::show_paste_confirmation(widget, text.to_string(), bracketed);
            return false;
        }

        self.send_paste_bytes(tililix_engine::input::paste::encode(text, bracketed));
        true
    }

    /// The paste path for typed text that holds a newline, carriage return or Tab: same policy
    /// as the clipboard. Call it outside `with_terminal` (the policy reads mode 2004).
    pub(crate) fn paste_typed_text(&self, text: &str) -> bool {
        self.paste_text(&self.obj(), text)
    }

    /// Show a confirmation dialog for unsafe paste content.
    fn show_paste_confirmation(
        widget: &crate::terminal_widget::TerminalWidget,
        text: String,
        bracketed: bool,
    ) {
        use libadwaita::prelude::{AdwDialogExt, AlertDialogExt};

        let dialog = libadwaita::AlertDialog::new(
            // Translators: [dialog-heading, security] Paste warning. The text about to be pasted holds control characters that could act as commands. Max 40 chars.
            Some(&gettext("Confirm Paste")),
            None,
        );
        dialog.set_prefer_wide_layout(true);
        // Translators: [dialog-body, security] Paste warning. Shown above a preview of the text about to be pasted; the user should read it before pasting.
        let body = gettext("This content may be unsafe to paste. Review it before proceeding.");
        let preview = crate::dialog_preview::preview_box(&text, Some(&body));
        dialog.set_extra_child(Some(&preview.root));

        // Translators: [dialog-response] Paste warning. Closes the dialog without pasting. Max 20 chars.
        dialog.add_response("cancel", &gettext("Cancel"));
        // Translators: [dialog-response] Paste warning. Pastes the text as it is. Max 20 chars.
        let paste = pgettext("dialog", "Paste");
        dialog.add_response("paste", &paste);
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
            let encoded = tililix_engine::input::paste::encode(&text, bracketed);
            imp.send_paste_bytes(encoded);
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

        let dialog = libadwaita::AlertDialog::new(Some(&warning.heading()), None);
        dialog.set_prefer_wide_layout(true);
        let preview = crate::dialog_preview::preview_box(&text, Some(&warning.body()));
        // Translators: [check-label] Paste warning. Stops this kind of warning for the current tab only. Max 50 chars.
        let dont_ask = gtk4::CheckButton::with_label(&gettext("Don't ask again in this tab"));
        preview.root.append(&dont_ask);
        dialog.set_extra_child(Some(&preview.root));

        // Translators: [dialog-response] Paste warning. Closes the dialog without pasting. Max 20 chars.
        dialog.add_response("cancel", &gettext("Don't Paste"));
        // Translators: [dialog-response, security] Paste warning. Pastes the risky command despite the warning. Max 20 chars.
        dialog.add_response("paste", &gettext("Paste Anyway"));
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
            let encoded = tililix_engine::input::paste::encode(&text, bracketed);
            imp.send_paste_bytes(encoded);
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

    fn heading(self) -> String {
        match self {
            // Translators: [dialog-heading, security] Paste warning. The pasted text runs a command as administrator (sudo, su, doas). Max 40 chars.
            Self::Privileged => gettext("Administrative Access"),
            // Translators: [dialog-heading, security] Paste warning. The pasted command downloads a script and runs it at once. Max 40 chars.
            Self::RemoteScript { .. } => gettext("Run a Downloaded Script?"),
        }
    }

    fn body(self) -> String {
        match self {
            Self::Privileged => gettext(
                // Translators: [dialog-body, security] Paste warning. The pasted text runs a command as administrator; keep the blank line between the two paragraphs.
                "This command is asking for administrative access to your computer. \
                 Copying commands from the internet can be dangerous.\n\n\
                 Be sure you understand what each part of this command does.",
            ),
            Self::RemoteScript { privileged: false } => gettext(
                // Translators: [dialog-body, security] Paste warning. The pasted command downloads a script and runs it without showing it first.
                "This command downloads code from the internet and runs it right away, \
                 without giving you a chance to read it first. \
                 Only paste it if you absolutely trust the source.",
            ),
            Self::RemoteScript { privileged: true } => gettext(
                // Translators: [dialog-body, security] Paste warning. The pasted command downloads a script and runs it as administrator without showing it first.
                "This command downloads code from the internet and runs it right away \
                 with administrative access, without giving you a chance to read it first. \
                 Only paste it if you absolutely trust the source.",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// `(file name, source before its test module)` of every file in this directory.
    fn imp_sources() -> Vec<(String, String)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/terminal_widget/imp");
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .expect("the imp directory")
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
            .collect();
        files.sort_by_key(|e| e.file_name());
        files
            .into_iter()
            .map(|e| {
                let source = std::fs::read_to_string(e.path()).expect("a source file");
                let production = source.split("#[cfg(test)]").next().unwrap_or_default();
                (
                    e.file_name().to_string_lossy().into_owned(),
                    production.to_owned(),
                )
            })
            .collect()
    }

    /// The engine's `paste::encode` is called only by the paste policy: once for the direct
    /// write and once in each of the two confirmation dialogs' responses.
    /// Catches: a second `paste::encode` call outside the policy.
    #[test]
    fn every_paste_route_runs_the_policy() {
        let mut calls = 0;
        for (name, source) in imp_sources() {
            let here = source.matches("paste::encode(").count();
            assert!(
                here == 0 || name == "paste.rs",
                "{name} encodes a paste by itself"
            );
            calls += here;
        }
        assert_eq!(calls, 3, "the direct write and the two dialog responses");
        for (name, source) in imp_sources() {
            if name != "paste.rs" {
                assert!(!source.contains("paste::is_safe"), "{name}");
                assert!(!source.contains("paste::has_end_marker"), "{name}");
            }
        }
    }

    /// Every route that sends text from the input method reaches the policy through the
    /// engine's classification (`commit_route`), never `as_bytes()` of the commit.
    /// Catches: `commit_text` typing the raw commit again.
    #[test]
    fn every_text_route_goes_through_classify_typed_text() {
        let sources = imp_sources();
        let source = |name: &str| {
            sources
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, s)| s.as_str())
                .expect("a known file")
        };
        let ime = source("ime.rs");
        assert!(
            ime.contains("commit_route("),
            "commit_text must route the text"
        );
        assert!(
            !ime.contains("text.as_bytes()"),
            "commit_text must not type the raw commit"
        );
        assert!(
            source("keys.rs").contains("paste_typed_text("),
            "a Paste outcome reaches the policy"
        );
    }
}
