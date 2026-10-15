//! Opening a link the user Ctrl+clicked or picked "Open Link" for: web and
//! mail links through `xdg-open`, local files through GIO's default handler,
//! anything else after a dialog (see [`tililix_core::link::classify`]). What
//! leaves Tililix is always the parsed form the pill showed, never the raw
//! target. Every child gets the user's own `GDK_DEBUG` (`launcher_env`).

use gtk4::prelude::*;
use libadwaita::prelude::{AdwDialogExt, AlertDialogExt};
use tililix_core::link::{classify, LinkAction};
use tililix_core::text::{escape_for_display, EscapeMode};

use crate::launcher_env::SchemeHandler;

/// How a link leaves Tililix.
#[cfg_attr(test, allow(dead_code))]
enum Launch<'a> {
    /// `xdg-open uri`: web and mail links.
    XdgOpen(&'a str),
    /// GIO's default handler for a `file://` URI.
    DefaultHandler(&'a str),
    /// The scheme's registered application, once the user agreed.
    Handler(&'a SchemeHandler, &'a str),
}

/// A launch or a dialog as tests record it instead of starting anything.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Launched {
    XdgOpen(String),
    DefaultHandler(String),
    Handler(String),
    /// The dialog showing `target`, its Open response enabled or not.
    Dialog {
        target: String,
        open_enabled: bool,
    },
}

#[cfg(test)]
thread_local! {
    /// Every launch and dialog since the last [`take_launched`].
    static LAUNCHED: std::cell::RefCell<Vec<Launched>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Every launch and dialog since the last call, oldest first.
#[cfg(test)]
pub(crate) fn take_launched() -> Vec<Launched> {
    LAUNCHED.with(|l| l.take())
}

/// Why a link needs the user's say.
enum Ask<'a> {
    /// A file on another machine: shown, never opened.
    Foreign(&'a str),
    /// A target that does not parse: nothing to open.
    Unreadable,
    /// A scheme Tililix does not open by itself, a web or mail target whose
    /// raw text the parse rewrote (`rewritten`), or a mail link that attaches
    /// a file.
    Scheme {
        scheme: &'a str,
        attachment: bool,
        rewritten: bool,
    },
}

/// `s` escaped for one line of UI text.
fn shown(s: &str) -> String {
    escape_for_display(s, EscapeMode::Inline)
}

/// Opens `target` (untrusted) from `widget`'s pane as its scheme says; a
/// failed launch logs a warning.
pub(crate) fn open(widget: &impl IsA<gtk4::Widget>, target: &str) {
    log::info!("opening link {}", shown(target));
    match classify(target, &glib::host_name()) {
        LinkAction::XdgOpen(uri) => hand_off(Launch::XdgOpen(&uri), widget),
        LinkAction::LocalFile(path) => match glib::filename_to_uri(&path, None) {
            Ok(uri) => hand_off(Launch::DefaultHandler(&uri), widget),
            Err(e) => log::warn!("cannot open {}: {e}", shown(target)),
        },
        LinkAction::ForeignFile { host } => ask(widget, target, None, &Ask::Foreign(&host)),
        LinkAction::Ask {
            scheme: Some(scheme),
            uri: Some(uri),
            attachment,
        } => ask(
            widget,
            &uri,
            Some(&uri),
            &Ask::Scheme {
                scheme: &scheme,
                attachment,
                rewritten: uri != target,
            },
        ),
        LinkAction::Ask { .. } => ask(widget, target, None, &Ask::Unreadable),
        LinkAction::Refused => {
            log::warn!("refusing to open a malformed file link: {}", shown(target));
        }
    }
}

/// The dialog for a link Tililix does not open by itself: `target` (what
/// Open would launch, or the raw text when nothing can be), escaped, and what
/// would open it. "Cancel" is the default; "Open" launches the scheme's
/// application on `uri` and is disabled when there is no `uri` or no
/// application.
fn ask(widget: &impl IsA<gtk4::Widget>, target: &str, uri: Option<&str>, why: &Ask<'_>) {
    let handler = match (why, uri) {
        (Ask::Scheme { scheme, .. }, Some(_)) => SchemeHandler::for_scheme(scheme),
        _ => None,
    };
    let (heading, body) = dialog_text(why, handler.as_ref().map(SchemeHandler::name).as_deref());
    let dialog = libadwaita::AlertDialog::new(Some(heading), Some(&body));
    let label = gtk4::Label::new(Some(&shown(target)));
    label.set_wrap(true);
    label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    label.set_xalign(0.0);
    label.set_selectable(true);
    label.add_css_class("monospace");
    dialog.set_extra_child(Some(&label));
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("open", "Open");
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.set_response_enabled("open", handler.is_some());
    #[cfg(test)]
    LAUNCHED.with(|l| {
        l.borrow_mut().push(Launched::Dialog {
            target: target.to_owned(),
            open_enabled: dialog.is_response_enabled("open"),
        })
    });
    if let (Some(handler), Some(uri)) = (handler, uri) {
        let uri = uri.to_owned();
        let weak = widget.upcast_ref::<gtk4::Widget>().downgrade();
        dialog.connect_response(Some("open"), move |_, _| {
            if let Some(widget) = weak.upgrade() {
                hand_off(Launch::Handler(&handler, &uri), &widget);
            }
        });
    }
    dialog.present(Some(widget));
}

/// Heading and body of the dialog for `why`; `app` is the scheme's
/// application, if the desktop has one. Host and application names are
/// escaped like the target.
fn dialog_text(why: &Ask<'_>, app: Option<&str>) -> (&'static str, String) {
    let (scheme, attachment, rewritten) = match why {
        Ask::Foreign(host) => {
            return (
                "File on Another Computer",
                format!(
                "This link points to a file on “{}”. Tililix opens files on this computer only.",
                shown(host)
            ),
            )
        }
        Ask::Unreadable => {
            return (
                "Link Not Understood",
                "This link is not a valid address, so no application can open it.".to_owned(),
            )
        }
        Ask::Scheme {
            scheme,
            attachment,
            rewritten,
        } => (shown(scheme), *attachment, *rewritten),
    };
    let Some(app) = app.map(shown) else {
        return (
            "No Application for This Link",
            format!("No application is set up to open “{scheme}:” links."),
        );
    };
    let (heading, mut body) = if attachment {
        (
            "Open This Email Link?",
            format!("This link asks {app} to attach a file from this computer to the email."),
        )
    } else {
        (
            "Open This Link?",
            format!("{app} will open this “{scheme}:” link."),
        )
    };
    if rewritten {
        body.push_str(" It is written unusually; this is how it will open.");
    }
    (heading, body)
}

/// Starts `launch` on `widget`'s display; a failure logs a warning. Tests
/// record it instead: no browser or file manager may start from a test run.
fn hand_off(launch: Launch<'_>, widget: &impl IsA<gtk4::Widget>) {
    #[cfg(test)]
    {
        let _ = widget;
        let launched = match launch {
            Launch::XdgOpen(uri) => Launched::XdgOpen(uri.to_owned()),
            Launch::DefaultHandler(uri) => Launched::DefaultHandler(uri.to_owned()),
            Launch::Handler(_, uri) => Launched::Handler(uri.to_owned()),
        };
        LAUNCHED.with(|l| l.borrow_mut().push(launched));
    }
    #[cfg(not(test))]
    {
        let display = widget.display();
        let result = match launch {
            Launch::XdgOpen(uri) => crate::launcher_env::xdg_open(std::ffi::OsStr::new(uri))
                .map(drop)
                .map_err(|e| e.to_string()),
            Launch::DefaultHandler(uri) => {
                // Asynchronous: it logs its own failure.
                crate::launcher_env::open_with_default_handler(uri, &display);
                Ok(())
            }
            Launch::Handler(handler, uri) => {
                handler.launch(uri, &display).map_err(|e| e.to_string())
            }
        };
        if let Err(e) = result {
            log::warn!("failed to open a link: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scheme(scheme: &str, attachment: bool, rewritten: bool) -> Ask<'_> {
        Ask::Scheme {
            scheme,
            attachment,
            rewritten,
        }
    }

    /// Adversary: a host name cannot reorder the dialog's text; the scheme and
    /// the application are named, and a rewritten target says so.
    #[test]
    fn the_dialog_names_the_host_the_scheme_and_the_application() {
        let (heading, body) = dialog_text(&Ask::Foreign("evil\u{202E}moc.example"), None);
        assert_eq!(heading, "File on Another Computer");
        assert!(body.contains("“evil\\u{202E}moc.example”"), "{body}");
        let vscode = scheme("vscode", false, false);
        assert_eq!(
            dialog_text(&vscode, Some("Code")).1,
            "Code will open this “vscode:” link."
        );
        assert_eq!(
            dialog_text(&vscode, Some("Co\u{202E}de")).1,
            "Co\\u{202E}de will open this “vscode:” link."
        );
        assert_eq!(dialog_text(&vscode, None).0, "No Application for This Link");
        let mail = scheme("mailto", true, false);
        assert!(dialog_text(&mail, Some("Mail")).1.contains("attach a file"));
        let rewritten = scheme("https", false, true);
        assert!(dialog_text(&rewritten, Some("Web"))
            .1
            .contains("this is how it will open"));
        assert_eq!(dialog_text(&Ask::Unreadable, None).0, "Link Not Understood");
    }
}
