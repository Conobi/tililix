//! Opening a link the user Ctrl+clicked or picked "Open Link" for: web and
//! mail links through `xdg-open`, anything else, local files included, after
//! a dialog (see [`tililix_core::link::classify`]). What leaves Tililix is
//! always the parsed form the pill showed, never the raw target. Every child gets the
//! user's own `GDK_DEBUG` (`launcher_env`). Logs name the scheme only:
//! targets can carry tokens and credentials.

use gtk4::prelude::*;
use libadwaita::prelude::{AdwDialogExt, AlertDialogExt};
use tililix_core::link::{classify, scheme_for_log, LinkAction};
use tililix_core::text::{escape_for_display, EscapeMode};

use tililix_i18n::{gettext, gettext_f, Args};

use crate::launcher_env::SchemeHandler;

/// How a link leaves Tililix.
#[cfg_attr(test, allow(dead_code))]
enum Launch<'a> {
    /// `xdg-open uri`: web and mail links.
    XdgOpen(&'a str),
    /// An application looked up once for the dialog that named it, started
    /// on exactly the URI the dialog showed.
    Handler(&'a SchemeHandler, &'a str),
}

/// What a dialog's Open launches: the application the dialog named, on the
/// URI it showed (or, for a local file, built from the path it showed).
#[derive(Clone)]
struct OnOpen {
    handler: SchemeHandler,
    uri: String,
}

/// A launch or a dialog as tests record it instead of starting anything.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Launched {
    XdgOpen(String),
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
    /// What the last dialog's Open would do, for [`open_last_dialog`].
    static LAST_OPEN: std::cell::RefCell<Option<(OnOpen, glib::WeakRef<gtk4::Widget>)>> =
        const { std::cell::RefCell::new(None) };
}

/// Answers Open on the last dialog shown, as its button would.
#[cfg(test)]
pub(crate) fn open_last_dialog() {
    if let Some((on_open, weak)) = LAST_OPEN.with(|l| l.take()) {
        if let Some(widget) = weak.upgrade() {
            respond(&on_open, &widget);
        }
    }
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
    /// A file on this machine: it may be a program, a launcher or a type
    /// whose application runs code, which nothing can tell reliably from a
    /// link, so every one asks.
    LocalFile,
}

/// `s` escaped for one line of UI text.
fn shown(s: &str) -> String {
    escape_for_display(s, EscapeMode::Inline)
}

/// Opens `target` (untrusted) from `widget`'s pane as its scheme says; a
/// failed launch logs a warning.
pub(crate) fn open(widget: &impl IsA<gtk4::Widget>, target: &str) {
    log::info!("opening a {} link", scheme_for_log(target));
    match classify(target, &glib::host_name()) {
        LinkAction::XdgOpen(uri) => hand_off(Launch::XdgOpen(&uri), widget),
        LinkAction::LocalFile(path) => ask_local(widget, path),
        LinkAction::ForeignFile { host } => ask(widget, target, &Ask::Foreign(&host), None, None),
        LinkAction::Ask {
            scheme: Some(scheme),
            uri: Some(uri),
            attachment,
        } => {
            let handler = SchemeHandler::for_scheme(&scheme);
            let app = handler.as_ref().map(SchemeHandler::name);
            let why = Ask::Scheme {
                scheme: &scheme,
                attachment,
                rewritten: uri != target,
            };
            let on_open = handler.map(|handler| OnOpen {
                handler,
                uri: uri.clone(),
            });
            ask(widget, &uri, &why, app.as_deref(), on_open);
        }
        LinkAction::Ask { .. } => ask(widget, target, &Ask::Unreadable, None, None),
        LinkAction::Refused => log::warn!("refusing to open a malformed file link"),
    }
}

/// What Copy Link Address copies for `target`: exactly what Open would
/// launch (the parsed URI, or for a local file the URI built from its
/// decoded path), else the parse's serialization or the raw text.
pub(crate) fn address(target: &str) -> String {
    match classify(target, &glib::host_name()) {
        LinkAction::XdgOpen(uri) | LinkAction::Ask { uri: Some(uri), .. } => uri,
        LinkAction::LocalFile(path) => gio::File::for_path(&path).uri().into(),
        _ => tililix_core::link::normalized(target).into_owned(),
    }
}

/// The dialog for a local file: its decoded path and the application that
/// would open it, chosen from the file's content type (read off the main
/// thread, so a stalled mount cannot freeze the window; guessed from the name
/// when it cannot be read). Open starts that same application on the URI
/// built from that same path, so what the user agreed to is what runs.
fn ask_local(widget: &impl IsA<gtk4::Widget>, path: std::path::PathBuf) {
    let file = gio::File::for_path(&path);
    let weak = widget.upcast_ref::<gtk4::Widget>().downgrade();
    file.query_info_async(
        "standard::content-type",
        gio::FileQueryInfoFlags::NONE,
        glib::Priority::DEFAULT,
        gio::Cancellable::NONE,
        move |result| {
            let Some(widget) = weak.upgrade() else {
                return;
            };
            let content_type = result
                .ok()
                .and_then(|info| info.content_type())
                .unwrap_or_else(|| gio::content_type_guess(Some(&path), None).0);
            let handler = SchemeHandler::for_content_type(&content_type);
            let app = handler.as_ref().map(SchemeHandler::name);
            let uri: String = gio::File::for_path(&path).uri().into();
            ask(
                &widget,
                &path.to_string_lossy(),
                &Ask::LocalFile,
                app.as_deref(),
                handler.map(|handler| OnOpen { handler, uri }),
            );
        },
    );
}

/// The dialog for a link Tililix does not open by itself: `target` (what
/// Open would launch, or the raw text when nothing can be), escaped, and
/// `app`, what would open it. "Cancel" is the default; "Open" runs `on_open`
/// and is disabled without one.
fn ask(
    widget: &impl IsA<gtk4::Widget>,
    target: &str,
    why: &Ask<'_>,
    app: Option<&str>,
    on_open: Option<OnOpen>,
) {
    let (heading, body) = dialog_text(why, app);
    let dialog = libadwaita::AlertDialog::new(Some(&heading), None);
    dialog.set_prefer_wide_layout(true);
    let preview = crate::dialog_preview::preview_box(&shown(target), Some(&body));
    dialog.set_extra_child(Some(&preview.root));
    // Translators: [dialog-response] Open Link dialog. Closes the dialog and does nothing. Max 20 chars.
    dialog.add_response("cancel", &gettext("Cancel"));
    // Translators: [dialog-response] Open Link dialog. Opens the link with the program the dialog names. Max 20 chars.
    dialog.add_response("open", &gettext("Open"));
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.set_response_enabled("open", on_open.is_some());
    let weak = widget.upcast_ref::<gtk4::Widget>().downgrade();
    #[cfg(test)]
    {
        LAUNCHED.with(|l| {
            l.borrow_mut().push(Launched::Dialog {
                target: target.to_owned(),
                open_enabled: dialog.is_response_enabled("open"),
            })
        });
        LAST_OPEN.with(|l| *l.borrow_mut() = on_open.clone().map(|o| (o, weak.clone())));
    }
    if let Some(on_open) = on_open {
        dialog.connect_response(Some("open"), move |_, _| {
            if let Some(widget) = weak.upgrade() {
                respond(&on_open, &widget);
            }
        });
    }
    dialog.present(Some(widget));
}

/// The dialog's Open: the application it named, on the URI it showed.
fn respond(on_open: &OnOpen, widget: &gtk4::Widget) {
    hand_off(Launch::Handler(&on_open.handler, &on_open.uri), widget);
}

/// Heading and body of the dialog for `why`; `app` is the application that
/// would open the link, if the desktop has one. Host, scheme and application
/// names are escaped like the target, then bidi-isolated under RTL.
fn dialog_text(why: &Ask<'_>, app: Option<&str>) -> (String, String) {
    let user = |s: &str| crate::bidi::user_text(&shown(s));
    let app = app.map(user);
    let (scheme, attachment, rewritten) = match why {
        Ask::Foreign(host) => {
            return (
                // Translators: [dialog-heading, security] Open Link dialog. The link names a file on another computer. Max 50 chars.
                gettext("File on Another Computer"),
                gettext_f(
                    // Translators: [dialog-body, security] Open Link dialog. Nothing will be opened. Keep your language's quotes around the host. {host}: the other computer's name, e.g. `fileserver.example`.
                    "This link points to a file on “{host}”. Tililix opens files on this computer only.",
                    &[("host", &user(host))],
                ),
            );
        }
        Ask::Unreadable => {
            return (
                // Translators: [dialog-heading, security] Open Link dialog. The link is not a valid address. Max 50 chars.
                gettext("Link Not Understood"),
                // Translators: [dialog-body, security] Open Link dialog. Nothing will be opened.
                gettext("This link is not a valid address, so no application can open it."),
            );
        }
        Ask::LocalFile => {
            // Translators: [dialog-heading, security] Open Link dialog. The link opens a file on this computer. Max 50 chars.
            let heading = gettext("Open This File?");
            return match app {
                Some(app) => (
                    heading,
                    gettext_f(
                        // Translators: [dialog-body, security] Open Link dialog. A local file may be a program; the user should open it only from a trusted source. {app}: the program that will open it, e.g. `Text Editor`.
                        "{app} will open this file. Open it only if you trust where the link came from.",
                        &[("app", &app)],
                    ),
                ),
                None => (
                    heading,
                    // Translators: [dialog-body, security] Open Link dialog. No program is registered for this file type, so the system picks one.
                    gettext("No application is set up for this kind of file; the system will decide what opens it."),
                ),
            };
        }
        Ask::Scheme {
            scheme,
            attachment,
            rewritten,
        } => (user(scheme), *attachment, *rewritten),
    };
    let Some(app) = app else {
        return (
            // Translators: [dialog-heading, security] Open Link dialog. No program handles this kind of link. Max 50 chars.
            gettext("No Application for This Link"),
            gettext_f(
                // Translators: [dialog-body, security] Open Link dialog. Nothing will be opened. Keep your language's quotes and the colon after the scheme. {scheme}: the link's scheme, never translated, e.g. `vscode`.
                "No application is set up to open “{scheme}:” links.",
                &[("scheme", &scheme)],
            ),
        );
    };
    let args: Args = &[("app", &app), ("scheme", &scheme)];
    if attachment {
        // Translators: [dialog-heading, security] Open Link dialog. A mail link that attaches a file from this computer. Max 50 chars.
        let heading = gettext("Open This Email Link?");
        let body = if rewritten {
            gettext_f(
                // Translators: [dialog-body, security] Open Link dialog. The mail program would send a local file; the second sentence says the link was normalised and the dialog shows how it will open. {app}: the mail program, e.g. `Thunderbird`.
                "This link asks {app} to attach a file from this computer to the email. It is written unusually; this is how it will open.",
                args,
            )
        } else {
            gettext_f(
                // Translators: [dialog-body, security] Open Link dialog. The mail program would send a local file. {app}: the mail program, e.g. `Thunderbird`.
                "This link asks {app} to attach a file from this computer to the email.",
                args,
            )
        };
        (heading, body)
    } else {
        // Translators: [dialog-heading, security] Open Link dialog. The link opens in another program. Max 50 chars.
        let heading = gettext("Open This Link?");
        let body = if rewritten {
            gettext_f(
                // Translators: [dialog-body, security] Open Link dialog. The second sentence says the link was normalised and the dialog shows how it will open. Keep your language's quotes and the colon. {app}: the program, e.g. `Code`. {scheme}: the link's scheme, never translated, e.g. `vscode`.
                "{app} will open this “{scheme}:” link. It is written unusually; this is how it will open.",
                args,
            )
        } else {
            gettext_f(
                // Translators: [dialog-body, security] Open Link dialog. Names the program the link starts. Keep your language's quotes and the colon. {app}: the program, e.g. `Code`. {scheme}: the link's scheme, never translated, e.g. `vscode`.
                "{app} will open this “{scheme}:” link.",
                args,
            )
        };
        (heading, body)
    }
}

/// Starts `launch` on `widget`'s display; a failure logs a warning naming
/// the scheme and the error's kind only. Tests record it instead: no browser
/// or file manager may start from a test run.
fn hand_off(launch: Launch<'_>, widget: &impl IsA<gtk4::Widget>) {
    #[cfg(test)]
    {
        let _ = widget;
        let launched = match launch {
            Launch::XdgOpen(uri) => Launched::XdgOpen(uri.to_owned()),
            Launch::Handler(_, uri) => Launched::Handler(uri.to_owned()),
        };
        LAUNCHED.with(|l| l.borrow_mut().push(launched));
    }
    #[cfg(not(test))]
    {
        let display = widget.display();
        let (uri, result) = match launch {
            Launch::XdgOpen(uri) => (
                uri,
                crate::launcher_env::xdg_open(std::ffi::OsStr::new(uri))
                    .map(drop)
                    .map_err(|e| format!("{:?}", e.kind())),
            ),
            Launch::Handler(handler, uri) => (
                uri,
                handler
                    .launch(uri, &display)
                    .map_err(|e| crate::launcher_env::error_kind(&e)),
            ),
        };
        if let Err(kind) = result {
            log::warn!("could not open a {} link: {kind}", scheme_for_log(uri));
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
        assert_eq!(
            dialog_text(&Ask::LocalFile, Some("Ed\u{202E}itor")),
            (
                "Open This File?".to_owned(),
                "Ed\\u{202E}itor will open this file. Open it only if you trust where the link came from.".to_owned()
            )
        );
        assert!(dialog_text(&Ask::LocalFile, None)
            .1
            .contains("No application"));
    }
}
