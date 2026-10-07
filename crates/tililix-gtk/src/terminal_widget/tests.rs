//! Terminal widget tests; display-gated ones run only through scripts/gtk-test.sh.

use super::*;
use gtk4::prelude::AdjustmentExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tililix_core::bench::LockSite;

/// A widget running `cat`, which prints nothing that could disturb the
/// selection under test.
fn quiet_widget() -> TerminalWidget {
    let launch = tililix_pty::Launch::command(&["cat".into()], std::path::Path::new("/"))
        .expect("cat is on PATH");
    set_pending_launch(launch, None);
    TerminalWidget::new()
}

#[test]
fn the_accessible_label_names_the_public_pane_number() {
    assert_eq!(accessible_label(Some(7)), "Terminal pane 7");
    assert_eq!(accessible_label(None), "Terminal pane");
}

/// Copying through the `terminal.copy` action must keep the selection,
/// like Ghostty's default `selection-clear-on-copy = false`.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh copy_keeps_selection"]
fn copy_keeps_selection() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"hello"));
    widget.imp().set_selection((0, 0), (0, 4));

    assert!(
        widget.try_perform_action("terminal.copy"),
        "copy should run"
    );
    assert!(widget.imp().has_selection(), "copy cleared the selection");
}

/// Shift+click after a double-click extends word-wise from the first
/// word instead of dropping the selection.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh shift_click_extends"]
fn shift_click_extends_a_word_selection() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"alpha beta gamma"));
    widget.imp().begin_selection((0, 1), 2, false);
    assert_eq!(widget.imp().selection(), Some(((0, 0), (0, 4))));

    widget.imp().begin_selection((0, 12), 1, true);
    assert_eq!(widget.imp().selection(), Some(((0, 0), (0, 15))));
}

/// GTK counts a quick Shift+click after a double-click as a third
/// press; it must still extend, not select the line.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh shift_click_extends"]
fn shift_click_extends_whatever_the_click_count() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"alpha beta gamma"));
    widget.imp().begin_selection((0, 13), 2, false);
    widget.imp().begin_selection((0, 7), 3, true);
    assert_eq!(widget.imp().selection(), Some(((0, 6), (0, 15))));
}

/// Shift+click after a triple-click extends line-wise.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh shift_click_extends"]
fn shift_click_extends_a_line_selection() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"one\r\ntwo\r\nthree"));
    let last_col = widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.cols())
        .expect("terminal")
        - 1;
    widget.imp().begin_selection((0, 1), 3, false);
    widget.imp().begin_selection((2, 2), 1, true);
    assert_eq!(widget.imp().selection(), Some(((0, 0), (2, last_col))));
}

/// A plain click after a selection still starts over.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh shift_click_extends"]
fn shift_click_extends_only_with_shift() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"alpha beta gamma"));
    widget.imp().begin_selection((0, 1), 2, false);
    widget.imp().begin_selection((0, 12), 1, false);
    assert!(
        !widget.imp().has_selection(),
        "a plain click kept the selection"
    );
}

/// Typing still drops the selection; only copying keeps it.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh typing_clears_selection"]
fn typing_clears_selection() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    widget.imp().set_selection((0, 0), (0, 4));

    widget.imp().on_typing();
    assert!(!widget.imp().has_selection(), "typing kept the selection");
}

/// Every terminal path the widget runs takes the terminal once at a
/// time; a nested acquisition panics in this debug build. Covers the
/// adjustment's `value-changed` re-entry, which used to read the
/// terminal from inside a sync.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh no_terminal_path_nests_the_lock"]
fn no_terminal_path_nests_the_lock() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let mut output = Vec::new();
    for n in 0..200 {
        output.extend_from_slice(format!("line {n} https://example.com/{n}\r\n").as_bytes());
    }
    output.extend_from_slice(b"\x1b]2;nested\x07\x07\x1b]7;file:///tmp\x07");
    widget.process_output(&output);
    widget.sync_scroll_adjustment();
    widget.scroll_adjustment().set_value(10.0);
    widget.imp().begin_selection((150, 3), 2, false);
    widget.imp().begin_selection((151, 0), 3, true);
    assert!(widget.try_perform_action("terminal.copy"));
    widget.imp().on_typing();
    widget.apply_cursor_config(tililix_core::CursorStyle::Bar);
    let scheme = tililix_core::color_scheme::bundled_color_schemes()
        .get(tililix_core::DEFAULT_SCHEME)
        .expect("the default scheme is bundled");
    widget.apply_profile_scheme(scheme);
    let _ = widget.current_dir();
    assert_eq!(widget.current_title(), "nested");
}

/// A drawn frame comes from a refreshed snapshot.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh drawing_refreshes_the_snapshot"]
fn drawing_refreshes_the_snapshot() {
    use gtk4::prelude::*;
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"drawn"));
    let window = gtk4::Window::new();
    window.set_default_size(400, 200);
    window.set_child(Some(&widget));
    window.present();
    let ctx = glib::MainContext::default();
    let end = std::time::Instant::now() + std::time::Duration::from_millis(500);
    while std::time::Instant::now() < end {
        ctx.iteration(false);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let text: String = {
        let snap = widget.imp().snapshot();
        (0..5).map(|c| snap.screen().cell(0, c).c).collect()
    };
    window.close();
    assert_eq!(text, "drawn");
}

/// Selection on a scrolled viewport maps absolute rows through the
/// snapshot's own viewport offset.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh selection_follows_the_snapshot_viewport"]
fn selection_follows_the_snapshot_viewport() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let lines: String = (0..40).map(|i| format!("w{i:02}\r\n")).collect();
    widget.imp().with_terminal(LockSite::Other, |t| {
        t.feed(lines.as_bytes());
        t.scroll_viewport_delta(-10);
    });
    widget.imp().begin_selection((7, 1), 2, false);
    assert_eq!(widget.imp().selection(), Some(((7, 0), (7, 2))));
}

/// Records the thread that saw each fully written entry.
struct ThreadRecorder(Mutex<Vec<(std::thread::ThreadId, Vec<u8>)>>);

impl tililix_pty::writer::WriteObserver for ThreadRecorder {
    fn on_written(&self, _kind: tililix_pty::writer::EntryKind, bytes: &[u8]) {
        self.0
            .lock()
            .expect("recorder")
            .push((std::thread::current().id(), bytes.to_vec()));
    }
}

/// A keystroke reaches the kernel from the main thread before
/// `send_pty_bytes` returns: no channel, no runtime thread in between.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh keystrokes_are_written_on_the_main_thread"]
fn keystrokes_are_written_on_the_main_thread() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let recorder = Arc::new(ThreadRecorder(Mutex::new(Vec::new())));
    widget.pty_writer().set_observer(Some(recorder.clone()));
    widget.type_bytes(b"x");
    assert_eq!(
        *recorder.0.lock().expect("recorder"),
        [(std::thread::current().id(), b"x".to_vec())]
    );
}

/// Runs the main loop until `done` holds or `limit` passes; returns whether it held.
fn pump_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let ctx = glib::MainContext::default();
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        ctx.iteration(false);
        std::thread::sleep(Duration::from_millis(1));
    }
    done()
}

/// A paste larger than the kernel's PTY buffer: the kernel takes what
/// fits, and the parse thread writes the rest as the program reads, whole
/// and in order.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_paste_larger_than_the_pty_buffer_arrives_whole"]
fn a_paste_larger_than_the_pty_buffer_arrives_whole() {
    crate::test_display::init_test_display();
    let dir = std::env::temp_dir().join(format!("tililix-paste-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let (ready, received) = (dir.join("ready"), dir.join("received"));
    let script = format!(
        "stty raw -echo; : > '{}'; sleep 1; exec cat > '{}'",
        ready.display(),
        received.display()
    );
    let launch = tililix_pty::Launch::command(
        &["/bin/sh".into(), "-c".into(), script.into()],
        std::path::Path::new("/"),
    )
    .expect("sh is on PATH");
    set_pending_launch(launch, None);
    let widget = TerminalWidget::new();
    assert!(
        pump_until(Duration::from_secs(5), || ready.exists()),
        "the program never set raw mode"
    );

    let paste: Vec<u8> = (0..400_000)
        .flat_map(|i| format!("{i:09}\n").into_bytes())
        .collect();
    widget.type_bytes(&paste);
    let writer = widget.pty_writer();
    assert!(
        writer.has_pending(),
        "precondition: the kernel took all {} bytes at once",
        paste.len()
    );

    let size = || std::fs::metadata(&received).map(|m| m.len()).unwrap_or(0);
    assert!(
        pump_until(Duration::from_secs(30), || size() == paste.len() as u64),
        "the program received {} of {} bytes",
        size(),
        paste.len()
    );
    assert!(
        std::fs::read(&received).expect("received") == paste,
        "bytes arrived altered or out of order"
    );
    assert!(!writer.has_pending());
    drop(widget);
    std::fs::remove_dir_all(&dir).expect("cleanup");
}

/// Adversary: a program floods DA queries and never reads its input. The
/// terminal answers every one; past 64 KiB of queued replies the rest are
/// dropped whole, so memory stays bounded, and typed input is still taken.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_query_flood_cannot_grow_the_reply_queue"]
fn a_query_flood_cannot_grow_the_reply_queue() {
    use tililix_pty::writer::REPLY_QUEUE_CAP;
    crate::test_display::init_test_display();
    let launch = tililix_pty::Launch::command(
        &[
            "/bin/sh".into(),
            "-c".into(),
            "stty raw -echo; while :; do printf '\\033[c\\033[c\\033[c\\033[c'; done".into(),
        ],
        std::path::Path::new("/"),
    )
    .expect("sh is on PATH");
    set_pending_launch(launch, None);
    let widget = TerminalWidget::new();
    let writer = widget.pty_writer();
    assert!(
        pump_until(Duration::from_secs(20), || writer.stats().replies_dropped
            > 0),
        "no reply was ever dropped: {:?}",
        writer.stats()
    );
    let stats = writer.stats();
    assert!(stats.reply_high_water <= REPLY_QUEUE_CAP, "{stats:?}");
    assert!(stats.queued_reply_bytes <= REPLY_QUEUE_CAP, "{stats:?}");
    widget.type_bytes(b"\x03");
    assert!(
        writer.stats().queued_input_bytes >= 1,
        "input was dropped: {:?}",
        writer.stats()
    );
}

/// One wake applies title, then notifications, then a single bell, whatever
/// order the program printed them in.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_wake_applies_events_in_fixed_order"]
fn a_wake_applies_events_in_fixed_order() {
    use glib::prelude::ObjectExt;
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<&'static str>::new()));
    for (signal, name) in [
        ("bell", "bell"),
        ("desktop-notification", "notification"),
        ("title-changed", "title"),
    ] {
        let seen = seen.clone();
        widget.connect_local(signal, false, move |_| {
            seen.borrow_mut().push(name);
            None
        });
    }
    widget.process_output(b"\x07\x07\x1b]9;note\x07\x1b]2;T\x07");
    assert_eq!(*seen.borrow(), ["title", "notification", "bell"]);
}

/// Runs the main loop for `span`.
fn pump_for(span: Duration) {
    pump_until(span, || false);
}

/// The shell's last title reaches the widget before `shell-exited`, which fires once.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh shell_exited_follows_the_last_title"]
fn shell_exited_follows_the_last_title() {
    use glib::prelude::ObjectExt;
    crate::test_display::init_test_display();
    let launch = tililix_pty::Launch::command(
        &["sh".into(), "-c".into(), "printf '\\033]2;bye\\007'".into()],
        std::path::Path::new("/"),
    )
    .expect("sh is on PATH");
    set_pending_launch(launch, None);
    let widget = TerminalWidget::new();
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let titles = seen.clone();
    widget.connect_local("title-changed", false, move |args| {
        let title: String = args[1].get().expect("title argument");
        titles.borrow_mut().push(format!("title:{title}"));
        None
    });
    let exits = seen.clone();
    widget.connect_local("shell-exited", false, move |_| {
        exits.borrow_mut().push("exited".into());
        None
    });
    assert!(
        pump_until(Duration::from_secs(10), || seen
            .borrow()
            .iter()
            .any(|e| e == "exited")),
        "shell-exited never came: {:?}",
        seen.borrow()
    );
    pump_for(Duration::from_millis(100));
    assert_eq!(*seen.borrow(), ["title:bye", "exited"]);
}

/// Disposing a pane whose child floods returns at once, and no wake posted
/// before the dispose emits anything afterwards (the handler outlives the widget).
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh closing_a_flooding_pane_returns_promptly"]
fn closing_a_flooding_pane_returns_promptly() {
    use glib::prelude::ObjectExt;
    crate::test_display::init_test_display();
    let launch = tililix_pty::Launch::command(&["yes".into()], std::path::Path::new("/"))
        .expect("yes is on PATH");
    set_pending_launch(launch, None);
    let widget = TerminalWidget::new();
    let exits = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let counter = exits.clone();
    widget.connect_local("shell-exited", false, move |_| {
        counter.set(counter.get() + 1);
        None
    });
    pump_for(Duration::from_millis(300));
    // The last reference: dropping it runs dispose (`run_dispose` is unsafe).
    assert_eq!(widget.ref_count(), 1, "something else holds the widget");
    let start = Instant::now();
    drop(widget);
    let took = start.elapsed();
    pump_for(Duration::from_millis(300));
    assert!(took < Duration::from_millis(300), "dispose took {took:?}");
    assert_eq!(exits.get(), 0, "a disposed pane emitted shell-exited");
}
