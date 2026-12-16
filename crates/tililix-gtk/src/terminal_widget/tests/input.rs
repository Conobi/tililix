//! Input through a real pane: real X keys on the wrapper's Xvfb with GTK's simple input method
//! context, the engine's bytes out; the paste hand-off of typed text. Each runs alone through
//! scripts/gtk-test.sh.

use super::visibility_tests::{focused_pane, seeded_app, terminal};
use super::*;
use crate::test_display::{point_at, xdotool};
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use std::sync::mpsc::Receiver;

/// The focused pane of a fresh window, with the pointer over it (so it gets the keys), the
/// simple input method, and its PTY writes captured.
fn input_pane() -> (
    crate::application::Application,
    TerminalWidget,
    Receiver<Vec<u8>>,
) {
    std::env::set_var("GTK_IM_MODULE", "simple");
    let (app, _wid, tid) = seeded_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    term.grab_focus();
    wait_for("the pane never got the keyboard", || term.has_focus());
    let writes = term.capture_pty_writes();
    point_at(&term);
    wait_for("the pointer never reached the pane", || {
        term.state_flags().contains(gtk4::StateFlags::PRELIGHT)
    });
    (app, term, writes)
}

/// Everything written so far.
fn drain(writes: &Receiver<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    while let Ok(bytes) = writes.try_recv() {
        out.extend(bytes);
    }
    out
}

/// What is written within 2 s, stopping once `expected.len()` bytes came.
fn written(writes: &Receiver<Vec<u8>>, expected: &[u8]) -> Vec<u8> {
    let mut sent = Vec::new();
    pump_until(Duration::from_secs(2), || {
        sent.extend(drain(writes));
        sent.len() >= expected.len()
    });
    sent
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh gtk_input_uses_the_engine_encoders"]
fn gtk_input_uses_the_engine_encoders() {
    let (_app, term, writes) = input_pane();
    term.imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"\x1b[?1h"));
    xdotool(&["key", "Up"]);
    assert_eq!(
        written(&writes, b"\x1bOA"),
        b"\x1bOA",
        "application cursor keys"
    );
    xdotool(&["key", "ctrl+c"]);
    assert_eq!(written(&writes, &[3]), [3], "control C");
    xdotool(&["key", "shift+Tab"]);
    assert_eq!(written(&writes, b"\x1b[Z"), b"\x1b[Z", "back tab");
    term.imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"\x1b[>1u"));
    xdotool(&["key", "ctrl+c"]);
    assert_eq!(
        written(&writes, b"\x1b[99;5u"),
        b"\x1b[99;5u",
        "Kitty disambiguation"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_click_is_reported_through_the_engine_encoder"]
fn a_click_is_reported_through_the_engine_encoder() {
    let (_app, term, writes) = input_pane();
    term.imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"\x1b[?1000h\x1b[?1006h"));
    xdotool(&["click", "1"]);
    let sent = written(&writes, b"\x1b[<0;1;1M\x1b[<0;1;1m");
    assert!(sent.starts_with(b"\x1b[<0;"), "{sent:?}");
    assert!(
        sent.windows(1).any(|w| w == b"m"),
        "the release is reported too: {sent:?}"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_tab_only_commit_is_written_before_commit_text_returns"]
fn a_tab_only_commit_is_written_before_commit_text_returns() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let recorder = Arc::new(ThreadRecorder(Mutex::new(Vec::new())));
    widget.pty_writer().set_observer(Some(recorder.clone()));
    widget.imp().commit_text("a\tb");
    assert_eq!(
        *recorder.0.lock().expect("recorder"),
        [(std::thread::current().id(), b"a\tb".to_vec())],
        "written in the same call, in order, on the main thread"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_bracketed_tab_commit_is_framed"]
fn a_bracketed_tab_commit_is_framed() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"\x1b[?2004h"));
    let recorder = Arc::new(ThreadRecorder(Mutex::new(Vec::new())));
    widget.pty_writer().set_observer(Some(recorder.clone()));
    widget.imp().commit_text("a\tb");
    let sent: Vec<u8> = recorder
        .0
        .lock()
        .expect("recorder")
        .iter()
        .flat_map(|(_, b)| b.clone())
        .collect();
    assert_eq!(sent, b"\x1b[200~a\tb\x1b[201~");
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_commit_with_a_newline_asks_before_typing"]
fn a_commit_with_a_newline_asks_before_typing() {
    use libadwaita::prelude::{AdwApplicationWindowExt, AdwDialogExt};
    let (app, _wid, tid) = seeded_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    let window = term
        .root()
        .and_downcast::<crate::window::Window>()
        .expect("a window");
    let recorder = Arc::new(ThreadRecorder(Mutex::new(Vec::new())));
    term.pty_writer().set_observer(Some(recorder.clone()));
    let text = "echo one\necho two";
    term.imp().commit_text(text);
    assert!(
        pump_until(Duration::from_secs(5), || window.visible_dialog().is_some()),
        "a committed newline asks first"
    );
    assert!(
        recorder.0.lock().expect("recorder").is_empty(),
        "typed before the answer"
    );
    let dialog = window
        .visible_dialog()
        .and_downcast::<libadwaita::AlertDialog>()
        .expect("the paste confirmation");
    dialog.emit_by_name::<()>("response", &[&"paste"]);
    dialog.force_close();
    let expected = tililix_engine::input::paste::encode(text, false);
    let sent = || -> Vec<u8> {
        recorder
            .0
            .lock()
            .expect("recorder")
            .iter()
            .flat_map(|(_, b)| b.clone())
            .collect()
    };
    assert!(
        pump_until(Duration::from_secs(5), || sent() == expected),
        "{:?}",
        sent()
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_long_commit_arrives_whole"]
fn a_long_commit_arrives_whole() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let recorder = Arc::new(ThreadRecorder(Mutex::new(Vec::new())));
    widget.pty_writer().set_observer(Some(recorder.clone()));
    let text = "語".repeat(300);
    widget.imp().commit_text(&text);
    let sent: Vec<u8> = recorder
        .0
        .lock()
        .expect("recorder")
        .iter()
        .flat_map(|(_, b)| b.clone())
        .collect();
    assert_eq!(sent, text.as_bytes());
}
