//! Asking before a user close ends the commands a pane, tab or window runs,
//! like Tilix's `prompt-on-close-process`, laid out like Ptyxis's close
//! dialog: a short body, then one row per busy pane.
//!
//! Only user closes come here. Model and CLI closes, and a shell exiting on
//! its own, close without asking, and so does the window a confirmed last
//! pane or tab close takes with it: the reconcile unregisters that window
//! before closing it, which `Window::confirm_close` reads as "not a user
//! close".

use std::cell::RefCell;
use std::path::Path;

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::{ActionRowExt, AdwDialogExt, AlertDialogExt, PreferencesRowExt};
use tililix_i18n::{gettext, ngettext_f};
use tililix_render::text::display_safe;

/// What a close would take down; it picks the dialog's heading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloseScope {
    Pane,
    Tab,
    Window,
}

impl CloseScope {
    /// The dialog's heading, in the session language.
    fn heading(self) -> String {
        match self {
            // Translators: [dialog-heading] Close confirmation dialog. Asked before closing a pane whose program is still running. Max 40 chars.
            CloseScope::Pane => gettext("Close Pane?"),
            // Translators: [dialog-heading] Close confirmation dialog. Asked before closing a tab whose programs are still running. Max 40 chars.
            CloseScope::Tab => gettext("Close Tab?"),
            // Translators: [dialog-heading] Close confirmation dialog. Asked before closing a window with running programs or several tabs. Max 40 chars.
            CloseScope::Window => gettext("Close Window?"),
        }
    }
}

/// A pane whose shell runs a command: one row of the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BusyPane {
    /// The foreground job's name (`/proc` comm).
    pub(crate) command: String,
    /// Where it runs, home as `~`: the job's own directory, else the one the
    /// shell last reported (OSC 7), else the pane's title.
    pub(crate) place: String,
}

impl BusyPane {
    /// `terminal` as a dialog row, or `None` when its shell is at its prompt.
    pub(crate) fn of(terminal: &crate::terminal_widget::TerminalWidget) -> Option<Self> {
        let job = terminal.foreground_job()?;
        // The job's `/proc` cwd first: OSC 7 comes with the next prompt, so
        // after `cd x && cmd` it still names the old directory.
        let place = match terminal.child_dir().or_else(|| terminal.current_dir()) {
            Some(dir) => shown_dir(&dir, Some(&glib::home_dir())),
            None => terminal.current_title(),
        };
        Some(Self {
            command: job.name.unwrap_or_else(|| {
                // Translators: [row-title] Close confirmation dialog › List of running programs. Stands for a program whose name could not be read. Max 40 chars.
                gettext("unknown process")
            }),
            place,
        })
    }
}

/// `dir` for a row: home as `~`, control characters escaped.
pub(crate) fn shown_dir(dir: &Path, home: Option<&Path>) -> String {
    if home == Some(dir) {
        return "~".to_owned();
    }
    tililix_core::cli::offline::display_path(dir, home)
}

/// Rows are capped at this many characters, as in Ptyxis: titles and
/// directories come from programs.
const ROW_TEXT_MAX: usize = 200;

/// The list scrolls past this height (about five rows).
const LIST_MAX_HEIGHT: i32 = 300;

/// Picks the `[behavior]` switch a dialog's "Don't ask again" turns off.
type Switch = fn(&mut tililix_core::BehaviorConfig) -> &mut bool;

/// Asks whether to close `scope`, which would end what `busy` runs, over
/// `parent`.
///
/// Returns false, showing nothing and never calling `answer`, when no pane
/// is busy or `[behavior] prompt_on_close_process` is off: the caller then
/// closes at once. Otherwise `answer` runs once, on the dialog's response
/// (Close, Cancel, or Escape answering Cancel), with true for Close. Close with "Don't ask again" ticked also turns the
/// preference off and saves it.
pub(crate) fn ask(
    parent: &impl IsA<gtk4::Widget>,
    scope: CloseScope,
    busy: &[BusyPane],
    answer: impl FnOnce(bool) + 'static,
) -> bool {
    let Some(app) = app() else {
        return false;
    };
    if busy.is_empty() || !app.config().behavior.prompt_on_close_process {
        return false;
    }
    present(
        parent.upcast_ref(),
        app,
        &scope.heading(),
        &running(busy.len()),
        busy,
        |b| &mut b.prompt_on_close_process,
        answer,
    );
    true
}

/// [`ask`] for a user's window close, which also asks, like Tilix's
/// `prompt-on-close`, when the window holds `tabs` ≥ 2 tabs.
///
/// One dialog at most. Busy panes take precedence while their preference
/// is on, with the same body and list as a tab or pane (the tab count would
/// only crowd it); "Don't ask again" then turns off only
/// `prompt_on_close_process`, the question asked. Otherwise ≥ 2 tabs ask
/// under `prompt_on_close_multiple_tabs`, with no list, and that dialog's
/// box turns it off.
pub(crate) fn ask_window(
    parent: &impl IsA<gtk4::Widget>,
    busy: &[BusyPane],
    tabs: u32,
    answer: impl FnOnce(bool) + 'static,
) -> bool {
    let Some(app) = app() else {
        return false;
    };
    let behavior = app.config().behavior;
    if !busy.is_empty() && behavior.prompt_on_close_process {
        return ask(parent, CloseScope::Window, busy, answer);
    }
    if tabs >= 2 && behavior.prompt_on_close_multiple_tabs {
        present(
            parent.upcast_ref(),
            app,
            &CloseScope::Window.heading(),
            &tabs_open(tabs),
            &[],
            |b| &mut b.prompt_on_close_multiple_tabs,
            answer,
        );
        return true;
    }
    false
}

fn app() -> Option<crate::application::Application> {
    gio::Application::default().and_then(|a| a.downcast::<crate::application::Application>().ok())
}

/// Shows the alert; see [`ask`] for when `answer` runs. "Don't ask again"
/// with Close turns `switch` off.
fn present(
    parent: &gtk4::Widget,
    app: crate::application::Application,
    heading: &str,
    body: &str,
    busy: &[BusyPane],
    switch: Switch,
    answer: impl FnOnce(bool) + 'static,
) {
    let dialog = adw::AlertDialog::new(Some(heading), Some(body));
    let extra = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    if !busy.is_empty() {
        extra.append(&busy_list(busy));
    }
    let dont_ask = gtk4::CheckButton::with_mnemonic(&gettext(
        // Translators: [check-label, mnemonic] Close confirmation dialog. Ticked, closing turns this question off in Preferences › Behavior; keep exactly one underscore before the access key. Max 30 chars.
        "_Don't ask again",
    ));
    dont_ask.set_halign(gtk4::Align::Start);
    extra.append(&dont_ask);
    dialog.set_extra_child(Some(&extra));
    // Translators: [dialog-response, mnemonic] Close confirmation dialog. Closes the dialog and keeps everything open; keep exactly one underscore before the access key. Max 20 chars.
    dialog.add_response("cancel", &gettext("_Cancel"));
    // Translators: [dialog-response, mnemonic] Close confirmation dialog. Closes and ends the running programs; keep exactly one underscore before the access key. Max 20 chars.
    dialog.add_response("close", &gettext("_Close"));
    dialog.set_response_appearance("close", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");

    // Answered on `response`, never on `closed`: a button click closes the
    // dialog first (emitting `closed`) and only then emits the response
    // (`adw-alert-dialog.c`, `emit_response`), so at `closed` a Close is not
    // known yet. Every close emits a response, Escape the close response.
    // By then the dialog has left the window's dialog host, so a window
    // close made from `answer` is not swallowed as "close the dialog".
    let answer = RefCell::new(Some(answer));
    dialog.connect_response(None, move |_, response| {
        let Some(answer) = answer.take() else {
            return;
        };
        let close = response == "close";
        if close && dont_ask.is_active() {
            let mut config = app.config();
            *switch(&mut config.behavior) = false;
            app.apply_and_persist_config(config);
        }
        answer(close);
    });
    dialog.present(Some(parent));
}

/// A boxed list with one plain-text row per busy pane, scrolling once
/// taller than [`LIST_MAX_HEIGHT`].
fn busy_list(busy: &[BusyPane]) -> gtk4::ScrolledWindow {
    let list = gtk4::ListBox::new();
    list.set_selection_mode(gtk4::SelectionMode::None);
    list.add_css_class("boxed-list");
    for pane in busy {
        let row = adw::ActionRow::new();
        // Both texts come from programs: never markup.
        row.set_use_markup(false);
        row.set_activatable(false);
        row.set_title(&capped(&pane.command));
        row.set_subtitle(&capped(&pane.place));
        list.append(&row);
    }
    gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(LIST_MAX_HEIGHT)
        .child(&list)
        .build()
}

/// `text` cleaned ([`display_safe`]: it comes from a program) and cut to
/// [`ROW_TEXT_MAX`] characters.
fn capped(text: &str) -> String {
    display_safe(text).chars().take(ROW_TEXT_MAX).collect()
}

/// The body over the list: "A process…" or "Some processes…", in the session language.
fn running(busy: usize) -> String {
    if busy == 1 {
        // Translators: [dialog-body] Close confirmation dialog. Over a list of one running program, which closing would end.
        gettext("A process is still running.")
    } else {
        // Translators: [dialog-body] Close confirmation dialog. Over a list of two or more running programs, which closing would end; the count is not shown.
        gettext("Some processes are still running.")
    }
}

/// "This window has N tabs open.", in the session language.
fn tabs_open(tabs: u32) -> String {
    ngettext_f(
        // Translators: [dialog-body] Close Window confirmation dialog. Asked before closing a window with several tabs. {n}: how many tabs the window has, e.g. `3`.
        "This window has {n} tab open.",
        "This window has {n} tabs open.",
        tabs,
        &[("n", &tabs)],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Adversary: a program's name or title that would clear, reorder or hide the row.
    #[test]
    fn row_texts_are_cleaned() {
        assert_eq!(
            capped("vim \u{1b}[2J\u{9b}m\u{202e}txt.exe\u{2069}"),
            "vim [2Jmtxt.exe"
        );
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        assert_eq!(capped(family), family);
    }

    #[test]
    fn the_body_has_its_plural() {
        assert_eq!(running(1), "A process is still running.");
        assert_eq!(running(2), "Some processes are still running.");
    }

    #[test]
    fn the_tab_count_has_its_plural() {
        assert_eq!(tabs_open(1), "This window has 1 tab open.");
        assert_eq!(tabs_open(3), "This window has 3 tabs open.");
    }

    #[test]
    fn a_directory_shows_home_as_a_tilde() {
        let home = Path::new("/h/ann");
        assert_eq!(shown_dir(home, Some(home)), "~");
        assert_eq!(shown_dir(Path::new("/h/ann/src/x"), Some(home)), "~/src/x");
        assert_eq!(shown_dir(Path::new("/tmp"), Some(home)), "/tmp");
        assert_eq!(shown_dir(Path::new("/tmp"), None), "/tmp");
        assert!(
            !shown_dir(Path::new("/tmp/a\u{1b}[31m"), Some(home)).contains('\u{1b}'),
            "control characters are escaped"
        );
    }

    #[test]
    fn row_text_is_capped() {
        assert_eq!(capped(&"é".repeat(500)).chars().count(), ROW_TEXT_MAX);
        assert_eq!(capped("nano"), "nano");
    }
}
